//! Data for the card detail page: price statistics, moving average, other
//! printings, format legality and buy links.

use chrono::{Duration, NaiveDate};
use rust_decimal::Decimal;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::currency::Currency;

/// Max printings listed (basic lands have hundreds).
pub const MAX_PRINTINGS: i64 = 100;

/// Statistics over a card's (date, price) history, sorted oldest first.
#[derive(Debug, Default, PartialEq)]
pub struct PriceStats {
    pub current: Option<(NaiveDate, Decimal)>,
    pub avg_7d: Option<Decimal>,
    pub avg_30d: Option<Decimal>,
    /// Change vs. the latest price at least 30 days before the current one.
    pub change_30d_pct: Option<Decimal>,
    pub high: Option<(NaiveDate, Decimal)>,
    pub low: Option<(NaiveDate, Decimal)>,
}

fn avg(values: impl Iterator<Item = Decimal>) -> Option<Decimal> {
    let (sum, n) = values.fold((Decimal::ZERO, 0u32), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| (sum / Decimal::from(n)).round_dp(2))
}

/// Average of the points within `days` calendar days ending at `end` (inclusive).
fn window_avg(points: &[(NaiveDate, Decimal)], end: NaiveDate, days: i64) -> Option<Decimal> {
    let start = end - Duration::days(days - 1);
    avg(points.iter().filter(|(d, _)| *d >= start && *d <= end).map(|(_, v)| *v))
}

pub fn price_stats(points: &[(NaiveDate, Decimal)]) -> PriceStats {
    let Some(&(last_date, last)) = points.last() else {
        return PriceStats::default();
    };
    let cutoff = last_date - Duration::days(30);
    let change_30d_pct = points
        .iter()
        .rev()
        .find(|(d, _)| *d <= cutoff)
        .filter(|(_, base)| !base.is_zero())
        .map(|(_, base)| ((last - base) / base * Decimal::from(100)).round_dp(1));

    // First occurrence wins on ties: "reached on" date.
    let mut high = points[0];
    let mut low = points[0];
    for &(d, v) in points {
        if v > high.1 {
            high = (d, v);
        }
        if v < low.1 {
            low = (d, v);
        }
    }

    PriceStats {
        current: Some((last_date, last)),
        avg_7d: window_avg(points, last_date, 7),
        avg_30d: window_avg(points, last_date, 30),
        change_30d_pct,
        high: Some(high),
        low: Some(low),
    }
}

/// Trailing moving average over `days` calendar days for each point.
pub fn moving_average(points: &[(NaiveDate, Decimal)], days: i64) -> Vec<Decimal> {
    points
        .iter()
        .map(|(d, _)| window_avg(points, *d, days).unwrap_or_default())
        .collect()
}

/// One row of the stats table, formatted for both currencies.
pub struct StatRow {
    pub label: &'static str,
    pub usd: String,
    pub eur: String,
    pub usd_class: &'static str,
    pub eur_class: &'static str,
}

fn dated(currency: Currency, v: Option<(NaiveDate, Decimal)>) -> String {
    v.map(|(d, v)| format!("{} ({})", currency.format(v), d)).unwrap_or_else(|| "\u{2014}".into())
}

fn pct(v: Option<Decimal>) -> (String, &'static str) {
    match v {
        Some(v) if v.is_sign_positive() && !v.is_zero() => (format!("+{}%", v), "gain"),
        Some(v) if v.is_sign_negative() && !v.is_zero() => (format!("{}%", v), "loss"),
        Some(v) => (format!("{}%", v), ""),
        None => ("\u{2014}".into(), ""),
    }
}

pub fn stat_rows(usd: &PriceStats, eur: &PriceStats) -> Vec<StatRow> {
    let (u, e) = (Currency::Usd, Currency::Eur);
    let plain = |label, us: String, eu: String| StatRow { label, usd: us, eur: eu, usd_class: "", eur_class: "" };
    let (usd_change, usd_class) = pct(usd.change_30d_pct);
    let (eur_change, eur_class) = pct(eur.change_30d_pct);
    vec![
        plain("Current", dated(u, usd.current), dated(e, eur.current)),
        plain("7-day average", u.format_opt(usd.avg_7d), e.format_opt(eur.avg_7d)),
        plain("30-day average", u.format_opt(usd.avg_30d), e.format_opt(eur.avg_30d)),
        StatRow { label: "30-day change", usd: usd_change, eur: eur_change, usd_class, eur_class },
        plain("All-time high", dated(u, usd.high), dated(e, eur.high)),
        plain("All-time low", dated(u, usd.low), dated(e, eur.low)),
    ]
}

/// Another printing of the same card (same oracle_id).
#[derive(Debug, FromRow)]
pub struct Printing {
    pub id: Uuid,
    pub set_code: String,
    pub set_name: String,
    pub collector_number: String,
    pub rarity: String,
    pub released_at: Option<NaiveDate>,
    pub price_usd: Option<Decimal>,
    pub price_eur: Option<Decimal>,
    pub owned: i64,
}

impl Printing {
    pub fn set_code_upper(&self) -> String {
        self.set_code.to_uppercase()
    }
    pub fn released(&self) -> String {
        self.released_at.map(|d| d.to_string()).unwrap_or_default()
    }
    pub fn usd(&self) -> String {
        Currency::Usd.format_opt(self.price_usd)
    }
    pub fn eur(&self) -> String {
        Currency::Eur.format_opt(self.price_eur)
    }
}

/// All printings sharing `oracle_id`, newest first, with their latest
/// prices and how many copies are in the collection. Returns the first
/// `MAX_PRINTINGS` and the total count.
pub async fn fetch_printings(pool: &PgPool, oracle_id: Uuid) -> Result<(Vec<Printing>, i64), sqlx::Error> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cards WHERE oracle_id = $1")
        .bind(oracle_id)
        .fetch_one(pool)
        .await?;
    let printings = sqlx::query_as::<_, Printing>(
        r#"
        SELECT c.id, c.set_code, c.set_name, c.collector_number, c.rarity, c.released_at,
               p.price_usd, p.price_eur, COALESCE(o.qty, 0) AS owned
        FROM cards c
        LEFT JOIN LATERAL (
            SELECT price_usd, price_eur FROM price_history
            WHERE card_id = c.id ORDER BY recorded_at DESC LIMIT 1
        ) p ON true
        LEFT JOIN (
            SELECT card_id, SUM(quantity)::bigint AS qty FROM collection GROUP BY card_id
        ) o ON o.card_id = c.id
        WHERE c.oracle_id = $1
        ORDER BY c.released_at DESC NULLS LAST, c.set_code, c.collector_number
        LIMIT $2
        "#,
    )
    .bind(oracle_id)
    .bind(MAX_PRINTINGS)
    .fetch_all(pool)
    .await?;
    Ok((printings, total))
}

/// Format legality badge.
pub struct Legality {
    pub format: &'static str,
    pub status: &'static str,
    pub class: &'static str,
}

pub const FORMATS: [(&str, &str); 8] = [
    ("standard", "Standard"),
    ("pioneer", "Pioneer"),
    ("modern", "Modern"),
    ("legacy", "Legacy"),
    ("vintage", "Vintage"),
    ("pauper", "Pauper"),
    ("commander", "Commander"),
    ("premodern", "Premodern"),
];

pub fn legalities(map: &Option<serde_json::Value>) -> Vec<Legality> {
    let Some(map) = map.as_ref().and_then(|m| m.as_object()) else {
        return vec![];
    };
    FORMATS
        .iter()
        .filter_map(|(key, format)| {
            let (status, class) = match map.get(*key)?.as_str()? {
                "legal" => ("Legal", "legal"),
                "banned" => ("Banned", "banned"),
                "restricted" => ("Restricted", "restricted"),
                _ => ("Not legal", "not-legal"),
            };
            Some(Legality { format, status, class })
        })
        .collect()
}

pub struct BuyLink {
    pub label: &'static str,
    pub url: String,
    /// False when it's a name search rather than Scryfall's product link.
    pub direct: bool,
}

/// Cardmarket and TCGplayer links: Scryfall's product links when known
/// (stored by the importer), otherwise a search by card name.
pub fn buy_links(name: &str, purchase_uris: &Option<serde_json::Value>) -> Vec<BuyLink> {
    let direct = |key: &str| {
        purchase_uris
            .as_ref()
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            // Only http(s): never put e.g. a javascript: URL into an href.
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(String::from)
    };
    let search = |base: &str, param: &str| {
        reqwest::Url::parse_with_params(base, &[(param, name)])
            .map(|u| u.to_string())
            .unwrap_or_else(|_| base.to_string())
    };
    let mut links = vec![];
    for (label, key, base, param) in [
        ("Cardmarket", "cardmarket", "https://www.cardmarket.com/en/Magic/Products/Search", "searchString"),
        ("TCGplayer", "tcgplayer", "https://www.tcgplayer.com/search/magic/product", "q"),
    ] {
        match direct(key) {
            Some(url) => links.push(BuyLink { label, url, direct: true }),
            None => links.push(BuyLink { label, url: search(base, param), direct: false }),
        }
    }
    if let Some(url) = direct("cardhoarder") {
        links.push(BuyLink { label: "Cardhoarder (MTGO)", url, direct: true });
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn p(date: &str, v: &str) -> (NaiveDate, Decimal) {
        (NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(), Decimal::from_str(v).unwrap())
    }

    #[test]
    fn stats_over_sparse_history() {
        let pts = vec![
            p("2026-01-01", "10"),
            p("2026-01-20", "30"), // all-time high
            p("2026-02-01", "5"),  // all-time low; latest <= current - 30d
            p("2026-02-25", "8"),
            p("2026-03-01", "12"),
            p("2026-03-03", "11"),
            p("2026-03-07", "9"),
        ];
        let s = price_stats(&pts);
        assert_eq!(s.current, Some(p("2026-03-07", "9")));
        assert_eq!(s.avg_7d, Some(Decimal::from_str("10.67").unwrap())); // 12, 11, 9
        assert_eq!(s.avg_30d, Some(Decimal::from_str("10").unwrap())); // 8, 12, 11, 9
        assert_eq!(s.change_30d_pct, Some(Decimal::from_str("80.0").unwrap())); // 5 -> 9
        assert_eq!(s.high, Some(p("2026-01-20", "30")));
        assert_eq!(s.low, Some(p("2026-02-01", "5")));
    }

    #[test]
    fn stats_edge_cases() {
        assert_eq!(price_stats(&[]), PriceStats::default());
        let one = price_stats(&[p("2026-01-01", "4")]);
        assert_eq!(one.change_30d_pct, None); // no price 30 days earlier
        assert_eq!(one.high, one.low);
        // ties keep the first date
        let tie = price_stats(&[p("2026-01-01", "4"), p("2026-01-02", "4")]);
        assert_eq!(tie.high, Some(p("2026-01-01", "4")));
    }

    #[test]
    fn moving_average_uses_calendar_window() {
        let pts = vec![p("2026-01-01", "1"), p("2026-01-05", "3"), p("2026-01-08", "5"), p("2026-01-20", "7")];
        let ma: Vec<String> = moving_average(&pts, 7).iter().map(|d| d.to_string()).collect();
        // 01-08 window is 01-02..01-08 -> (3+5)/2; 01-20 stands alone
        assert_eq!(ma, ["1", "2", "4", "7"]);
    }

    #[test]
    fn legality_badges_in_fixed_order() {
        let map = Some(serde_json::json!({"vintage": "restricted", "modern": "banned", "standard": "not_legal", "commander": "legal", "unknown": "legal"}));
        let got: Vec<_> = legalities(&map).iter().map(|l| format!("{}:{}", l.format, l.class)).collect();
        assert_eq!(got, ["Standard:not-legal", "Modern:banned", "Vintage:restricted", "Commander:legal"]);
        assert!(legalities(&None).is_empty());
    }

    #[test]
    fn buy_links_prefer_direct_and_reject_bad_schemes() {
        let uris = Some(serde_json::json!({
            "cardmarket": "https://www.cardmarket.com/en/Magic/Products/Singles/X/Y",
            "tcgplayer": "javascript:alert(1)",
        }));
        let links = buy_links("Jace, the Mind Sculptor", &uris);
        assert!(links[0].direct && links[0].url.ends_with("/Singles/X/Y"));
        assert!(!links[1].direct);
        assert_eq!(links[1].url, "https://www.tcgplayer.com/search/magic/product?q=Jace%2C+the+Mind+Sculptor");
        assert_eq!(links.len(), 2);
    }
}
