use actix_web::{http::header, web, HttpResponse, Result as ActixResult};
use askama::Template;
use rust_decimal::Decimal;
use sqlx::PgPool;
use std::str::FromStr;
use uuid::Uuid;

use crate::models::{PriceAlert, WatchlistEntry};
use crate::services::alerts::ALERT_SELECT;

#[derive(Template)]
#[template(path = "watchlist.html")]
struct WatchlistTemplate {
    entries: Vec<WatchlistEntry>,
    alerts: Vec<PriceAlert>,
    notifications_enabled: bool,
}

#[derive(serde::Deserialize)]
pub struct AlertForm {
    above: Option<String>,
    below: Option<String>,
    pct: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct RedirectForm {
    redirect: Option<String>,
}

fn see_other(location: &str) -> HttpResponse {
    HttpResponse::SeeOther()
        .insert_header((header::LOCATION, location.to_string()))
        .finish()
}

/// Only allow same-site relative redirects ("/card/..."), never "//host".
fn safe_redirect(target: Option<&str>, fallback: &str) -> String {
    match target {
        Some(t) if t.starts_with('/') && !t.starts_with("//") && !t.contains('\\') => t.to_string(),
        _ => fallback.to_string(),
    }
}

/// Parse an optional form number: empty -> None, otherwise a non-negative
/// decimal (a leading "$" or trailing "%" is tolerated).
fn parse_optional_amount(field: &str, value: &Option<String>) -> Result<Option<Decimal>, String> {
    let raw = value.as_deref().unwrap_or("").trim().trim_start_matches('$').trim_end_matches('%').trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let parsed = Decimal::from_str(&raw.replace(',', "."))
        .map_err(|_| format!("{}: \"{}\" is not a number", field, raw))?;
    if parsed.is_sign_negative() {
        return Err(format!("{}: must not be negative", field));
    }
    Ok(Some(parsed.round_dp(2)))
}

fn bad_request(msg: &str) -> HttpResponse {
    HttpResponse::BadRequest()
        .content_type("text/plain; charset=utf-8")
        .body(msg.to_string())
}

pub async fn index(pool: web::Data<PgPool>) -> ActixResult<HttpResponse> {
    let entries: Vec<WatchlistEntry> = sqlx::query_as(
        r#"
        SELECT w.card_id, c.name, c.set_code, c.image_uri, w.added_at, w.added_price_usd,
               w.alert_above_usd, w.alert_below_usd, w.alert_pct_change,
               cur.price_usd AS current_price, cur.recorded_at AS price_date,
               prev.price_usd AS previous_price
        FROM watchlist w
        JOIN cards c ON c.id = w.card_id
        LEFT JOIN LATERAL (
            SELECT price_usd, recorded_at FROM price_history
            WHERE card_id = w.card_id AND price_usd IS NOT NULL
            ORDER BY recorded_at DESC LIMIT 1
        ) cur ON true
        LEFT JOIN LATERAL (
            SELECT price_usd FROM price_history
            WHERE card_id = w.card_id AND price_usd IS NOT NULL AND recorded_at < cur.recorded_at
            ORDER BY recorded_at DESC LIMIT 1
        ) prev ON true
        ORDER BY c.name, c.set_code
        "#,
    )
    .fetch_all(pool.get_ref())
    .await
    .map_err(actix_web::error::ErrorInternalServerError)?;

    let alerts: Vec<PriceAlert> = sqlx::query_as(&format!(
        "{ALERT_SELECT} WHERE a.created_at > NOW() - INTERVAL '30 days'
         ORDER BY a.triggered_on DESC, a.id DESC LIMIT 100"
    ))
    .fetch_all(pool.get_ref())
    .await
    .map_err(actix_web::error::ErrorInternalServerError)?;

    let tmpl = WatchlistTemplate {
        entries,
        alerts,
        notifications_enabled: std::env::var("NTFY_URL").is_ok_and(|v| !v.trim().is_empty()),
    };
    Ok(HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(tmpl.render().map_err(actix_web::error::ErrorInternalServerError)?))
}

pub async fn add(pool: web::Data<PgPool>, path: web::Path<Uuid>) -> ActixResult<HttpResponse> {
    let card_id = path.into_inner();
    let result = sqlx::query(
        r#"
        INSERT INTO watchlist (card_id, added_price_usd)
        SELECT c.id, (SELECT price_usd FROM price_history
                       WHERE card_id = c.id AND price_usd IS NOT NULL
                       ORDER BY recorded_at DESC LIMIT 1)
        FROM cards c WHERE c.id = $1
        ON CONFLICT (card_id) DO NOTHING
        "#,
    )
    .bind(card_id)
    .execute(pool.get_ref())
    .await
    .map_err(actix_web::error::ErrorInternalServerError)?;

    if result.rows_affected() == 0 {
        // Either already watched (fine) or the card doesn't exist.
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM cards WHERE id = $1)")
            .bind(card_id)
            .fetch_one(pool.get_ref())
            .await
            .map_err(actix_web::error::ErrorInternalServerError)?;
        if !exists {
            return Ok(HttpResponse::NotFound().body("Card not found"));
        }
    }
    Ok(see_other(&format!("/card/{}", card_id)))
}

pub async fn remove(
    pool: web::Data<PgPool>,
    path: web::Path<Uuid>,
    form: web::Form<RedirectForm>,
) -> ActixResult<HttpResponse> {
    sqlx::query("DELETE FROM watchlist WHERE card_id = $1")
        .bind(path.into_inner())
        .execute(pool.get_ref())
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    Ok(see_other(&safe_redirect(form.redirect.as_deref(), "/watchlist")))
}

pub async fn update_alerts(
    pool: web::Data<PgPool>,
    path: web::Path<Uuid>,
    form: web::Form<AlertForm>,
) -> ActixResult<HttpResponse> {
    let card_id = path.into_inner();
    let parsed = (|| {
        let above = parse_optional_amount("Price above", &form.above)?;
        let below = parse_optional_amount("Price below", &form.below)?;
        let pct = parse_optional_amount("Daily change %", &form.pct)?;
        if pct.is_some_and(|p| p.is_zero()) {
            return Err("Daily change %: must be greater than 0".to_string());
        }
        Ok::<_, String>((above, below, pct))
    })();
    let (above, below, pct) = match parsed {
        Ok(v) => v,
        Err(msg) => return Ok(bad_request(&msg)),
    };

    let result = sqlx::query(
        "UPDATE watchlist SET alert_above_usd = $2, alert_below_usd = $3, alert_pct_change = $4
         WHERE card_id = $1",
    )
    .bind(card_id)
    .bind(above)
    .bind(below)
    .bind(pct)
    .execute(pool.get_ref())
    .await
    .map_err(actix_web::error::ErrorInternalServerError)?;

    if result.rows_affected() == 0 {
        return Ok(HttpResponse::NotFound().body("Card is not on the watchlist"));
    }
    Ok(see_other(&format!("/watchlist#card-{}", card_id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    #[test]
    fn parses_amounts() {
        assert_eq!(parse_optional_amount("x", &None), Ok(None));
        assert_eq!(parse_optional_amount("x", &s("  ")), Ok(None));
        assert_eq!(parse_optional_amount("x", &s("$12.5")), Ok(Some(Decimal::new(1250, 2))));
        assert_eq!(parse_optional_amount("x", &s("15%")), Ok(Some(Decimal::from(15))));
        assert_eq!(parse_optional_amount("x", &s("3,99")), Ok(Some(Decimal::new(399, 2))));
        assert_eq!(parse_optional_amount("x", &s("1.005")), Ok(Some(Decimal::new(100, 2))));
        assert!(parse_optional_amount("x", &s("abc")).is_err());
        assert!(parse_optional_amount("x", &s("-1")).is_err());
    }

    #[test]
    fn redirects_only_to_local_paths() {
        assert_eq!(safe_redirect(Some("/card/abc"), "/watchlist"), "/card/abc");
        assert_eq!(safe_redirect(Some("//evil.example"), "/watchlist"), "/watchlist");
        assert_eq!(safe_redirect(Some("https://evil.example"), "/watchlist"), "/watchlist");
        assert_eq!(safe_redirect(Some("/\\evil.example"), "/watchlist"), "/watchlist");
        assert_eq!(safe_redirect(None, "/watchlist"), "/watchlist");
    }
}
