use actix_web::{web, HttpResponse, Result as ActixResult};
use askama::Template;
use sqlx::PgPool;
use uuid::Uuid;

use crate::models::{Card, CardSearchResult, PricePoint};
use crate::services::movers::{self, MoverView, MoversParams, MoversQuery, PriceKind, SnapshotDates, Window};

pub mod collection;
pub mod collection_import;
pub mod form;
pub mod watchlist;

use crate::currency::Currency;
use crate::services::card_page;
use crate::services::stats;
use crate::services::collection::{fetch_lots, LotView, CONDITIONS};

// ── Template structs ──────────────────────────────────────────────

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate {
    total_cards: String,
    /// Approximate (planner estimate), e.g. "469k"
    total_prices: String,
    total_prices_exact: String,
    total_prices_is_exact: bool,
    days_tracked: i64,
    top_gainers: Vec<MoverView>,
    top_losers: Vec<MoverView>,
    /// e.g. "EUR, 2026-03-07 → 2026-12-08"
    movers_caption: String,
}

#[derive(Template)]
#[template(path = "search.html")]
struct SearchTemplate {
    query: String,
    results: Vec<CardSearchResult>,
    /// True when no substring match was found and `results` are
    /// typo-tolerant near matches instead.
    fuzzy: bool,
}

#[derive(Template)]
#[template(path = "card_detail.html")]
struct CardDetailTemplate {
    card: Card,
    /// Newest first, for the table.
    prices: Vec<PricePoint>,
    /// (date, price, 7-day moving average), oldest first.
    chart: Vec<(String, String, String)>,
    currency_symbol: &'static str,
    stats: Vec<card_page::StatRow>,
    printings: Vec<card_page::Printing>,
    printings_total: i64,
    legalities: Vec<card_page::Legality>,
    buy_links: Vec<card_page::BuyLink>,
    watching: bool,
    owned: Vec<LotView>,
    currency_code: &'static str,
    conditions: &'static [&'static str],
    today: String,
}

#[derive(Template)]
#[template(path = "movers.html")]
struct MoversTemplate {
    gainers: Vec<MoverView>,
    losers: Vec<MoverView>,
    query: MoversQuery,
    dates: Option<SnapshotDates>,
    windows: &'static [Window],
    prices: &'static [PriceKind],
    formats: &'static [(&'static str, &'static str)],
}

// ── Query parameter structs ───────────────────────────────────────

#[derive(serde::Deserialize)]
pub struct SearchQuery {
    q: Option<String>,
}

/// Escape LIKE wildcards so user input matches literally ("_" or "%" in a
/// query would otherwise match any character / any string).
fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

// ── Handlers ──────────────────────────────────────────────────────

pub async fn index(pool: web::Data<PgPool>, currency: web::Data<Currency>) -> ActixResult<HttpResponse> {
    let total_cards: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM cards")
        .fetch_one(pool.get_ref())
        .await
        .unwrap_or((0,));

    // Both stay cheap as price_history grows; see services::stats.
    let (total_prices, total_prices_is_exact) = stats::price_points(pool.get_ref()).await.unwrap_or((0, true));
    let days_tracked = stats::days_tracked(pool.get_ref()).await.unwrap_or(0);

    // Since the previous snapshot, in the collection currency.
    let mut query = MoversQuery::from_params(&MoversParams::default(), **currency);
    query.limit = 6;
    let top_gainers = movers::fetch(pool.get_ref(), &query, true).await.unwrap_or_default();
    let top_losers = movers::fetch(pool.get_ref(), &query, false).await.unwrap_or_default();
    let movers_caption = match movers::snapshot_dates(pool.get_ref()).await.ok().flatten() {
        Some(SnapshotDates { latest, d1: Some(prev), .. }) => format!("{}, {} → {}", query.price.label(), prev, latest),
        _ => String::new(),
    };

    let tmpl = IndexTemplate {
        total_cards: stats::thousands(total_cards.0),
        total_prices: if total_prices_is_exact { stats::thousands(total_prices) } else { stats::approx(total_prices) },
        total_prices_exact: stats::thousands(total_prices),
        total_prices_is_exact,
        days_tracked,
        top_gainers,
        top_losers,
        movers_caption,
    };

    Ok(HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(tmpl.render().unwrap_or_default()))
}

pub async fn search(
    pool: web::Data<PgPool>,
    query: web::Query<SearchQuery>,
) -> ActixResult<HttpResponse> {
    let q = query.q.clone().unwrap_or_default().trim().to_string();
    let q_lower = q.to_lowercase();

    let mut fuzzy = false;
    let mut results = vec![];

    if !q.is_empty() {
        // Substring match, served by the idx_cards_name_trgm trigram index.
        let pattern = format!("%{}%", escape_like(&q_lower));
        results = sqlx::query_as::<_, CardSearchResult>(
            r#"
            SELECT DISTINCT ON (c.name, c.set_code)
                c.id, c.name, c.set_code, c.set_name, c.rarity,
                c.mana_cost, c.type_line, c.image_uri,
                ph.price_usd AS latest_price_usd
            FROM cards c
            LEFT JOIN LATERAL (
                SELECT price_usd FROM price_history
                WHERE card_id = c.id AND price_usd IS NOT NULL
                ORDER BY recorded_at DESC LIMIT 1
            ) ph ON true
            WHERE LOWER(c.name) LIKE $1
            ORDER BY c.name, c.set_code, ph.price_usd DESC NULLS LAST
            LIMIT 60
            "#,
        )
        .bind(&pattern)
        .fetch_all(pool.get_ref())
        .await
        .unwrap_or_default();

        // No substring hit: fall back to typo-tolerant matching.
        // `$1 <% name` (word_similarity >= 0.6, pg_trgm default) selects
        // candidates via the index; whole-name similarity ranks them so
        // "ragavan" prefers "Ragavan" over "Rashmi and Ragavan", and ties
        // go to the shorter name (e.g. over "X // X" art-series printings).
        if results.is_empty() && q_lower.chars().count() >= 3 {
            results = sqlx::query_as::<_, CardSearchResult>(
                r#"
                SELECT * FROM (
                    SELECT DISTINCT ON (c.name, c.set_code)
                        c.id, c.name, c.set_code, c.set_name, c.rarity,
                        c.mana_cost, c.type_line, c.image_uri,
                        ph.price_usd AS latest_price_usd,
                        similarity($1, LOWER(c.name)) AS score
                    FROM cards c
                    LEFT JOIN LATERAL (
                        SELECT price_usd FROM price_history
                        WHERE card_id = c.id AND price_usd IS NOT NULL
                        ORDER BY recorded_at DESC LIMIT 1
                    ) ph ON true
                    WHERE $1 <% LOWER(c.name)
                    ORDER BY c.name, c.set_code, ph.price_usd DESC NULLS LAST
                ) matches
                ORDER BY score DESC, LENGTH(name), name, set_code
                LIMIT 60
                "#,
            )
            .bind(&q_lower)
            .fetch_all(pool.get_ref())
            .await
            .unwrap_or_default();
            fuzzy = !results.is_empty();
        }
    }

    let tmpl = SearchTemplate { query: q, results, fuzzy };

    Ok(HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(tmpl.render().unwrap_or_default()))
}

pub async fn card_detail(
    pool: web::Data<PgPool>,
    currency: web::Data<Currency>,
    path: web::Path<Uuid>,
) -> ActixResult<HttpResponse> {
    let card_id = path.into_inner();

    let card = sqlx::query_as::<_, Card>("SELECT * FROM cards WHERE id = $1")
        .bind(card_id)
        .fetch_optional(pool.get_ref())
        .await
        .unwrap_or(None);

    let Some(card) = card else {
        return Ok(HttpResponse::NotFound().body("Card not found"));
    };

    // Full history, oldest first: at most one row per day.
    let history: Vec<PricePoint> = sqlx::query_as(
        r#"
        SELECT recorded_at, price_usd, price_usd_foil, price_eur, price_eur_foil, price_tix
        FROM price_history
        WHERE card_id = $1
        ORDER BY recorded_at
        "#,
    )
    .bind(card_id)
    .fetch_all(pool.get_ref())
    .await
    .unwrap_or_default();

    let series = |pick: fn(&PricePoint) -> Option<rust_decimal::Decimal>| -> Vec<_> {
        history.iter().filter_map(|p| pick(p).map(|v| (p.recorded_at, v))).collect()
    };
    let usd_series = series(|p| p.price_usd);
    let eur_series = series(|p| p.price_eur);
    let stats = card_page::stat_rows(&card_page::price_stats(&usd_series), &card_page::price_stats(&eur_series));

    // Chart (last 365 points) in the configured currency, with a 7-day moving average.
    let chart_series = match **currency {
        Currency::Usd => &usd_series,
        Currency::Eur => &eur_series,
    };
    let chart_series = &chart_series[chart_series.len().saturating_sub(365)..];
    let chart: Vec<(String, String, String)> = chart_series
        .iter()
        .zip(card_page::moving_average(chart_series, 7))
        .map(|((d, v), ma)| (d.to_string(), format!("{:.2}", v), format!("{:.2}", ma)))
        .collect();

    // Table: newest first, last 365 days of snapshots.
    let prices: Vec<PricePoint> = history.iter().rev().take(365).cloned().collect();

    let (printings, printings_total) = match card.oracle_id {
        Some(oracle_id) => card_page::fetch_printings(pool.get_ref(), oracle_id).await.unwrap_or_default(),
        None => (vec![], 0),
    };
    let legalities = card_page::legalities(&card.legalities);
    let buy_links = card_page::buy_links(&card.name, &card.purchase_uris);

    let watching: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM watchlist WHERE card_id = $1)")
        .bind(card_id)
        .fetch_one(pool.get_ref())
        .await
        .unwrap_or(false);

    let currency = **currency;
    let owned = fetch_lots(pool.get_ref(), currency, Some(card_id))
        .await
        .unwrap_or_default()
        .iter()
        .map(|l| LotView::new(l, currency))
        .collect();

    let tmpl = CardDetailTemplate {
        card,
        prices,
        chart,
        currency_symbol: currency.symbol(),
        stats,
        printings,
        printings_total,
        legalities,
        buy_links,
        watching,
        owned,
        currency_code: currency.code(),
        conditions: &CONDITIONS,
        today: chrono::Local::now().format("%Y-%m-%d").to_string(),
    };

    Ok(HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(tmpl.render().unwrap_or_default()))
}

pub async fn movers(
    pool: web::Data<PgPool>,
    currency: web::Data<Currency>,
    params: web::Query<MoversParams>,
) -> ActixResult<HttpResponse> {
    let query = MoversQuery::from_params(&params, **currency);
    let gainers = movers::fetch(pool.get_ref(), &query, true)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    let losers = movers::fetch(pool.get_ref(), &query, false)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    let dates = movers::snapshot_dates(pool.get_ref())
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;

    let tmpl = MoversTemplate {
        gainers,
        losers,
        query,
        dates,
        windows: &Window::ALL,
        prices: &PriceKind::ALL,
        formats: &card_page::FORMATS,
    };

    Ok(HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(tmpl.render().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::escape_like;

    #[test]
    fn escape_like_escapes_wildcards() {
        assert_eq!(escape_like("lightning bolt"), "lightning bolt");
        assert_eq!(escape_like(r"100%_off\"), r"100\%\_off\\");
    }
}
