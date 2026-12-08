use actix_web::{web, HttpResponse, Result as ActixResult};
use askama::Template;
use sqlx::PgPool;
use uuid::Uuid;

use crate::models::{Card, CardSearchResult, PriceMover, PricePoint};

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
}

#[derive(Template)]
#[template(path = "card_detail.html")]
struct CardDetailTemplate {
    card: Card,
    prices: Vec<PricePoint>,
    prices_reversed: Vec<PricePoint>,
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

    let results = if q.is_empty() {
        vec![]
    } else {
        let pattern = format!("%{}%", q.to_lowercase());
        sqlx::query_as::<_, CardSearchResult>(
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
        .unwrap_or_default()
    };

    let tmpl = SearchTemplate { query: q, results };

    Ok(HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(tmpl.render().unwrap_or_default()))
}

pub async fn card_detail(
    pool: web::Data<PgPool>,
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

    let tmpl = CardDetailTemplate {
        card,
        prices,
        prices_reversed,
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
