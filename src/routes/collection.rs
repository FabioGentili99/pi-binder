use actix_web::{http::header, web, HttpResponse, Result as ActixResult};
use askama::Template;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::PgPool;

use super::form::{bad_request, parse_optional_amount, safe_redirect, see_other};
use crate::currency::Currency;
use crate::services::collection::{self, LotView, Summary, CONDITIONS};

const MAX_QUANTITY: i32 = 100_000;
const MAX_NOTES_CHARS: usize = 500;

#[derive(Template)]
#[template(path = "collection.html")]
struct CollectionTemplate {
    lots: Vec<LotView>,
    summary: Summary,
    currency_code: &'static str,
    currency_symbol: &'static str,
    /// (date, value) points for the chart, oldest first.
    history: Vec<(String, String)>,
    /// Banner after a CSV import.
    import_notice: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct IndexQuery {
    imported: Option<u64>,
    replaced: Option<u8>,
}

#[derive(Template)]
#[template(path = "collection_edit.html")]
struct EditTemplate {
    lot: LotView,
    paid_input: String,
    purchase_currency: String,
    conditions: &'static [&'static str],
}

#[derive(serde::Deserialize)]
pub struct LotForm {
    quantity: Option<String>,
    foil: Option<String>,
    condition: Option<String>,
    price: Option<String>,
    acquired_on: Option<String>,
    notes: Option<String>,
    redirect: Option<String>,
}

#[derive(Debug, PartialEq)]
struct LotInput {
    quantity: i32,
    foil: bool,
    condition: String,
    price: Option<Decimal>,
    acquired_on: Option<NaiveDate>,
    notes: Option<String>,
}

fn parse_lot_form(f: &LotForm) -> Result<LotInput, String> {
    let qty_raw = f.quantity.as_deref().unwrap_or("1").trim();
    let quantity: i32 = qty_raw
        .parse()
        .map_err(|_| format!("Quantity: \"{}\" is not a whole number", qty_raw))?;
    if !(1..=MAX_QUANTITY).contains(&quantity) {
        return Err(format!("Quantity: must be between 1 and {}", MAX_QUANTITY));
    }

    let condition = f.condition.as_deref().unwrap_or("NM").trim().to_ascii_uppercase();
    if !CONDITIONS.contains(&condition.as_str()) {
        return Err(format!("Condition: must be one of {}", CONDITIONS.join(", ")));
    }

    let acquired_on = match f.acquired_on.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(d) => Some(
            NaiveDate::parse_from_str(d, "%Y-%m-%d").map_err(|_| format!("Acquired on: \"{}\" is not a YYYY-MM-DD date", d))?,
        ),
    };

    let notes = f.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(String::from);
    if notes.as_ref().is_some_and(|n| n.chars().count() > MAX_NOTES_CHARS) {
        return Err(format!("Notes: at most {} characters", MAX_NOTES_CHARS));
    }

    Ok(LotInput {
        quantity,
        // HTML checkboxes are only submitted when checked.
        foil: f.foil.as_deref().is_some_and(|v| !v.is_empty()),
        condition,
        price: parse_optional_amount("Price paid", &f.price)?,
        acquired_on,
        notes,
    })
}

fn html(body: String) -> HttpResponse {
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(body)
}

pub async fn index(
    pool: web::Data<PgPool>,
    currency: web::Data<Currency>,
    query: web::Query<IndexQuery>,
) -> ActixResult<HttpResponse> {
    let currency = **currency;
    let lots = collection::fetch_lots(&pool, currency, None)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    let history = collection::fetch_value_history(&pool, currency, &lots)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;

    let tmpl = CollectionTemplate {
        summary: Summary::new(&lots, currency),
        lots: lots.iter().map(|l| LotView::new(l, currency)).collect(),
        currency_code: currency.code(),
        currency_symbol: currency.symbol(),
        history: history.into_iter().map(|(d, v)| (d.to_string(), format!("{:.2}", v))).collect(),
        import_notice: query.imported.map(|n| {
            if query.replaced == Some(1) {
                format!("Collection replaced with {} imported entries.", n)
            } else {
                format!("Imported {} entries.", n)
            }
        }),
    };
    Ok(html(tmpl.render().map_err(actix_web::error::ErrorInternalServerError)?))
}

pub async fn add(
    pool: web::Data<PgPool>,
    currency: web::Data<Currency>,
    path: web::Path<uuid::Uuid>,
    form: web::Form<LotForm>,
) -> ActixResult<HttpResponse> {
    let card_id = path.into_inner();
    let input = match parse_lot_form(&form) {
        Ok(v) => v,
        Err(msg) => return Ok(bad_request(&msg)),
    };

    let result = sqlx::query(
        r#"
        INSERT INTO collection (card_id, quantity, foil, condition, purchase_price,
                                purchase_currency, acquired_on, notes)
        SELECT c.id, $2, $3, $4, $5, $6, $7, $8 FROM cards c WHERE c.id = $1
        "#,
    )
    .bind(card_id)
    .bind(input.quantity)
    .bind(input.foil)
    .bind(&input.condition)
    .bind(input.price)
    .bind(currency.code())
    .bind(input.acquired_on)
    .bind(&input.notes)
    .execute(pool.get_ref())
    .await
    .map_err(actix_web::error::ErrorInternalServerError)?;

    if result.rows_affected() == 0 {
        return Ok(HttpResponse::NotFound().body("Card not found"));
    }
    let fallback = format!("/card/{}#collection", card_id);
    Ok(see_other(&safe_redirect(form.redirect.as_deref(), &fallback)))
}

pub async fn edit_page(
    pool: web::Data<PgPool>,
    currency: web::Data<Currency>,
    path: web::Path<i64>,
) -> ActixResult<HttpResponse> {
    let lot_id = path.into_inner();
    let lots = collection::fetch_lots(&pool, **currency, None)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    let Some(lot) = lots.into_iter().find(|l| l.id == lot_id) else {
        return Ok(HttpResponse::NotFound().body("Collection entry not found"));
    };

    let tmpl = EditTemplate {
        paid_input: lot.purchase_price.map(|p| format!("{:.2}", p)).unwrap_or_default(),
        purchase_currency: lot.purchase_currency.clone(),
        lot: LotView::new(&lot, **currency),
        conditions: &CONDITIONS,
    };
    Ok(html(tmpl.render().map_err(actix_web::error::ErrorInternalServerError)?))
}

pub async fn update(
    pool: web::Data<PgPool>,
    path: web::Path<i64>,
    form: web::Form<LotForm>,
) -> ActixResult<HttpResponse> {
    let input = match parse_lot_form(&form) {
        Ok(v) => v,
        Err(msg) => return Ok(bad_request(&msg)),
    };
    // purchase_currency is kept: the price is entered in the lot's own currency.
    let result = sqlx::query(
        "UPDATE collection SET quantity = $2, foil = $3, condition = $4, purchase_price = $5,
                acquired_on = $6, notes = $7
         WHERE id = $1",
    )
    .bind(path.into_inner())
    .bind(input.quantity)
    .bind(input.foil)
    .bind(&input.condition)
    .bind(input.price)
    .bind(input.acquired_on)
    .bind(&input.notes)
    .execute(pool.get_ref())
    .await
    .map_err(actix_web::error::ErrorInternalServerError)?;

    if result.rows_affected() == 0 {
        return Ok(HttpResponse::NotFound().body("Collection entry not found"));
    }
    Ok(see_other(&safe_redirect(form.redirect.as_deref(), "/collection")))
}

#[derive(serde::Deserialize)]
pub struct RedirectForm {
    redirect: Option<String>,
}

pub async fn delete(
    pool: web::Data<PgPool>,
    path: web::Path<i64>,
    // Optional: the body only carries a redirect target.
    form: Option<web::Form<RedirectForm>>,
) -> ActixResult<HttpResponse> {
    sqlx::query("DELETE FROM collection WHERE id = $1")
        .bind(path.into_inner())
        .execute(pool.get_ref())
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    Ok(see_other(&safe_redirect(form.as_ref().and_then(|f| f.redirect.as_deref()), "/collection")))
}

pub async fn export_csv(pool: web::Data<PgPool>, currency: web::Data<Currency>) -> ActixResult<HttpResponse> {
    let lots = collection::fetch_lots(&pool, **currency, None)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    let filename = format!("pi-binder-collection-{}.csv", chrono::Local::now().format("%Y-%m-%d"));
    Ok(HttpResponse::Ok()
        .content_type("text/csv; charset=utf-8")
        .insert_header((header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", filename)))
        .body(collection::to_csv(&lots, **currency)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(qty: &str, foil: Option<&str>, cond: &str, price: &str, date: &str, notes: &str) -> LotForm {
        LotForm {
            quantity: Some(qty.into()),
            foil: foil.map(String::from),
            condition: Some(cond.into()),
            price: Some(price.into()),
            acquired_on: Some(date.into()),
            notes: Some(notes.into()),
            redirect: None,
        }
    }

    #[test]
    fn parses_valid_lot() {
        let got = parse_lot_form(&form(" 4 ", Some("on"), "lp", "€2,50", "2026-11-30", "  from a trade ")).unwrap();
        assert_eq!(
            got,
            LotInput {
                quantity: 4,
                foil: true,
                condition: "LP".into(),
                price: Some(Decimal::new(250, 2)),
                acquired_on: NaiveDate::from_ymd_opt(2026, 11, 30),
                notes: Some("from a trade".into()),
            }
        );
        let minimal = parse_lot_form(&form("1", None, "NM", "", "", "")).unwrap();
        assert!(!minimal.foil && minimal.price.is_none() && minimal.acquired_on.is_none() && minimal.notes.is_none());
    }

    #[test]
    fn rejects_invalid_lots() {
        assert!(parse_lot_form(&form("0", None, "NM", "", "", "")).is_err());
        assert!(parse_lot_form(&form("1.5", None, "NM", "", "", "")).is_err());
        assert!(parse_lot_form(&form("1", None, "MINT", "", "", "")).is_err());
        assert!(parse_lot_form(&form("1", None, "NM", "-2", "", "")).is_err());
        assert!(parse_lot_form(&form("1", None, "NM", "", "30/11/2026", "")).is_err());
        assert!(parse_lot_form(&form("1", None, "NM", "", "", &"x".repeat(501))).is_err());
    }
}
