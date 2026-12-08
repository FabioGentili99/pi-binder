//! Collection tracking: owned lots, current valuation, profit/loss, and the
//! collection's value over time.

use crate::currency::Currency;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::{FromRow, PgPool};
use std::collections::HashMap;
use uuid::Uuid;

pub const CONDITIONS: [&str; 5] = ["NM", "LP", "MP", "HP", "DMG"];

/// How many days of history the value chart covers.
const HISTORY_DAYS: i32 = 365;

/// One owned lot joined with its card and latest price in the collection
/// currency (foil or non-foil price depending on the lot).
#[derive(Debug, Clone, FromRow)]
pub struct CollectionLot {
    pub id: i64,
    pub card_id: Uuid,
    pub name: String,
    pub set_code: String,
    pub collector_number: String,
    pub image_uri: Option<String>,
    pub quantity: i32,
    pub foil: bool,
    pub condition: String,
    pub purchase_price: Option<Decimal>,
    pub purchase_currency: String,
    pub acquired_on: Option<NaiveDate>,
    pub notes: Option<String>,
    pub unit_price: Option<Decimal>,
    pub price_date: Option<NaiveDate>,
}

impl CollectionLot {
    pub fn value(&self) -> Option<Decimal> {
        self.unit_price.map(|p| p * Decimal::from(self.quantity))
    }

    /// Whether the purchase price can be compared with current prices.
    pub fn same_currency(&self, currency: Currency) -> bool {
        self.purchase_currency == currency.code()
    }

    /// Total cost, only when paid in the collection currency.
    pub fn cost(&self, currency: Currency) -> Option<Decimal> {
        if !self.same_currency(currency) {
            return None;
        }
        self.purchase_price.map(|p| p * Decimal::from(self.quantity))
    }

    pub fn profit(&self, currency: Currency) -> Option<Decimal> {
        Some(self.value()? - self.cost(currency)?)
    }
}

fn pct(part: Decimal, base: Decimal) -> Option<Decimal> {
    (!base.is_zero()).then(|| (part / base * Decimal::from(100)).round_dp(1))
}

fn class_for(v: Option<Decimal>) -> &'static str {
    match v {
        Some(v) if v.is_sign_positive() && !v.is_zero() => "gain",
        Some(v) if v.is_sign_negative() && !v.is_zero() => "loss",
        _ => "",
    }
}

fn signed(currency: Currency, v: Option<Decimal>) -> String {
    match v {
        Some(v) if v.is_sign_positive() && !v.is_zero() => format!("+{}", currency.format(v)),
        _ => currency.format_opt(v),
    }
}

fn signed_pct(v: Option<Decimal>) -> String {
    match v {
        Some(v) if v.is_sign_positive() && !v.is_zero() => format!("+{}%", v),
        Some(v) => format!("{}%", v),
        None => String::new(),
    }
}

/// Display-ready lot for templates.
pub struct LotView {
    pub id: i64,
    pub card_id: Uuid,
    pub name: String,
    pub set_code: String,
    pub collector_number: String,
    pub image_uri: Option<String>,
    pub quantity: i32,
    pub foil: bool,
    pub condition: String,
    pub acquired_on: String,
    pub notes: String,
    pub paid: String,
    pub unit_price: String,
    pub price_date: String,
    pub value: String,
    pub profit: String,
    pub profit_pct: String,
    pub profit_class: &'static str,
    /// Set when the lot was bought in another currency than the current one.
    pub other_currency: Option<String>,
}

impl LotView {
    pub fn new(lot: &CollectionLot, currency: Currency) -> Self {
        let profit = lot.profit(currency);
        let profit_pct = profit.zip(lot.cost(currency)).and_then(|(p, c)| pct(p, c));
        let paid = match (lot.purchase_price, lot.same_currency(currency)) {
            (Some(p), true) => currency.format(p),
            (Some(p), false) => format!("{:.2} {}", p, lot.purchase_currency),
            (None, _) => "\u{2014}".to_string(),
        };
        Self {
            id: lot.id,
            card_id: lot.card_id,
            name: lot.name.clone(),
            set_code: lot.set_code.to_uppercase(),
            collector_number: lot.collector_number.clone(),
            image_uri: lot.image_uri.clone(),
            quantity: lot.quantity,
            foil: lot.foil,
            condition: lot.condition.clone(),
            acquired_on: lot.acquired_on.map(|d| d.to_string()).unwrap_or_default(),
            notes: lot.notes.clone().unwrap_or_default(),
            paid,
            unit_price: currency.format_opt(lot.unit_price),
            price_date: lot.price_date.map(|d| d.to_string()).unwrap_or_default(),
            value: currency.format_opt(lot.value()),
            profit: if profit.is_some() { signed(currency, profit) } else { String::new() },
            profit_pct: signed_pct(profit_pct),
            profit_class: class_for(profit),
            other_currency: (!lot.same_currency(currency)).then(|| lot.purchase_currency.clone()),
        }
    }
}

/// Collection totals.
pub struct Summary {
    pub cards: i64,
    pub printings: usize,
    pub value: String,
    pub cost: String,
    pub profit: String,
    pub profit_pct: String,
    pub profit_class: &'static str,
    /// Lots with no current price in the collection currency.
    pub unpriced_lots: usize,
    /// Lots excluded from profit/loss (no purchase price or other currency).
    pub lots_without_cost: usize,
}

impl Summary {
    pub fn new(lots: &[CollectionLot], currency: Currency) -> Self {
        let mut value = Decimal::ZERO;
        let mut cost = Decimal::ZERO;
        let mut value_with_cost = Decimal::ZERO;
        let mut unpriced = 0;
        let mut without_cost = 0;
        for lot in lots {
            match lot.value() {
                Some(v) => value += v,
                None => unpriced += 1,
            }
            match (lot.cost(currency), lot.value()) {
                (Some(c), Some(v)) => {
                    cost += c;
                    value_with_cost += v;
                }
                (None, _) => without_cost += 1,
                (Some(_), None) => {} // counted as unpriced
            }
        }
        // Profit only over lots where both cost and current value are known.
        let has_profit = lots.iter().any(|l| l.profit(currency).is_some());
        let profit = has_profit.then(|| value_with_cost - cost);
        let mut printings: Vec<Uuid> = lots.iter().map(|l| l.card_id).collect();
        printings.sort();
        printings.dedup();

        Self {
            cards: lots.iter().map(|l| l.quantity as i64).sum(),
            printings: printings.len(),
            value: currency.format(value),
            cost: if has_profit { currency.format(cost) } else { "\u{2014}".to_string() },
            profit: if has_profit { signed(currency, profit) } else { "\u{2014}".to_string() },
            profit_pct: profit.and_then(|p| pct(p, cost)).map(|p| signed_pct(Some(p))).unwrap_or_default(),
            profit_class: class_for(profit),
            unpriced_lots: unpriced,
            lots_without_cost: without_cost,
        }
    }
}

/// Fetch lots (optionally for one card), most valuable first.
pub async fn fetch_lots(pool: &PgPool, currency: Currency, card_id: Option<Uuid>) -> Result<Vec<CollectionLot>, sqlx::Error> {
    let (n, f) = currency.price_columns();
    let sql = format!(
        r#"
        SELECT l.id, l.card_id, c.name, c.set_code, c.collector_number, c.image_uri,
               l.quantity, l.foil, l.condition, l.purchase_price, l.purchase_currency,
               l.acquired_on, l.notes,
               p.price AS unit_price, p.recorded_at AS price_date
        FROM collection l
        JOIN cards c ON c.id = l.card_id
        LEFT JOIN LATERAL (
            SELECT CASE WHEN l.foil THEN ph.{f} ELSE ph.{n} END AS price, ph.recorded_at
            FROM price_history ph
            WHERE ph.card_id = l.card_id
              AND (CASE WHEN l.foil THEN ph.{f} ELSE ph.{n} END) IS NOT NULL
            ORDER BY ph.recorded_at DESC
            LIMIT 1
        ) p ON true
        WHERE ($1::uuid IS NULL OR l.card_id = $1)
        ORDER BY (p.price * l.quantity) DESC NULLS LAST, c.name, l.id
        "#
    );
    sqlx::query_as::<_, CollectionLot>(&sql)
        .bind(card_id)
        .fetch_all(pool)
        .await
}

#[derive(Debug, FromRow)]
pub struct PriceRow {
    pub card_id: Uuid,
    pub recorded_at: NaiveDate,
    pub price: Option<Decimal>,
    pub price_foil: Option<Decimal>,
}

/// Total collection value per snapshot date. For each date, every lot that
/// was already acquired is valued at its latest known price up to that date
/// (prices are carried forward over gaps). `rows` must be sorted by date.
pub fn value_history(lots: &[CollectionLot], rows: &[PriceRow]) -> Vec<(NaiveDate, Decimal)> {
    let mut last: HashMap<(Uuid, bool), Decimal> = HashMap::new();
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let date = rows[i].recorded_at;
        while i < rows.len() && rows[i].recorded_at == date {
            let r = &rows[i];
            if let Some(p) = r.price {
                last.insert((r.card_id, false), p);
            }
            if let Some(p) = r.price_foil {
                last.insert((r.card_id, true), p);
            }
            i += 1;
        }
        let active: Vec<_> = lots.iter().filter(|l| l.acquired_on.is_none_or(|a| a <= date)).collect();
        if active.is_empty() {
            continue;
        }
        let total = active
            .iter()
            .filter_map(|l| last.get(&(l.card_id, l.foil)).map(|p| *p * Decimal::from(l.quantity)))
            .sum();
        out.push((date, total));
    }
    out
}

/// Value history for the whole collection, last `HISTORY_DAYS` days.
pub async fn fetch_value_history(
    pool: &PgPool,
    currency: Currency,
    lots: &[CollectionLot],
) -> Result<Vec<(NaiveDate, Decimal)>, sqlx::Error> {
    if lots.is_empty() {
        return Ok(vec![]);
    }
    let mut ids: Vec<Uuid> = lots.iter().map(|l| l.card_id).collect();
    ids.sort();
    ids.dedup();
    let (n, f) = currency.price_columns();
    let rows: Vec<PriceRow> = sqlx::query_as(&format!(
        "SELECT card_id, recorded_at, {n} AS price, {f} AS price_foil
         FROM price_history
         WHERE card_id = ANY($1) AND recorded_at > CURRENT_DATE - $2::int
         ORDER BY recorded_at"
    ))
    .bind(&ids)
    .bind(HISTORY_DAYS)
    .fetch_all(pool)
    .await?;
    Ok(value_history(lots, &rows))
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV export of all lots with current valuation.
pub fn to_csv(lots: &[CollectionLot], currency: Currency) -> String {
    let mut out = String::from(
        "name,set,collector_number,quantity,foil,condition,purchase_price,purchase_currency,\
         acquired_on,current_unit_price,current_value,currency,price_date,scryfall_id,notes\n",
    );
    let opt = |v: Option<Decimal>| v.map(|d| format!("{:.2}", d)).unwrap_or_default();
    for l in lots {
        let fields = [
            csv_field(&l.name),
            l.set_code.to_uppercase(),
            csv_field(&l.collector_number),
            l.quantity.to_string(),
            l.foil.to_string(),
            l.condition.clone(),
            opt(l.purchase_price),
            l.purchase_currency.clone(),
            l.acquired_on.map(|d| d.to_string()).unwrap_or_default(),
            opt(l.unit_price),
            opt(l.value()),
            currency.code().to_string(),
            l.price_date.map(|d| d.to_string()).unwrap_or_default(),
            l.card_id.to_string(),
            csv_field(l.notes.as_deref().unwrap_or("")),
        ];
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }
    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }
    fn lot(card: u128, qty: i32, foil: bool, paid: Option<&str>, cur: &str, unit: Option<&str>, acquired: Option<&str>) -> CollectionLot {
        CollectionLot {
            id: 1,
            card_id: Uuid::from_u128(card),
            name: "Card, \"The\"".into(),
            set_code: "lea".into(),
            collector_number: "1".into(),
            image_uri: None,
            quantity: qty,
            foil,
            condition: "NM".into(),
            purchase_price: paid.map(d),
            purchase_currency: cur.into(),
            acquired_on: acquired.map(date),
            notes: None,
            unit_price: unit.map(d),
            price_date: None,
        }
    }
    fn row(card: u128, on: &str, p: Option<&str>, pf: Option<&str>) -> PriceRow {
        PriceRow { card_id: Uuid::from_u128(card), recorded_at: date(on), price: p.map(d), price_foil: pf.map(d) }
    }

    #[test]
    fn summary_profit_only_counts_comparable_lots() {
        let lots = vec![
            lot(1, 2, false, Some("10"), "EUR", Some("15"), None), // +10
            lot(2, 1, false, Some("5"), "EUR", Some("2"), None),   // -3
            lot(3, 1, false, None, "EUR", Some("100"), None),      // no cost
            lot(4, 1, false, Some("1"), "USD", Some("50"), None),  // other currency
            lot(5, 3, false, Some("1"), "EUR", None, None),        // unpriced
        ];
        let s = Summary::new(&lots, Currency::Eur);
        assert_eq!(s.cards, 8);
        assert_eq!(s.printings, 5);
        assert_eq!(s.value, "\u{20ac}182.00");
        assert_eq!(s.cost, "\u{20ac}25.00");
        assert_eq!(s.profit, "+\u{20ac}7.00");
        assert_eq!(s.profit_pct, "+28.0%");
        assert_eq!(s.unpriced_lots, 1);
        assert_eq!(s.lots_without_cost, 2);

        let v = LotView::new(&lots[3], Currency::Eur);
        assert_eq!(v.paid, "1.00 USD");
        assert_eq!(v.profit, "");
        assert_eq!(v.other_currency.as_deref(), Some("USD"));
        let v = LotView::new(&lots[1], Currency::Eur);
        assert_eq!((v.profit.as_str(), v.profit_pct.as_str(), v.profit_class), ("-\u{20ac}3.00", "-60.0%", "loss"));
    }

    #[test]
    fn value_history_carries_prices_forward_and_respects_acquired_on() {
        let lots = vec![
            lot(1, 2, false, None, "USD", None, None),
            lot(1, 1, true, None, "USD", None, Some("2026-01-02")),
            lot(2, 1, false, None, "USD", None, Some("2026-01-03")),
        ];
        let rows = vec![
            row(1, "2026-01-01", Some("1"), Some("10")),
            row(1, "2026-01-02", Some("2"), None), // foil price missing: carry 10 forward
            row(2, "2026-01-03", Some("5"), None),
        ];
        let h = value_history(&lots, &rows);
        assert_eq!(
            h,
            vec![
                (date("2026-01-01"), d("2")),       // 2 x 1
                (date("2026-01-02"), d("14")),      // 2 x 2 + foil 10
                (date("2026-01-03"), d("19")),      // + card 2 at 5
            ]
        );
    }

    #[test]
    fn value_history_skips_dates_before_first_acquisition() {
        let lots = vec![lot(1, 1, false, None, "USD", None, Some("2026-01-02"))];
        let rows = vec![row(1, "2026-01-01", Some("1"), None), row(1, "2026-01-02", Some("3"), None)];
        assert_eq!(value_history(&lots, &rows), vec![(date("2026-01-02"), d("3"))]);
    }

    #[test]
    fn csv_escapes_fields() {
        let mut l = lot(1, 2, true, Some("1.5"), "USD", Some("3"), Some("2026-01-01"));
        l.notes = Some("trade, from \"Bob\"\nline 2".into());
        let csv = to_csv(&[l], Currency::Usd);
        let line = csv.lines().nth(1).unwrap();
        assert!(line.starts_with("\"Card, \"\"The\"\"\",LEA,1,2,true,NM,1.50,USD,2026-01-01,3.00,6.00,USD,,"));
        assert!(csv.contains("\"trade, from \"\"Bob\"\"\nline 2\""));
    }
}
