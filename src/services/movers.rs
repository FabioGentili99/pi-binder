//! Price movers over a chosen window, price type and filters, read from the
//! `price_changes` materialized view (refreshed after every import).

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::currency::Currency;
use crate::routes::form::parse_optional_amount;
use crate::services::card_page::FORMATS;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Window {
    Previous,
    Days7,
    Days30,
    Days90,
}

impl Window {
    pub const ALL: [Window; 4] = [Window::Previous, Window::Days7, Window::Days30, Window::Days90];

    pub fn param(&self) -> &'static str {
        match self {
            Window::Previous => "1",
            Window::Days7 => "7",
            Window::Days30 => "30",
            Window::Days90 => "90",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Window::Previous => "Previous snapshot",
            Window::Days7 => "7 days",
            Window::Days30 => "30 days",
            Window::Days90 => "90 days",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.param() == s.trim())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PriceKind {
    Usd,
    UsdFoil,
    Eur,
    EurFoil,
}

impl PriceKind {
    pub const ALL: [PriceKind; 4] = [PriceKind::Usd, PriceKind::UsdFoil, PriceKind::Eur, PriceKind::EurFoil];

    /// Column prefix in price_changes; also the URL parameter value.
    pub fn param(&self) -> &'static str {
        match self {
            PriceKind::Usd => "usd",
            PriceKind::UsdFoil => "usd_foil",
            PriceKind::Eur => "eur",
            PriceKind::EurFoil => "eur_foil",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            PriceKind::Usd => "USD",
            PriceKind::UsdFoil => "USD foil",
            PriceKind::Eur => "EUR",
            PriceKind::EurFoil => "EUR foil",
        }
    }
    pub fn currency(&self) -> Currency {
        match self {
            PriceKind::Usd | PriceKind::UsdFoil => Currency::Usd,
            PriceKind::Eur | PriceKind::EurFoil => Currency::Eur,
        }
    }
    pub fn non_foil(currency: Currency) -> Self {
        match currency {
            Currency::Usd => PriceKind::Usd,
            Currency::Eur => PriceKind::Eur,
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.param() == s.trim())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sort {
    Absolute,
    Percent,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scope {
    All,
    Watchlist,
    Collection,
}

/// Raw query-string parameters.
#[derive(Debug, Default, Deserialize)]
pub struct MoversParams {
    pub window: Option<String>,
    pub price: Option<String>,
    pub sort: Option<String>,
    pub scope: Option<String>,
    pub min: Option<String>,
    pub format: Option<String>,
    pub set: Option<String>,
}

/// Validated query. Invalid parameters fall back to defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct MoversQuery {
    pub window: Window,
    pub price: PriceKind,
    pub sort: Sort,
    pub scope: Scope,
    pub min_price: Decimal,
    pub format: Option<&'static str>,
    pub set: Option<String>,
    pub limit: i64,
}

/// Default minimum price when sorting by percentage, where cheap cards
/// (e.g. $0.05 -> $0.15 = +200%) and data glitches (e.g. $52 -> $0.02)
/// would otherwise fill the list. The minimum applies to both prices.
pub const DEFAULT_PCT_MIN: Decimal = Decimal::from_parts(1, 0, 0, false, 0);

impl MoversQuery {
    pub fn from_params(p: &MoversParams, default_currency: Currency) -> Self {
        let sort = match p.sort.as_deref() {
            Some("pct") => Sort::Percent,
            _ => Sort::Absolute,
        };
        let min_price = match parse_optional_amount("min", &p.min) {
            Ok(Some(v)) => v,
            // Field present but empty -> no minimum; absent -> sort default.
            Ok(None) if p.min.is_some() => Decimal::ZERO,
            _ if sort == Sort::Percent => DEFAULT_PCT_MIN,
            _ => Decimal::ZERO,
        };
        Self {
            window: p.window.as_deref().and_then(Window::parse).unwrap_or(Window::Previous),
            price: p.price.as_deref().and_then(PriceKind::parse).unwrap_or(PriceKind::non_foil(default_currency)),
            sort,
            scope: match p.scope.as_deref() {
                Some("watchlist") => Scope::Watchlist,
                Some("collection") => Scope::Collection,
                _ => Scope::All,
            },
            min_price,
            format: p.format.as_deref().and_then(|f| FORMATS.iter().find(|(k, _)| *k == f).map(|(k, _)| *k)),
            set: p
                .set
                .as_deref()
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty() && s.len() <= 8 && s.chars().all(|c| c.is_ascii_alphanumeric())),
            limit: 50,
        }
    }

    pub fn sort_param(&self) -> &'static str {
        match self.sort {
            Sort::Absolute => "abs",
            Sort::Percent => "pct",
        }
    }
    pub fn scope_param(&self) -> &'static str {
        match self.scope {
            Scope::All => "all",
            Scope::Watchlist => "watchlist",
            Scope::Collection => "collection",
        }
    }
    pub fn min_input(&self) -> String {
        if self.min_price.is_zero() { String::new() } else { self.min_price.normalize().to_string() }
    }
    pub fn set_input(&self) -> String {
        self.set.clone().unwrap_or_default().to_uppercase()
    }
    pub fn format_param(&self) -> &'static str {
        self.format.unwrap_or("")
    }
}

/// SQL for gainers or losers. Every interpolated identifier comes from the
/// enums above; user values ($1..$4) are bound parameters.
pub fn build_sql(q: &MoversQuery, gainers: bool) -> String {
    let now = format!("pc.{}_now", q.price.param());
    let base = format!("pc.{}_{}", q.price.param(), q.window.param());
    let direction = if gainers { ">" } else { "<" };
    let order_col = match q.sort {
        Sort::Absolute => "abs_change",
        Sort::Percent => "pct_change",
    };
    let order_dir = if gainers { "DESC" } else { "ASC" };
    let scope = match q.scope {
        Scope::All => "",
        Scope::Watchlist => "AND pc.card_id IN (SELECT card_id FROM watchlist)",
        Scope::Collection => "AND pc.card_id IN (SELECT card_id FROM collection)",
    };
    format!(
        r#"
        SELECT pc.card_id, c.name, c.set_code, c.image_uri,
               {now} AS current_price, {base} AS previous_price,
               {now} - {base} AS abs_change,
               ROUND(({now} - {base}) / {base} * 100, 1) AS pct_change
        FROM price_changes pc
        JOIN cards c ON c.id = pc.card_id
        WHERE {base} > 0 AND {now} {direction} {base}
          AND LEAST({now}, {base}) >= $1
          AND ($2::text IS NULL OR c.legalities ->> $2 IN ('legal', 'restricted'))
          AND ($3::text IS NULL OR c.set_code = $3)
          {scope}
        ORDER BY {order_col} {order_dir}, c.name
        LIMIT $4
        "#
    )
}

#[derive(Debug, FromRow)]
struct MoverRow {
    card_id: Uuid,
    name: String,
    set_code: String,
    image_uri: Option<String>,
    current_price: Decimal,
    previous_price: Decimal,
    abs_change: Decimal,
    pct_change: Decimal,
}

/// Display-ready mover.
pub struct MoverView {
    pub card_id: Uuid,
    pub name: String,
    pub set_code: String,
    pub image_uri: Option<String>,
    pub previous: String,
    pub current: String,
    pub change: String,
    pub pct: String,
}

impl MoverView {
    fn new(r: MoverRow, currency: Currency) -> Self {
        let sign = if r.abs_change.is_sign_positive() { "+" } else { "" };
        Self {
            card_id: r.card_id,
            name: r.name,
            set_code: r.set_code.to_uppercase(),
            image_uri: r.image_uri,
            previous: currency.format(r.previous_price),
            current: currency.format(r.current_price),
            change: format!("{}{}", sign, currency.format(r.abs_change)),
            pct: format!("{}{}%", sign, r.pct_change),
        }
    }
}

pub async fn fetch(pool: &PgPool, q: &MoversQuery, gainers: bool) -> Result<Vec<MoverView>, sqlx::Error> {
    let rows = sqlx::query_as::<_, MoverRow>(&build_sql(q, gainers))
        .bind(q.min_price)
        .bind(q.format)
        .bind(&q.set)
        .bind(q.limit)
        .fetch_all(pool)
        .await?;
    let currency = q.price.currency();
    Ok(rows.into_iter().map(|r| MoverView::new(r, currency)).collect())
}

/// Latest snapshot date and the comparison date for each window.
#[derive(Debug, FromRow)]
pub struct SnapshotDates {
    pub latest: NaiveDate,
    pub d1: Option<NaiveDate>,
    pub d7: Option<NaiveDate>,
    pub d30: Option<NaiveDate>,
    pub d90: Option<NaiveDate>,
}

impl SnapshotDates {
    pub fn base(&self, w: &Window) -> Option<NaiveDate> {
        match w {
            Window::Previous => self.d1,
            Window::Days7 => self.d7,
            Window::Days30 => self.d30,
            Window::Days90 => self.d90,
        }
    }
}

pub async fn snapshot_dates(pool: &PgPool) -> Result<Option<SnapshotDates>, sqlx::Error> {
    sqlx::query_as("SELECT latest, d1, d7, d30, d90 FROM price_changes LIMIT 1")
        .fetch_optional(pool)
        .await
}

/// Refresh after an import; falls back to a blocking refresh when a
/// concurrent one isn't possible (e.g. the view was never populated).
pub async fn refresh(pool: &PgPool) -> Result<(), sqlx::Error> {
    if let Err(e) = sqlx::query("REFRESH MATERIALIZED VIEW CONCURRENTLY price_changes").execute(pool).await {
        log::warn!("Concurrent refresh failed ({}), doing blocking refresh", e);
        sqlx::query("REFRESH MATERIALIZED VIEW price_changes").execute(pool).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> MoversParams {
        let mut p = MoversParams::default();
        for (k, v) in pairs {
            let v = Some(v.to_string());
            match *k {
                "window" => p.window = v,
                "price" => p.price = v,
                "sort" => p.sort = v,
                "scope" => p.scope = v,
                "min" => p.min = v,
                "format" => p.format = v,
                "set" => p.set = v,
                _ => unreachable!(),
            }
        }
        p
    }

    #[test]
    fn defaults_follow_collection_currency() {
        let q = MoversQuery::from_params(&MoversParams::default(), Currency::Eur);
        assert_eq!((q.window, q.price, q.sort, q.scope), (Window::Previous, PriceKind::Eur, Sort::Absolute, Scope::All));
        assert_eq!((q.min_price, q.format, q.set.as_deref()), (Decimal::ZERO, None, None));
    }

    #[test]
    fn parses_and_sanitizes_params() {
        let q = MoversQuery::from_params(
            &params(&[("window", "30"), ("price", "usd_foil"), ("sort", "pct"), ("scope", "collection"), ("min", "$2.5"), ("format", "modern"), ("set", " MH2 ")]),
            Currency::Eur,
        );
        assert_eq!((q.window, q.price, q.sort, q.scope), (Window::Days30, PriceKind::UsdFoil, Sort::Percent, Scope::Collection));
        assert_eq!((q.min_price, q.format, q.set.as_deref()), (Decimal::new(25, 1), Some("modern"), Some("mh2")));

        // Invalid values fall back to defaults; injection attempts are dropped.
        let q = MoversQuery::from_params(
            &params(&[("window", "365"), ("price", "usd; DROP TABLE cards"), ("format", "x' OR 1=1"), ("set", "a'b"), ("min", "abc")]),
            Currency::Usd,
        );
        assert_eq!((q.window, q.price, q.format, q.set.as_deref(), q.min_price), (Window::Previous, PriceKind::Usd, None, None, Decimal::ZERO));
    }

    #[test]
    fn percent_sort_defaults_to_a_minimum_price() {
        let q = MoversQuery::from_params(&params(&[("sort", "pct")]), Currency::Usd);
        assert_eq!(q.min_price, DEFAULT_PCT_MIN);
        // An explicitly emptied field means "no minimum".
        let q = MoversQuery::from_params(&params(&[("sort", "pct"), ("min", "")]), Currency::Usd);
        assert_eq!(q.min_price, Decimal::ZERO);
    }

    #[test]
    fn sql_uses_whitelisted_columns() {
        let mut q = MoversQuery::from_params(&params(&[("window", "7"), ("price", "eur_foil"), ("sort", "pct"), ("scope", "watchlist")]), Currency::Usd);
        let sql = build_sql(&q, false);
        assert!(sql.contains("pc.eur_foil_now - pc.eur_foil_7"));
        assert!(sql.contains("pc.eur_foil_now < pc.eur_foil_7"));
        assert!(sql.contains("ORDER BY pct_change ASC"));
        assert!(sql.contains("FROM watchlist"));
        assert!(sql.contains("LEAST(pc.eur_foil_now, pc.eur_foil_7) >= $1"));
        q.scope = Scope::All;
        assert!(!build_sql(&q, true).contains("watchlist"));
        assert!(build_sql(&q, true).contains("ORDER BY pct_change DESC"));
    }
}
