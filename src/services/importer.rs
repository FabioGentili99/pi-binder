use crate::models::{ScryfallBulkDataList, ScryfallCard};
use chrono::NaiveDate;
use flate2::read::GzDecoder;
use rust_decimal::Decimal;
use serde::de::{Deserializer as _, SeqAccess, Visitor};
use sqlx::PgPool;
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

const SCRYFALL_BULK_URL: &str = "https://api.scryfall.com/bulk-data";
const USER_AGENT: &str = concat!("MTGPriceTracker/", env!("CARGO_PKG_VERSION"));
const DOWNLOAD_FILE_NAME: &str = "scryfall-default-cards.download";

/// Cards per DB transaction (and per channel message).
const BATCH_SIZE: usize = 500;
/// Batches buffered between the parser thread and the DB writer. Bounds
/// memory to roughly (CHANNEL_CAPACITY + 2) * BATCH_SIZE parsed cards.
const CHANNEL_CAPACITY: usize = 2;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Fetch the download URL for the "default_cards" bulk data file.
async fn get_bulk_download_url(client: &reqwest::Client) -> Result<String, BoxError> {
    let resp: ScryfallBulkDataList = client
        .get(SCRYFALL_BULK_URL)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let item = resp
        .data
        .iter()
        .find(|d| d.data_type == "default_cards")
        .ok_or("Could not find default_cards bulk data")?;

    item.jsonl_download_uri
        .clone()
        .or_else(|| item.download_uri.clone())
        .ok_or_else(|| "default_cards entry has no download URI".into())
}

/// Parse a price string like "12.34" into a Decimal.
fn parse_price(s: &Option<String>) -> Option<Decimal> {
    s.as_ref().and_then(|v| Decimal::from_str(v).ok())
}

/// Removes the downloaded bulk file when the import finishes or fails.
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.0) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!("Could not remove {}: {}", self.0.display(), e);
            }
        }
    }
}

/// Stream the HTTP response body straight to disk, chunk by chunk.
async fn download_to_file(client: &reqwest::Client, url: &str, path: &Path) -> Result<u64, BoxError> {
    let mut resp = client.get(url).send().await?.error_for_status()?;
    let file = tokio::fs::File::create(path).await?;
    let mut out = tokio::io::BufWriter::with_capacity(256 * 1024, file);

    let mut written: u64 = 0;
    while let Some(chunk) = resp.chunk().await? {
        out.write_all(&chunk).await?;
        written += chunk.len() as u64;
    }
    out.flush().await?;
    Ok(written)
}

/// Collects parsed cards into batches and ships them to the DB writer, so the
/// full card list is never in memory.
struct Batcher {
    tx: mpsc::Sender<Vec<ScryfallCard>>,
    batch: Vec<ScryfallCard>,
    limit: usize,
    parsed: usize,
    /// Set when we stop before the end of the input (limit hit or the
    /// receiver went away).
    stopped_early: bool,
}

impl Batcher {
    fn new(tx: mpsc::Sender<Vec<ScryfallCard>>, limit: usize) -> Self {
        Self { tx, batch: Vec::with_capacity(BATCH_SIZE), limit, parsed: 0, stopped_early: false }
    }

    /// Add a card. Returns false when parsing should stop.
    fn push(&mut self, card: ScryfallCard) -> bool {
        self.batch.push(card);
        self.parsed += 1;

        let at_limit = self.limit > 0 && self.parsed >= self.limit;
        if self.batch.len() >= BATCH_SIZE || at_limit {
            let full = std::mem::replace(&mut self.batch, Vec::with_capacity(BATCH_SIZE));
            // A send error means the receiver is gone (DB side failed).
            if self.tx.blocking_send(full).is_err() || at_limit {
                self.stopped_early = true;
                return false;
            }
        }
        true
    }

    fn finish(mut self) -> usize {
        if !self.batch.is_empty() {
            let _ = self.tx.blocking_send(std::mem::take(&mut self.batch));
        }
        self.parsed
    }
}

/// serde visitor that walks a top-level JSON array one card at a time
/// (legacy Scryfall bulk format).
struct ArrayVisitor<'a>(&'a mut Batcher);

impl<'de> Visitor<'de> for ArrayVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON array of Scryfall card objects")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(card) = seq.next_element::<ScryfallCard>()? {
            if !self.0.push(card) {
                return Ok(());
            }
        }
        Ok(())
    }
}

/// Open the bulk file (plain or gzip; JSON Lines or JSON array) and
/// stream-parse it into `tx`. Runs on a blocking thread. Returns the number
/// of cards parsed.
fn parse_cards_streaming(
    path: &Path,
    limit: usize,
    tx: mpsc::Sender<Vec<ScryfallCard>>,
) -> Result<usize, BoxError> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 2];
    let is_gzip = file.read(&mut magic)? == 2 && magic == [0x1f, 0x8b];
    file.seek(SeekFrom::Start(0))?;

    let raw: Box<dyn Read> = if is_gzip {
        Box::new(GzDecoder::new(BufReader::new(file)))
    } else {
        Box::new(file)
    };
    let mut reader = BufReader::with_capacity(256 * 1024, raw);

    // Peek the first non-whitespace byte to tell a JSON array from JSON Lines.
    let is_array = loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            break false;
        }
        match buf.iter().position(|b| !b.is_ascii_whitespace()) {
            Some(i) => {
                let first = buf[i];
                reader.consume(i);
                break first == b'[';
            }
            None => {
                let n = buf.len();
                reader.consume(n);
            }
        }
    };

    let mut batcher = Batcher::new(tx, limit);

    if is_array {
        let mut de = serde_json::Deserializer::from_reader(reader);
        match de.deserialize_seq(ArrayVisitor(&mut batcher)) {
            Ok(()) => {
                if !batcher.stopped_early {
                    de.end()?;
                }
            }
            // Stopping mid-array makes serde_json report trailing data; expected.
            Err(_) if batcher.stopped_early => {}
            Err(e) => return Err(e.into()),
        }
    } else {
        // JSON Lines: a stream of whitespace-separated card objects.
        for card in serde_json::Deserializer::from_reader(reader).into_iter::<ScryfallCard>() {
            if !batcher.push(card?) {
                break;
            }
        }
    }

    Ok(batcher.finish())
}

/// Upsert one batch of cards and their price snapshots in a single transaction.
async fn insert_batch(pool: &PgPool, cards: &[ScryfallCard]) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;

    for card in cards {
        let image_uri = card.small_image_uri();
        let released = card
            .released_at
            .as_ref()
            .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());

        let cmc_f32 = card.cmc.map(|c| c as f32);

        // Upsert card metadata
        sqlx::query(
            r#"
            INSERT INTO cards (id, oracle_id, name, set_code, set_name, collector_number,
                rarity, mana_cost, cmc, type_line, oracle_text, colors, color_identity,
                image_uri, scryfall_uri, released_at, layout, legalities,
                purchase_uris, image_uri_normal, updated_at)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,NOW())
            ON CONFLICT (id) DO UPDATE SET
                name = EXCLUDED.name,
                set_name = EXCLUDED.set_name,
                rarity = EXCLUDED.rarity,
                mana_cost = EXCLUDED.mana_cost,
                cmc = EXCLUDED.cmc,
                type_line = EXCLUDED.type_line,
                oracle_text = EXCLUDED.oracle_text,
                colors = EXCLUDED.colors,
                color_identity = EXCLUDED.color_identity,
                image_uri = EXCLUDED.image_uri,
                legalities = EXCLUDED.legalities,
                scryfall_uri = EXCLUDED.scryfall_uri,
                purchase_uris = EXCLUDED.purchase_uris,
                image_uri_normal = EXCLUDED.image_uri_normal,
                updated_at = NOW()
            "#,
        )
        .bind(card.id)
        .bind(card.oracle_id)
        .bind(&card.name)
        .bind(&card.set)
        .bind(&card.set_name)
        .bind(&card.collector_number)
        .bind(&card.rarity)
        .bind(&card.mana_cost)
        .bind(cmc_f32)
        .bind(&card.type_line)
        .bind(&card.oracle_text)
        .bind(&card.colors)
        .bind(&card.color_identity)
        .bind(&image_uri)
        .bind(&card.scryfall_uri)
        .bind(released)
        .bind(&card.layout)
        .bind(&card.legalities)
        .bind(&card.purchase_uris)
        .bind(card.normal_image_uri())
        .execute(&mut *tx)
        .await?;

        // Insert price snapshot (only if at least one price exists)
        if let Some(prices) = &card.prices {
            let usd = parse_price(&prices.usd);
            let usd_foil = parse_price(&prices.usd_foil);
            let eur = parse_price(&prices.eur);
            let eur_foil = parse_price(&prices.eur_foil);
            let tix = parse_price(&prices.tix);

            if usd.is_some() || usd_foil.is_some() || eur.is_some() || eur_foil.is_some() || tix.is_some() {
                sqlx::query(
                    r#"
                    INSERT INTO price_history (card_id, recorded_at, price_usd, price_usd_foil, price_eur, price_eur_foil, price_tix)
                    VALUES ($1, CURRENT_DATE, $2, $3, $4, $5, $6)
                    ON CONFLICT (card_id, recorded_at) DO UPDATE SET
                        price_usd = EXCLUDED.price_usd,
                        price_usd_foil = EXCLUDED.price_usd_foil,
                        price_eur = EXCLUDED.price_eur,
                        price_eur_foil = EXCLUDED.price_eur_foil,
                        price_tix = EXCLUDED.price_tix
                    "#,
                )
                .bind(card.id)
                .bind(usd)
                .bind(usd_foil)
                .bind(eur)
                .bind(eur_foil)
                .bind(tix)
                .execute(&mut *tx)
                .await?;
            }
        }
    }

    tx.commit().await
}

/// Download the Scryfall bulk file to disk, then stream-parse and import it
/// in batches. Peak memory stays at a few batches of cards regardless of the
/// bulk file size (hundreds of MB), which matters on a 1GB Raspberry Pi 3.
///
/// The download is written to `$IMPORT_TMP_DIR` (default: current directory).
/// Avoid pointing it at a tmpfs `/tmp`, which lives in RAM.
pub async fn import_from_scryfall(pool: &PgPool, batch_limit: usize) -> Result<usize, BoxError> {
    let client = reqwest::Client::builder().user_agent(USER_AGENT).build()?;

    log::info!("Fetching bulk data manifest...");
    let url = get_bulk_download_url(&client).await?;

    let tmp_dir = std::env::var("IMPORT_TMP_DIR").unwrap_or_else(|_| ".".into());
    let path = Path::new(&tmp_dir).join(DOWNLOAD_FILE_NAME);
    let _cleanup = TempFileGuard(path.clone());

    log::info!("Downloading bulk data from {} to {}", url, path.display());
    let bytes = download_to_file(&client, &url, &path).await?;
    log::info!("Downloaded {} MB, importing...", bytes / (1024 * 1024));

    let (tx, mut rx) = mpsc::channel::<Vec<ScryfallCard>>(CHANNEL_CAPACITY);
    let parse_path = path.clone();
    let parser = tokio::task::spawn_blocking(move || parse_cards_streaming(&parse_path, batch_limit, tx));

    let mut imported = 0;
    while let Some(batch) = rx.recv().await {
        // On error, returning drops `rx`, which makes the parser thread stop.
        insert_batch(pool, &batch).await?;
        imported += batch.len();
        log::info!("  ...imported {}", imported);
    }
    let parsed = parser.await??;
    debug_assert_eq!(parsed, imported);

    // Refresh the materialized view for price movers
    log::info!("Refreshing daily_price_movers view...");
    if let Err(e) = sqlx::query("REFRESH MATERIALIZED VIEW CONCURRENTLY daily_price_movers")
        .execute(pool)
        .await
    {
        // CONCURRENTLY fails on a never-populated view; fall back to blocking refresh
        log::warn!("Concurrent refresh failed ({}), doing blocking refresh", e);
        sqlx::query("REFRESH MATERIALIZED VIEW daily_price_movers")
            .execute(pool)
            .await?;
    }

    log::info!("Import complete: {} cards processed", imported);
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn card_json(i: usize) -> String {
        format!(
            r#"{{"id":"00000000-0000-0000-0000-{:012}","name":"Card {}","set":"tst","prices":{{"usd":"1.{:02}"}},"unknown_field":[1,2,3]}}"#,
            i,
            i,
            i % 100
        )
    }

    fn write_fixture(name: &str, n: usize, gzip: bool, jsonl: bool) -> PathBuf {
        let cards: Vec<_> = (0..n).map(card_json).collect();
        let body = if jsonl {
            cards.join("\n") + "\n"
        } else {
            format!("[{}]", cards.join(",\n"))
        };
        let path = std::env::temp_dir().join(format!("mtg-importer-test-{}-{}", std::process::id(), name));
        let mut f = File::create(&path).unwrap();
        if gzip {
            let mut enc = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            enc.write_all(body.as_bytes()).unwrap();
            enc.finish().unwrap();
        } else {
            f.write_all(body.as_bytes()).unwrap();
        }
        path
    }

    /// Run the parser and collect batch sizes the receiver saw.
    fn run(path: &Path, limit: usize) -> (usize, Vec<usize>) {
        let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
        let p = path.to_path_buf();
        let handle = std::thread::spawn(move || parse_cards_streaming(&p, limit, tx).unwrap());
        let mut sizes = vec![];
        while let Some(b) = rx.blocking_recv() {
            sizes.push(b.len());
        }
        (handle.join().unwrap(), sizes)
    }

    #[test]
    fn parses_all_cards_in_batches() {
        let path = write_fixture("all.json", 1234, false, false);
        let (parsed, sizes) = run(&path, 0);
        std::fs::remove_file(&path).ok();
        assert_eq!(parsed, 1234);
        assert_eq!(sizes, vec![500, 500, 234]);
    }

    #[test]
    fn respects_limit_and_stops_early() {
        let path = write_fixture("limit.json", 1234, false, false);
        let (parsed, sizes) = run(&path, 700);
        std::fs::remove_file(&path).ok();
        assert_eq!(parsed, 700);
        assert_eq!(sizes, vec![500, 200]);
    }

    #[test]
    fn handles_gzip_files() {
        let path = write_fixture("gz.json.gz", 42, true, false);
        let (parsed, sizes) = run(&path, 0);
        std::fs::remove_file(&path).ok();
        assert_eq!(parsed, 42);
        assert_eq!(sizes, vec![42]);
    }

    #[test]
    fn parses_gzipped_jsonl() {
        let path = write_fixture("all.jsonl.gz", 1001, true, true);
        let (parsed, sizes) = run(&path, 0);
        std::fs::remove_file(&path).ok();
        assert_eq!(parsed, 1001);
        assert_eq!(sizes, vec![500, 500, 1]);
    }

    #[test]
    fn jsonl_respects_limit() {
        let path = write_fixture("limit.jsonl", 1234, false, true);
        let (parsed, sizes) = run(&path, 500);
        std::fs::remove_file(&path).ok();
        assert_eq!(parsed, 500);
        assert_eq!(sizes, vec![500]);
    }

    #[test]
    fn rejects_malformed_json() {
        let path = std::env::temp_dir().join(format!("mtg-importer-test-{}-bad.json", std::process::id()));
        std::fs::write(&path, r#"[{"id":"not-a-uuid","name":"x"}]"#).unwrap();
        let (tx, _rx) = mpsc::channel(CHANNEL_CAPACITY);
        let res = parse_cards_streaming(&path, 0, tx);
        std::fs::remove_file(&path).ok();
        assert!(res.is_err());
    }
}
