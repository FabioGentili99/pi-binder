use actix_web::{web, HttpResponse, Result as ActixResult};
use askama::Template;
use sqlx::PgPool;
use uuid::Uuid;

use crate::models::{Card, CardSearchResult, PriceMover, PricePoint};

pub mod collection;
pub mod form;
pub mod watchlist;

use crate::currency::Currency;
use crate::services::collection::{fetch_lots, LotView, CONDITIONS};

// ── Template structs ──────────────────────────────────────────────

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate {
    total_cards: i64,
    total_prices: i64,
    days_tracked: i64,
    top_gainers: Vec<PriceMover>,
    top_losers: Vec<PriceMover>,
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
    prices: Vec<PricePoint>,
    prices_reversed: Vec<PricePoint>,
    watching: bool,
    owned: Vec<LotView>,
    currency_code: &'static str,
    conditions: &'static [&'static str],
    today: String,
}

#[derive(Template)]
#[template(path = "movers.html")]
struct MoversTemplate {
    gainers: Vec<PriceMover>,
    losers: Vec<PriceMover>,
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

pub async fn index(pool: web::Data<PgPool>) -> ActixResult<HttpResponse> {
    let total_cards: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM cards")
        .fetch_one(pool.get_ref())
        .await
        .unwrap_or((0,));

    let total_prices: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM price_history")
        .fetch_one(pool.get_ref())
        .await
        .unwrap_or((0,));

    let days_tracked: (i64,) = sqlx::query_as(
        "SELECT COUNT(DISTINCT recorded_at) FROM price_history",
    )
    .fetch_one(pool.get_ref())
    .await
    .unwrap_or((0,));

    let top_gainers: Vec<PriceMover> = sqlx::query_as(
        "SELECT * FROM daily_price_movers WHERE abs_change > 0 ORDER BY abs_change DESC LIMIT 6",
    )
    .fetch_all(pool.get_ref())
    .await
    .unwrap_or_default();

    let top_losers: Vec<PriceMover> = sqlx::query_as(
        "SELECT * FROM daily_price_movers WHERE abs_change < 0 ORDER BY abs_change ASC LIMIT 6",
    )
    .fetch_all(pool.get_ref())
    .await
    .unwrap_or_default();

    let tmpl = IndexTemplate {
        total_cards: total_cards.0,
        total_prices: total_prices.0,
        days_tracked: days_tracked.0,
        top_gainers,
        top_losers,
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

    let prices: Vec<PricePoint> = sqlx::query_as(
        r#"
        SELECT recorded_at, price_usd, price_usd_foil, price_eur, price_eur_foil, price_tix
        FROM price_history
        WHERE card_id = $1
        ORDER BY recorded_at DESC
        LIMIT 365
        "#,
    )
    .bind(card_id)
    .fetch_all(pool.get_ref())
    .await
    .unwrap_or_default();

    let mut prices_reversed = prices.clone();
    prices_reversed.reverse();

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
        prices_reversed,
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

pub async fn movers(pool: web::Data<PgPool>) -> ActixResult<HttpResponse> {
    let gainers: Vec<PriceMover> = sqlx::query_as(
        "SELECT * FROM daily_price_movers WHERE abs_change > 0 ORDER BY abs_change DESC LIMIT 50",
    )
    .fetch_all(pool.get_ref())
    .await
    .unwrap_or_default();

    let losers: Vec<PriceMover> = sqlx::query_as(
        "SELECT * FROM daily_price_movers WHERE abs_change < 0 ORDER BY abs_change ASC LIMIT 50",
    )
    .fetch_all(pool.get_ref())
    .await
    .unwrap_or_default();

    let tmpl = MoversTemplate { gainers, losers };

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
