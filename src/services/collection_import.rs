//! CSV import for the collection.
//!
//! Accepts exports from ManaBox, Moxfield, Deckbox-style files, this app's
//! own CSV export, or any CSV with recognizable headers. Headers are matched
//! loosely (case, spaces, underscores ignored) and the delimiter (`,` `;` tab)
//! is detected. Each row is matched to a printing, in order of reliability:
//! Scryfall ID -> set + collector number -> set + name -> name only (guess).

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use std::collections::HashMap;
use uuid::Uuid;

use crate::currency::Currency;
use crate::routes::form::parse_optional_amount;
use crate::services::collection::CONDITIONS;

pub const MAX_ROWS: usize = 50_000;
const MAX_QUANTITY: i32 = 100_000;
const MAX_NOTES_CHARS: usize = 500;

/// A problem with one CSV line. `skipped` rows are not imported at all;
/// otherwise the row is imported with the noted adjustment.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub line: usize,
    pub message: String,
    pub skipped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedRow {
    pub line: usize,
    pub scryfall_id: Option<Uuid>,
    pub name: Option<String>,
    /// Set code or set name (Moxfield's "Edition" is a code, Deckbox's a name).
    pub set: Option<String>,
    pub set_name: Option<String>,
    pub collector_number: Option<String>,
    pub quantity: i32,
    pub foil: bool,
    pub condition: String,
    pub price: Option<Decimal>,
    pub currency: Currency,
    pub acquired_on: Option<NaiveDate>,
    pub notes: Option<String>,
}

#[derive(Debug)]
pub struct Parsed {
    pub rows: Vec<ParsedRow>,
    pub issues: Vec<Issue>,
    pub source: &'static str,
}

#[derive(Clone, Copy)]
enum Col {
    ScryfallId,
    Name,
    Set,
    SetName,
    Number,
    Quantity,
    Foil,
    Condition,
    Price,
    Currency,
    Acquired,
    Notes,
}

/// Header aliases (normalized: lowercase alphanumerics), most specific first.
const ALIASES: &[(Col, &[&str])] = &[
    (Col::ScryfallId, &["scryfallid"]),
    (Col::Name, &["name", "cardname", "card"]),
    (Col::Set, &["setcode", "editioncode", "edition", "set"]),
    (Col::SetName, &["setname"]),
    (Col::Number, &["collectornumber", "cardnumber", "collectorno", "number", "cn"]),
    (Col::Quantity, &["quantity", "count", "qty", "amount"]),
    (Col::Foil, &["foil", "finish", "printing", "isfoil"]),
    (Col::Condition, &["condition", "cond"]),
    (Col::Price, &["purchaseprice", "pricepaid", "myprice", "price", "cost"]),
    (Col::Currency, &["purchasepricecurrency", "purchasecurrency", "currency"]),
    (Col::Acquired, &["acquiredon", "dateacquired", "purchasedate", "dateadded", "added"]),
    (Col::Notes, &["notes", "note", "comments", "comment"]),
];

fn normalize_header(h: &str) -> String {
    h.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn detect_delimiter(first_line: &str) -> u8 {
    [b',', b';', b'\t']
        .into_iter()
        .max_by_key(|d| first_line.bytes().filter(|b| b == d).count())
        .unwrap_or(b',')
}

pub fn normalize_condition(raw: &str) -> Option<&'static str> {
    let c = raw.trim().to_ascii_lowercase().replace(['_', '-'], " ");
    Some(match c.as_str() {
        "" | "nm" | "near mint" | "nearmint" | "mint" | "m" | "nm m" => "NM",
        "lp" | "lightly played" | "light played" | "excellent" | "ex" | "sp" | "slightly played" => "LP",
        "mp" | "moderately played" | "good" | "gd" | "played" | "pl" | "good (lightly played)" => "MP",
        "hp" | "heavily played" | "heavy played" => "HP",
        "dmg" | "damaged" | "poor" | "po" => "DMG",
        _ => return None,
    })
}

/// None = unrecognized value.
fn parse_foil(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "normal" | "nonfoil" | "non foil" | "non-foil" | "false" | "no" | "n" | "0" => Some(false),
        "foil" | "etched" | "true" | "yes" | "y" | "1" | "f" => Some(true),
        _ => None,
    }
}

fn parse_currency(raw: &str) -> Option<Currency> {
    match raw.trim() {
        "$" => Some(Currency::Usd),
        "\u{20ac}" => Some(Currency::Eur),
        s => Currency::parse(s),
    }
}

/// Decode an uploaded file: UTF-8 (BOM stripped), else Latin-1 / Windows
/// Excel encoding as a best effort.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Parse CSV text into rows. `default_currency` applies to purchase prices
/// when the file has no currency column.
pub fn parse_csv(text: &str, default_currency: Currency) -> Result<Parsed, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first_line = text.lines().find(|l| !l.trim().is_empty()).ok_or("The file is empty")?;
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(detect_delimiter(first_line))
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());

    let headers: Vec<String> = reader
        .headers()
        .map_err(|e| format!("Could not read the header row: {}", e))?
        .iter()
        .map(normalize_header)
        .collect();

    let mut cols: HashMap<u8, usize> = HashMap::new();
    for (col, aliases) in ALIASES {
        if let Some(idx) = aliases.iter().find_map(|a| headers.iter().position(|h| h == a)) {
            cols.insert(*col as u8, idx);
        }
    }
    if !cols.contains_key(&(Col::Name as u8)) && !cols.contains_key(&(Col::ScryfallId as u8)) {
        return Err("The CSV needs a \"Name\" or \"Scryfall ID\" column in its header row".into());
    }

    let source = if headers.iter().any(|h| h == "manaboxid") {
        "ManaBox"
    } else if headers.iter().any(|h| h == "tradelistcount") {
        "Moxfield / Deckbox"
    } else if headers.iter().any(|h| h == "currentunitprice") {
        "MTG Price Tracker export"
    } else {
        "CSV"
    };

    let mut rows = Vec::new();
    let mut issues = Vec::new();
    for (i, record) in reader.records().enumerate() {
        let line = i + 2; // 1-based, after the header
        let record = match record {
            Ok(r) => r,
            Err(e) => {
                issues.push(Issue { line, message: format!("Unreadable line: {}", e), skipped: true });
                continue;
            }
        };
        if record.iter().all(|f| f.is_empty()) {
            continue;
        }
        if rows.len() >= MAX_ROWS {
            return Err(format!("Too many rows: at most {} per import", MAX_ROWS));
        }
        let get = |c: Col| cols.get(&(c as u8)).and_then(|&i| record.get(i)).filter(|v| !v.is_empty());
        let mut note = |message: String, skipped: bool| issues.push(Issue { line, message, skipped });

        let scryfall_id = match get(Col::ScryfallId) {
            Some(v) => match Uuid::parse_str(v) {
                Ok(id) => Some(id),
                Err(_) => {
                    note(format!("Ignored invalid Scryfall ID \"{}\"", v), false);
                    None
                }
            },
            None => None,
        };
        let name = get(Col::Name).map(String::from);
        if scryfall_id.is_none() && name.is_none() {
            note("No card name or Scryfall ID".into(), true);
            continue;
        }

        let quantity = match get(Col::Quantity) {
            None => 1,
            Some(q) => match q.parse::<i32>() {
                Ok(q) if (1..=MAX_QUANTITY).contains(&q) => q,
                Ok(0) => {
                    note("Quantity is 0".into(), true);
                    continue;
                }
                _ => {
                    note(format!("Invalid quantity \"{}\"", q), true);
                    continue;
                }
            },
        };

        let foil = match get(Col::Foil) {
            None => false,
            Some(f) => parse_foil(f).unwrap_or_else(|| {
                note(format!("Unknown foil value \"{}\", imported as non-foil", f), false);
                false
            }),
        };

        let condition = match get(Col::Condition) {
            None => "NM",
            Some(c) => normalize_condition(c).unwrap_or_else(|| {
                note(format!("Unknown condition \"{}\", imported as NM", c), false);
                "NM"
            }),
        }
        .to_string();

        let mut currency = default_currency;
        let mut price = match parse_optional_amount("Price", &get(Col::Price).map(String::from)) {
            Ok(p) => p,
            Err(e) => {
                note(format!("{}; imported without a purchase price", e), false);
                None
            }
        };
        if let Some(c) = get(Col::Currency) {
            match parse_currency(c) {
                Some(cur) => currency = cur,
                None if price.is_some() => {
                    note(format!("Purchase price in unsupported currency \"{}\" was dropped", c), false);
                    price = None;
                }
                None => {}
            }
        }

        let acquired_on = match get(Col::Acquired) {
            None => None,
            Some(d) => {
                let date = d.get(..10).and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
                if date.is_none() {
                    note(format!("Ignored date \"{}\" (expected YYYY-MM-DD)", d), false);
                }
                date
            }
        };

        let notes = get(Col::Notes).map(|n| n.chars().take(MAX_NOTES_CHARS).collect());

        rows.push(ParsedRow {
            line,
            scryfall_id,
            name,
            set: get(Col::Set).map(String::from),
            set_name: get(Col::SetName).map(String::from),
            collector_number: get(Col::Number).map(String::from),
            quantity,
            foil,
            condition,
            price,
            currency,
            acquired_on,
            notes,
        });
    }

    Ok(Parsed { rows, issues, source })
}

// ── Matching rows to printings ───────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
pub struct CardRef {
    pub id: Uuid,
    pub name: String,
    pub set_code: String,
    pub set_name: String,
    pub collector_number: String,
    pub released_at: Option<NaiveDate>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MatchKind {
    ScryfallId,
    SetAndNumber,
    SetAndName,
    /// Only the name matched; the newest printing was picked.
    Guessed,
}

impl MatchKind {
    pub fn label(&self) -> &'static str {
        match self {
            MatchKind::ScryfallId => "Scryfall ID",
            MatchKind::SetAndNumber => "set + number",
            MatchKind::SetAndName => "set + name",
            MatchKind::Guessed => "name only (guessed printing)",
        }
    }
    pub fn is_guess(&self) -> bool {
        *self == MatchKind::Guessed
    }
}

#[derive(Debug)]
pub struct Matched {
    pub row: ParsedRow,
    pub card: CardRef,
    pub kind: MatchKind,
}

fn lc(s: &str) -> String {
    s.trim().to_lowercase()
}

/// Front face of "A // B" names; exports often list only the front face.
fn front_face(name: &str) -> &str {
    name.split(" // ").next().unwrap_or(name)
}

fn set_matches(card: &CardRef, set: &str) -> bool {
    let set = lc(set);
    lc(&card.set_code) == set || lc(&card.set_name) == set
}

/// Collector numbers sort numerically when possible ("2" < "10" < "10a").
fn number_key(n: &str) -> (u32, String) {
    let digits: String = n.chars().take_while(|c| c.is_ascii_digit()).collect();
    (digits.parse().unwrap_or(u32::MAX), n.to_string())
}

/// Pure matching step, given the candidate cards fetched from the DB.
pub fn match_rows(
    rows: Vec<ParsedRow>,
    by_id: &HashMap<Uuid, CardRef>,
    by_set_number: &HashMap<(String, String), Vec<CardRef>>,
    by_name: &HashMap<String, Vec<CardRef>>,
) -> (Vec<Matched>, Vec<Issue>) {
    let mut matched = Vec::new();
    let mut issues = Vec::new();

    for row in rows {
        let line = row.line;
        if let Some(card) = row.scryfall_id.and_then(|id| by_id.get(&id)) {
            matched.push(Matched { card: card.clone(), row, kind: MatchKind::ScryfallId });
            continue;
        }
        let set = row.set.as_deref().or(row.set_name.as_deref());

        // Set + collector number (set given as code or name).
        if let (Some(set), Some(num)) = (set, row.collector_number.as_deref()) {
            let hit = by_set_number.get(&(lc(set), lc(num))).and_then(|cards| {
                // Prefer the one whose name agrees, if a name was given.
                cards
                    .iter()
                    .find(|c| row.name.as_deref().is_none_or(|n| lc(front_face(&c.name)) == lc(front_face(n))))
                    .or(cards.first())
            });
            if let Some(card) = hit {
                matched.push(Matched { card: card.clone(), row, kind: MatchKind::SetAndNumber });
                continue;
            }
        }

        let Some(name) = row.name.as_deref() else {
            issues.push(Issue { line, message: "Scryfall ID not found and no card name to fall back on".into(), skipped: true });
            continue;
        };
        let Some(candidates) = by_name.get(&lc(front_face(name))) else {
            issues.push(Issue { line, message: format!("No card named \"{}\"", name), skipped: true });
            continue;
        };

        if let Some(set) = set {
            let mut in_set: Vec<&CardRef> = candidates.iter().filter(|c| set_matches(c, set)).collect();
            in_set.sort_by_key(|c| number_key(&c.collector_number));
            if let Some(card) = in_set.first() {
                if in_set.len() > 1 {
                    issues.push(Issue {
                        line,
                        message: format!(
                            "\"{}\" has {} printings in {}; picked #{} (add a collector number to choose)",
                            name, in_set.len(), card.set_code.to_uppercase(), card.collector_number
                        ),
                        skipped: false,
                    });
                }
                matched.push(Matched { card: (*card).clone(), row, kind: MatchKind::SetAndName });
                continue;
            }
            issues.push(Issue {
                line,
                message: format!("\"{}\" not found in set \"{}\"; guessed the newest printing", name, set),
                skipped: false,
            });
        }

        // Name only: newest printing is the best guess.
        let card = candidates
            .iter()
            .max_by_key(|c| (c.released_at, std::cmp::Reverse(number_key(&c.collector_number))))
            .expect("candidates are non-empty");
        matched.push(Matched { card: card.clone(), row, kind: MatchKind::Guessed });
    }
    (matched, issues)
}

const CARD_COLS: &str = "c.id, c.name, c.set_code, c.set_name, c.collector_number, c.released_at";

/// Fetch candidate printings in three batched queries, then match.
pub async fn resolve(pool: &PgPool, rows: Vec<ParsedRow>) -> Result<(Vec<Matched>, Vec<Issue>), sqlx::Error> {
    let ids: Vec<Uuid> = rows.iter().filter_map(|r| r.scryfall_id).collect();
    let by_id: HashMap<Uuid, CardRef> = sqlx::query_as::<_, CardRef>(&format!("SELECT {CARD_COLS} FROM cards c WHERE c.id = ANY($1)"))
        .bind(&ids)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();

    let pending = |r: &&ParsedRow| r.scryfall_id.is_none_or(|id| !by_id.contains_key(&id));

    let (sets, nums): (Vec<String>, Vec<String>) = rows
        .iter()
        .filter(pending)
        .filter_map(|r| Some((lc(r.set.as_deref().or(r.set_name.as_deref())?), lc(r.collector_number.as_deref()?))))
        .unzip();
    let mut by_set_number: HashMap<(String, String), Vec<CardRef>> = HashMap::new();
    if !sets.is_empty() {
        let found: Vec<(String, String, CardRef)> = sqlx::query_as::<_, (String, String, Uuid, String, String, String, String, Option<NaiveDate>)>(&format!(
            "SELECT DISTINCT k.s, k.n, {CARD_COLS}
             FROM UNNEST($1::text[], $2::text[]) AS k(s, n)
             JOIN cards c ON LOWER(c.collector_number) = k.n
                         AND (LOWER(c.set_code) = k.s OR LOWER(c.set_name) = k.s)"
        ))
        .bind(&sets)
        .bind(&nums)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|(s, n, id, name, set_code, set_name, collector_number, released_at)| {
            (s, n, CardRef { id, name, set_code, set_name, collector_number, released_at })
        })
        .collect();
        for (s, n, card) in found {
            by_set_number.entry((s, n)).or_default().push(card);
        }
    }

    let mut names: Vec<String> = rows.iter().filter(pending).filter_map(|r| r.name.as_deref().map(|n| lc(front_face(n)))).collect();
    names.sort();
    names.dedup();
    let mut by_name: HashMap<String, Vec<CardRef>> = HashMap::new();
    if !names.is_empty() {
        let found = sqlx::query_as::<_, CardRef>(&format!(
            "SELECT {CARD_COLS} FROM cards c
             WHERE LOWER(SPLIT_PART(c.name, ' // ', 1)) = ANY($1)"
        ))
        .bind(&names)
        .fetch_all(pool)
        .await?;
        for card in found {
            by_name.entry(lc(front_face(&card.name))).or_default().push(card);
        }
    }

    Ok(match_rows(rows, &by_id, &by_set_number, &by_name))
}

// ── Saving ───────────────────────────────────────────────────────────

/// A lot ready to insert. Serialized into the preview page's confirm form.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImportLot {
    pub card_id: Uuid,
    pub quantity: i32,
    pub foil: bool,
    pub condition: String,
    pub price: Option<Decimal>,
    pub currency: String,
    pub acquired_on: Option<NaiveDate>,
    pub notes: Option<String>,
}

impl From<&Matched> for ImportLot {
    fn from(m: &Matched) -> Self {
        Self {
            card_id: m.card.id,
            quantity: m.row.quantity,
            foil: m.row.foil,
            condition: m.row.condition.clone(),
            price: m.row.price,
            currency: m.row.currency.code().to_string(),
            acquired_on: m.row.acquired_on,
            notes: m.row.notes.clone(),
        }
    }
}

impl ImportLot {
    /// Re-validate data coming back from the browser.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_QUANTITY).contains(&self.quantity) {
            return Err(format!("invalid quantity {}", self.quantity));
        }
        if !CONDITIONS.contains(&self.condition.as_str()) {
            return Err(format!("invalid condition {}", self.condition));
        }
        if Currency::parse(&self.currency).is_none() || self.currency.is_empty() {
            return Err(format!("invalid currency {}", self.currency));
        }
        if self.price.is_some_and(|p| p.is_sign_negative()) {
            return Err("negative price".into());
        }
        if self.notes.as_ref().is_some_and(|n| n.chars().count() > MAX_NOTES_CHARS) {
            return Err("notes too long".into());
        }
        Ok(())
    }
}

/// Insert lots in one transaction; with `replace`, the existing collection
/// is deleted first. Returns the number of lots inserted.
pub async fn save(pool: &PgPool, lots: &[ImportLot], replace: bool) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    if replace {
        sqlx::query("DELETE FROM collection").execute(&mut *tx).await?;
    }
    let mut inserted = 0;
    for lot in lots {
        inserted += sqlx::query(
            "INSERT INTO collection (card_id, quantity, foil, condition, purchase_price,
                                     purchase_currency, acquired_on, notes)
             SELECT c.id, $2, $3, $4, $5, $6, $7, $8 FROM cards c WHERE c.id = $1",
        )
        .bind(lot.card_id)
        .bind(lot.quantity)
        .bind(lot.foil)
        .bind(&lot.condition)
        .bind(lot.price)
        .bind(&lot.currency)
        .bind(lot.acquired_on)
        .bind(&lot.notes)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    tx.commit().await?;
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    const MANABOX: &str = "Name,Set code,Set name,Collector number,Foil,Rarity,Quantity,ManaBox ID,Scryfall ID,Purchase price,Misprint,Altered,Condition,Language,Purchase price currency\n\
        Counterspell,DMR,Dominaria Remastered,45,normal,common,4,123,02da8709-4228-4fed-9d2d-781e686661df,1.5,false,false,near_mint,en,EUR\n\
        Counterspell,DMR,Dominaria Remastered,45,foil,common,1,124,02da8709-4228-4fed-9d2d-781e686661df,3,false,false,lightly_played,en,GBP\n";

    #[test]
    fn parses_manabox_export() {
        let p = parse_csv(MANABOX, Currency::Usd).unwrap();
        assert_eq!(p.source, "ManaBox");
        assert_eq!(p.rows.len(), 2);
        let r = &p.rows[0];
        assert_eq!(r.scryfall_id, Some(Uuid::parse_str("02da8709-4228-4fed-9d2d-781e686661df").unwrap()));
        assert_eq!((r.quantity, r.foil, r.condition.as_str()), (4, false, "NM"));
        assert_eq!((r.price, r.currency), (Some(d("1.5")), Currency::Eur));
        assert_eq!(r.set.as_deref(), Some("DMR"));
        assert_eq!(r.set_name.as_deref(), Some("Dominaria Remastered"));
        let r = &p.rows[1];
        assert_eq!((r.foil, r.condition.as_str(), r.price), (true, "LP", None));
        assert_eq!(p.issues, vec![Issue { line: 3, message: "Purchase price in unsupported currency \"GBP\" was dropped".into(), skipped: false }]);
    }

    #[test]
    fn parses_moxfield_export_with_semicolons_and_bom() {
        let csv = "\u{feff}\"Count\";\"Tradelist Count\";\"Name\";\"Edition\";\"Condition\";\"Language\";\"Foil\";\"Tags\";\"Last Modified\";\"Collector Number\";\"Alter\";\"Proxy\";\"Purchase Price\"\n\
            \"2\";\"0\";\"Fire // Ice\";\"mh2\";\"Moderately Played\";\"English\";\"etched\";\"\";\"2026-01-01 10:00:00\";\"290\";\"False\";\"False\";\"€2,50\"\n\
            \"0\";\"1\";\"Opt\";\"xln\";\"Near Mint\";\"English\";\"\";\"\";\"\";\"65\";\"False\";\"False\";\"\"\n\
            \"x\";\"0\";\"Opt\";\"xln\";\"Mint-ish\";\"English\";\"\";\"\";\"\";\"65\";\"False\";\"False\";\"\"\n";
        let p = parse_csv(csv, Currency::Eur).unwrap();
        assert_eq!(p.source, "Moxfield / Deckbox");
        assert_eq!(p.rows.len(), 1);
        let r = &p.rows[0];
        assert_eq!(r.name.as_deref(), Some("Fire // Ice"));
        assert_eq!((r.quantity, r.foil, r.condition.as_str()), (2, true, "MP"));
        assert_eq!((r.set.as_deref(), r.collector_number.as_deref()), (Some("mh2"), Some("290")));
        assert_eq!((r.price, r.currency), (Some(d("2.50")), Currency::Eur));
        let skipped: Vec<_> = p.issues.iter().filter(|i| i.skipped).map(|i| i.line).collect();
        assert_eq!(skipped, vec![3, 4]); // count 0, invalid count
    }

    #[test]
    fn parses_own_export_round_trip() {
        let csv = "name,set,collector_number,quantity,foil,condition,purchase_price,purchase_currency,acquired_on,current_unit_price,current_value,currency,price_date,scryfall_id,notes\n\
            \"Card, \"\"The\"\"\",LEA,1,2,true,HP,1.50,USD,2026-01-01,3.00,6.00,EUR,2026-12-08,00000000-0000-0000-0000-000000000001,\"a, b\"\n";
        let p = parse_csv(csv, Currency::Eur).unwrap();
        assert_eq!(p.source, "MTG Price Tracker export");
        let r = &p.rows[0];
        assert_eq!(r.name.as_deref(), Some("Card, \"The\""));
        // purchase_currency wins over the valuation "currency" column
        assert_eq!((r.price, r.currency), (Some(d("1.50")), Currency::Usd));
        assert_eq!(r.acquired_on, NaiveDate::from_ymd_opt(2026, 1, 1));
        assert_eq!((r.condition.as_str(), r.notes.as_deref()), ("HP", Some("a, b")));
        assert!(p.issues.is_empty());
    }

    #[test]
    fn rejects_files_without_name_column() {
        assert!(parse_csv("foo,bar\n1,2\n", Currency::Usd).is_err());
        assert!(parse_csv("   \n", Currency::Usd).is_err());
    }

    #[test]
    fn decodes_latin1_fallback() {
        assert_eq!(decode(b"\xEF\xBB\xBFName\nJ\xC3\xB6tun"), "Name\nJötun");
        assert_eq!(decode(b"Name\nJ\xF6tun"), "Name\nJötun");
    }

    fn card(id: u128, name: &str, set: &str, num: &str, released: &str) -> CardRef {
        CardRef {
            id: Uuid::from_u128(id),
            name: name.into(),
            set_code: set.into(),
            set_name: format!("Set {}", set.to_uppercase()),
            collector_number: num.into(),
            released_at: NaiveDate::parse_from_str(released, "%Y-%m-%d").ok(),
        }
    }

    fn row(line: usize, id: Option<u128>, name: Option<&str>, set: Option<&str>, num: Option<&str>) -> ParsedRow {
        ParsedRow {
            line,
            scryfall_id: id.map(Uuid::from_u128),
            name: name.map(String::from),
            set: set.map(String::from),
            set_name: None,
            collector_number: num.map(String::from),
            quantity: 1,
            foil: false,
            condition: "NM".into(),
            price: None,
            currency: Currency::Usd,
            acquired_on: None,
            notes: None,
        }
    }

    #[test]
    fn matches_in_order_of_reliability() {
        let a = card(1, "Opt", "xln", "65", "2017-09-29");
        let b = card(2, "Opt", "dom", "60", "2018-04-27");
        let c = card(3, "Fire // Ice", "mh2", "290", "2021-06-18");
        let d1 = card(4, "Island", "unf", "10", "2022-10-07");
        let d2 = card(5, "Island", "unf", "2", "2022-10-07");
        let by_id = HashMap::from([(a.id, a.clone())]);
        let by_sn = HashMap::from([(("dom".to_string(), "60".to_string()), vec![b.clone()])]);
        let by_name = HashMap::from([
            ("opt".to_string(), vec![a.clone(), b.clone()]),
            ("fire".to_string(), vec![c.clone()]),
            ("island".to_string(), vec![d1.clone(), d2.clone()]),
        ]);
        let rows = vec![
            row(2, Some(1), Some("Opt"), None, None),           // Scryfall ID
            row(3, Some(99), Some("Opt"), Some("DOM"), Some("60")), // unknown ID -> set+number
            row(4, None, Some("Opt"), Some("Set XLN"), None),   // set *name* + card name
            row(5, None, Some("Opt"), None, None),              // name only -> newest (dom)
            row(6, None, Some("Fire"), Some("mh2"), None),      // front face of "Fire // Ice"
            row(7, None, Some("Island"), Some("unf"), None),    // 2 printings in set -> lowest number
            row(8, None, Some("Opt"), Some("zzz"), None),       // unknown set -> guess
            row(9, None, Some("Nonexistent"), None, None),      // skipped
        ];
        let (m, issues) = match_rows(rows, &by_id, &by_sn, &by_name);
        let got: Vec<_> = m.iter().map(|m| (m.row.line, m.card.id.as_u128(), m.kind)).collect();
        assert_eq!(
            got,
            vec![
                (2, 1, MatchKind::ScryfallId),
                (3, 2, MatchKind::SetAndNumber),
                (4, 1, MatchKind::SetAndName),
                (5, 2, MatchKind::Guessed),
                (6, 3, MatchKind::SetAndName),
                (7, 5, MatchKind::SetAndName),
                (8, 2, MatchKind::Guessed),
            ]
        );
        let lines: Vec<_> = issues.iter().map(|i| (i.line, i.skipped)).collect();
        assert_eq!(lines, vec![(7, false), (8, false), (9, true)]);
    }

    #[test]
    fn validates_lots_from_the_browser() {
        let ok = ImportLot {
            card_id: Uuid::nil(),
            quantity: 1,
            foil: false,
            condition: "NM".into(),
            price: None,
            currency: "EUR".into(),
            acquired_on: None,
            notes: None,
        };
        assert!(ok.validate().is_ok());
        assert!(ImportLot { quantity: 0, ..ok.clone() }.validate().is_err());
        assert!(ImportLot { condition: "MINT".into(), ..ok.clone() }.validate().is_err());
        assert!(ImportLot { currency: "".into(), ..ok.clone() }.validate().is_err());
        assert!(ImportLot { currency: "GBP".into(), ..ok.clone() }.validate().is_err());
        assert!(ImportLot { price: Some(d("-1")), ..ok }.validate().is_err());
    }
}
