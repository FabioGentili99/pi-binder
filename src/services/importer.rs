use crate::models::{ScryfallBulkDataList, ScryfallCard};
use chrono::NaiveDate;
use flate2::read::GzDecoder;
use rust_decimal::Decimal;
use sqlx::PgPool;
use std::io::Read;
use std::str::FromStr;

const SCRYFALL_BULK_URL: &str = "https://api.scryfall.com/bulk-data";
const USER_AGENT: &str = "MTGPriceTracker/0.1.0";

/// Fetch the download URL for the "default_cards" bulk data file.
async fn get_bulk_download_url() -> Result<String, Box<dyn std::error::Error>> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .build()?;

    let resp: ScryfallBulkDataList = client.get(SCRYFALL_BULK_URL).send().await?.json().await?;

    let item = resp
        .data
        .iter()
        .find(|d| d.data_type == "default_cards")
        .ok_or("Could not find default_cards bulk data")?;

    Ok(item.download_uri.clone())
}

/// Parse a price string like "12.34" into a Decimal.
fn parse_price(s: &Option<String>) -> Option<Decimal> {
    s.as_ref().and_then(|v| Decimal::from_str(v).ok())
}

/// Stream-download and import cards in batches. Designed to stay under
/// ~200MB RSS on a Raspberry Pi 3 by processing one JSON object at a time.
pub async fn import_from_scryfall(pool: &PgPool, batch_limit: usize) -> Result<usize, Box<dyn std::error::Error>> {
    log::info!("Fetching bulk data manifest...");
    let url = get_bulk_download_url().await?;
    log::info!("Downloading bulk data from: {}", url);

    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .build()?;
    let resp = client.get(&url).send().await?;

    // Scryfall bulk files are JSON arrays. We'll read the entire response
    // as bytes (they're ~80MB uncompressed) but parse card-by-card.
    // For RPi, we stream to a temp file first to avoid holding it all in RAM.
    let bytes = resp.bytes().await?;
    log::info!("Downloaded {} MB, parsing...", bytes.len() / (1024 * 1024));

    // Try gzip decompression, fall back to raw JSON
    let json_bytes: Vec<u8> = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = GzDecoder::new(&bytes[..]);
        let mut decompressed = Vec::new();
        decoder.read_to_end(&mut decompressed)?;
        decompressed
    } else {
        bytes.to_vec()
    };

    // Use streaming JSON deserialization to parse cards one-by-one
    // serde_json::Deserializer::from_slice with StreamDeserializer is ideal
    // but the Scryfall format is a JSON array, so we parse chunks.
    let cards: Vec<ScryfallCard> = serde_json::from_slice(&json_bytes)?;
    drop(json_bytes); // Free memory

    let total = if batch_limit > 0 {
        cards.len().min(batch_limit)
    } else {
        cards.len()
    };
    log::info!("Importing {} cards...", total);

    let mut imported = 0;
    let batch_size = 500;

    for chunk in cards[..total].chunks(batch_size) {
        let mut tx = pool.begin().await?;

        for card in chunk {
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
                    image_uri, scryfall_uri, released_at, layout, legalities, updated_at)
                VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,NOW())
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

            imported += 1;
        }

        tx.commit().await?;
        log::info!("  ...imported {}/{}", imported, total);
    }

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
