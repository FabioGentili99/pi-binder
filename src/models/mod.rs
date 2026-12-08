use chrono::{NaiveDate, DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

// ── Database models ──────────────────────────────────────────────

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Card {
    pub id: Uuid,
    pub oracle_id: Option<Uuid>,
    pub name: String,
    pub set_code: String,
    pub set_name: String,
    pub collector_number: String,
    pub rarity: String,
    pub mana_cost: Option<String>,
    pub cmc: Option<f32>,
    pub type_line: Option<String>,
    pub oracle_text: Option<String>,
    pub colors: Option<Vec<String>>,
    pub color_identity: Option<Vec<String>>,
    pub image_uri: Option<String>,
    pub scryfall_uri: Option<String>,
    pub released_at: Option<NaiveDate>,
    pub layout: Option<String>,
    pub legalities: Option<serde_json::Value>,
    pub updated_at: DateTime<Utc>,
    pub purchase_uris: Option<serde_json::Value>,
    pub image_uri_normal: Option<String>,
}

impl Card {
    pub fn set_code_upper(&self) -> String {
        self.set_code.to_uppercase()
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct PricePoint {
    pub recorded_at: NaiveDate,
    pub price_usd: Option<Decimal>,
    pub price_usd_foil: Option<Decimal>,
    pub price_eur: Option<Decimal>,
    pub price_eur_foil: Option<Decimal>,
    pub price_tix: Option<Decimal>,
}

impl PricePoint {
    pub fn usd_display(&self) -> String {
        match &self.price_usd {
            Some(v) => format!("${}", v),
            None => "\u{2014}".to_string(),
        }
    }
    pub fn usd_foil_display(&self) -> String {
        match &self.price_usd_foil {
            Some(v) => format!("${}", v),
            None => "\u{2014}".to_string(),
        }
    }
    pub fn eur_display(&self) -> String {
        match &self.price_eur {
            Some(v) => format!("\u{20ac}{}", v),
            None => "\u{2014}".to_string(),
        }
    }
    pub fn eur_foil_display(&self) -> String {
        match &self.price_eur_foil {
            Some(v) => format!("\u{20ac}{}", v),
            None => "\u{2014}".to_string(),
        }
    }
    pub fn tix_display(&self) -> String {
        match &self.price_tix {
            Some(v) => v.to_string(),
            None => "\u{2014}".to_string(),
        }
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct PriceMover {
    pub card_id: Uuid,
    pub name: String,
    pub set_code: String,
    pub set_name: String,
    pub image_uri: Option<String>,
    pub current_price: Option<Decimal>,
    pub previous_price: Option<Decimal>,
    pub abs_change: Option<Decimal>,
    pub pct_change: Option<Decimal>,
    pub recorded_at: NaiveDate,
}

impl PriceMover {
    pub fn current_display(&self) -> String {
        match &self.current_price {
            Some(v) => v.to_string(),
            None => String::new(),
        }
    }
    pub fn previous_display(&self) -> String {
        match &self.previous_price {
            Some(v) => v.to_string(),
            None => String::new(),
        }
    }
    pub fn abs_change_display(&self) -> String {
        match &self.abs_change {
            Some(v) => v.to_string(),
            None => String::new(),
        }
    }
    pub fn pct_change_gain_display(&self) -> String {
        match &self.pct_change {
            Some(v) => format!("+{}%", v),
            None => String::new(),
        }
    }
    pub fn pct_change_loss_display(&self) -> String {
        match &self.pct_change {
            Some(v) => format!("{}%", v),
            None => String::new(),
        }
    }
    pub fn set_code_upper(&self) -> String {
        self.set_code.to_uppercase()
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct CardSearchResult {
    pub id: Uuid,
    pub name: String,
    pub set_code: String,
    pub set_name: String,
    pub rarity: String,
    pub mana_cost: Option<String>,
    pub type_line: Option<String>,
    pub image_uri: Option<String>,
    pub latest_price_usd: Option<Decimal>,
}

impl CardSearchResult {
    pub fn price_display(&self) -> String {
        match &self.latest_price_usd {
            Some(v) => format!("${}", v),
            None => String::new(),
        }
    }
    pub fn has_price(&self) -> bool {
        self.latest_price_usd.is_some()
    }
    pub fn set_code_upper(&self) -> String {
        self.set_code.to_uppercase()
    }
}

// ── Watchlist & alerts ───────────────────────────────────────────

fn usd(v: &Option<Decimal>) -> String {
    match v {
        Some(v) => format!("${:.2}", v),
        None => "\u{2014}".to_string(),
    }
}

/// Percent change from `from` to `to`, rounded to 1 decimal.
fn pct_change(from: &Option<Decimal>, to: &Option<Decimal>) -> Option<Decimal> {
    match (from, to) {
        (Some(f), Some(t)) if !f.is_zero() => Some(((t - f) / f * Decimal::from(100)).round_dp(1)),
        _ => None,
    }
}

fn signed_pct(p: Option<Decimal>) -> String {
    match p {
        Some(p) if p.is_sign_positive() && !p.is_zero() => format!("+{}%", p),
        Some(p) => format!("{}%", p),
        None => "\u{2014}".to_string(),
    }
}

fn gain_loss_class(p: Option<Decimal>) -> &'static str {
    match p {
        Some(p) if p.is_sign_positive() && !p.is_zero() => "gain",
        Some(p) if p.is_sign_negative() && !p.is_zero() => "loss",
        _ => "",
    }
}

fn input_value(v: &Option<Decimal>) -> String {
    v.map(|d| d.normalize().to_string()).unwrap_or_default()
}

/// A watched card with its latest two USD prices.
#[derive(Debug, Clone, FromRow)]
pub struct WatchlistEntry {
    pub card_id: Uuid,
    pub name: String,
    pub set_code: String,
    pub image_uri: Option<String>,
    pub added_at: DateTime<Utc>,
    pub added_price_usd: Option<Decimal>,
    pub alert_above_usd: Option<Decimal>,
    pub alert_below_usd: Option<Decimal>,
    pub alert_pct_change: Option<Decimal>,
    pub current_price: Option<Decimal>,
    pub price_date: Option<NaiveDate>,
    pub previous_price: Option<Decimal>,
}

impl WatchlistEntry {
    pub fn set_code_upper(&self) -> String {
        self.set_code.to_uppercase()
    }
    pub fn current_display(&self) -> String {
        usd(&self.current_price)
    }
    pub fn price_date_display(&self) -> String {
        self.price_date.map(|d| d.to_string()).unwrap_or_default()
    }
    pub fn daily_change_display(&self) -> String {
        signed_pct(pct_change(&self.previous_price, &self.current_price))
    }
    pub fn daily_change_class(&self) -> &'static str {
        gain_loss_class(pct_change(&self.previous_price, &self.current_price))
    }
    pub fn added_price_display(&self) -> String {
        usd(&self.added_price_usd)
    }
    pub fn since_added_display(&self) -> String {
        signed_pct(pct_change(&self.added_price_usd, &self.current_price))
    }
    pub fn since_added_class(&self) -> &'static str {
        gain_loss_class(pct_change(&self.added_price_usd, &self.current_price))
    }
    pub fn added_on(&self) -> String {
        self.added_at.format("%Y-%m-%d").to_string()
    }
    pub fn above_input(&self) -> String {
        input_value(&self.alert_above_usd)
    }
    pub fn below_input(&self) -> String {
        input_value(&self.alert_below_usd)
    }
    pub fn pct_input(&self) -> String {
        input_value(&self.alert_pct_change)
    }
}

/// A triggered alert joined with its card, for display and notifications.
#[derive(Debug, Clone, FromRow)]
pub struct PriceAlert {
    pub id: i64,
    pub card_id: Uuid,
    pub name: String,
    pub set_code: String,
    pub triggered_on: NaiveDate,
    pub kind: String,
    pub threshold: Decimal,
    pub price_usd: Decimal,
    pub previous_price_usd: Option<Decimal>,
    pub notified_at: Option<DateTime<Utc>>,
}

impl PriceAlert {
    pub fn set_code_upper(&self) -> String {
        self.set_code.to_uppercase()
    }
    pub fn is_up(&self) -> bool {
        match self.kind.as_str() {
            "above" => true,
            "below" => false,
            _ => self.previous_price_usd.is_some_and(|p| self.price_usd > p),
        }
    }
    /// e.g. "rose to $12.50 (alert at >= $12.00)"
    pub fn description(&self) -> String {
        let price = format!("${:.2}", self.price_usd);
        match self.kind.as_str() {
            "above" => format!("rose to {} (alert at >= ${:.2})", price, self.threshold),
            "below" => format!("fell to {} (alert at <= ${:.2})", price, self.threshold),
            _ => {
                let change = signed_pct(pct_change(&self.previous_price_usd, &Some(self.price_usd)));
                format!(
                    "moved {} in a day, {} -> {} (alert at {}%)",
                    change,
                    usd(&self.previous_price_usd),
                    price,
                    self.threshold.normalize()
                )
            }
        }
    }
    pub fn notified(&self) -> bool {
        self.notified_at.is_some()
    }
}

// ── Scryfall API models (for deserialization) ────────────────────

#[derive(Debug, Deserialize)]
pub struct ScryfallBulkDataList {
    pub data: Vec<ScryfallBulkDataItem>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallBulkDataItem {
    #[serde(rename = "type")]
    pub data_type: String,
    /// Legacy: JSON array file. No longer present in Scryfall's manifest.
    pub download_uri: Option<String>,
    /// Gzipped JSON Lines file (one card object per line).
    pub jsonl_download_uri: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallCard {
    pub id: Uuid,
    pub oracle_id: Option<Uuid>,
    pub name: String,
    #[serde(default)]
    pub set: String,
    #[serde(default)]
    pub set_name: String,
    #[serde(default)]
    pub collector_number: String,
    #[serde(default)]
    pub rarity: String,
    pub mana_cost: Option<String>,
    pub cmc: Option<f64>,
    pub type_line: Option<String>,
    pub oracle_text: Option<String>,
    pub colors: Option<Vec<String>>,
    pub color_identity: Option<Vec<String>>,
    pub image_uris: Option<ScryfallImageUris>,
    pub card_faces: Option<Vec<ScryfallCardFace>>,
    pub scryfall_uri: Option<String>,
    pub released_at: Option<String>,
    pub layout: Option<String>,
    pub legalities: Option<serde_json::Value>,
    pub prices: Option<ScryfallPrices>,
    pub purchase_uris: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallImageUris {
    pub small: Option<String>,
    pub normal: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallCardFace {
    pub image_uris: Option<ScryfallImageUris>,
}

#[derive(Debug, Deserialize)]
pub struct ScryfallPrices {
    pub usd: Option<String>,
    pub usd_foil: Option<String>,
    pub eur: Option<String>,
    pub eur_foil: Option<String>,
    pub tix: Option<String>,
}

impl ScryfallCard {
    /// Card image of one size; double-faced cards keep images per face,
    /// so fall back to the front face.
    fn image(&self, pick: fn(&ScryfallImageUris) -> Option<String>) -> Option<String> {
        self.image_uris.as_ref().and_then(pick).or_else(|| {
            self.card_faces
                .as_ref()
                .and_then(|faces| faces.first())
                .and_then(|f| f.image_uris.as_ref())
                .and_then(pick)
        })
    }

    pub fn small_image_uri(&self) -> Option<String> {
        self.image(|u| u.small.clone())
    }

    pub fn normal_image_uri(&self) -> Option<String> {
        self.image(|u| u.normal.clone())
    }
}
