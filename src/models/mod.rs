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
    pub fn usd_value(&self) -> String {
        match &self.price_usd {
            Some(v) => v.to_string(),
            None => String::new(),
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
    pub fn small_image_uri(&self) -> Option<String> {
        self.image_uris
            .as_ref()
            .and_then(|u| u.small.clone())
            .or_else(|| {
                self.card_faces
                    .as_ref()
                    .and_then(|faces| faces.first())
                    .and_then(|f| f.image_uris.as_ref())
                    .and_then(|u| u.small.clone())
            })
    }
}
