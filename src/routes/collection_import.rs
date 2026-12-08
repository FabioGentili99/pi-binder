use actix_multipart::Multipart;
use actix_web::{web, HttpResponse, Result as ActixResult};
use askama::Template;
use futures_util::TryStreamExt;
use sqlx::PgPool;

use super::form::{bad_request, see_other};
use crate::currency::Currency;
use crate::services::collection_import::{self as import, ImportLot, Issue};

/// Max upload size. A 50k-row ManaBox export is about 8 MB.
pub const MAX_UPLOAD_BYTES: usize = 15 * 1024 * 1024;
/// Preview table rows shown (all rows are still imported).
const PREVIEW_ROWS: usize = 500;

pub struct PreviewRow {
    pub line: usize,
    pub card_id: String,
    pub name: String,
    pub set_code: String,
    pub collector_number: String,
    pub quantity: i32,
    pub foil: bool,
    pub condition: String,
    pub price: String,
    pub matched_by: &'static str,
    pub guessed: bool,
}

pub struct Preview {
    pub source: &'static str,
    pub rows: Vec<PreviewRow>,
    pub total_lots: usize,
    pub total_cards: i64,
    pub guessed: usize,
    pub skipped: usize,
    pub issues: Vec<Issue>,
    pub lots_json: String,
}

#[derive(Template)]
#[template(path = "collection_import.html")]
struct ImportTemplate {
    preview: Option<Preview>,
    error: Option<String>,
    currency_code: &'static str,
    existing_lots: i64,
    preview_limit: usize,
}

async fn existing_lots(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM collection").fetch_one(pool).await.unwrap_or(0)
}

fn render(t: ImportTemplate) -> ActixResult<HttpResponse> {
    Ok(HttpResponse::Ok()
        .content_type("text/html; charset=utf-8")
        .body(t.render().map_err(actix_web::error::ErrorInternalServerError)?))
}

pub async fn page(pool: web::Data<PgPool>, currency: web::Data<Currency>) -> ActixResult<HttpResponse> {
    render(ImportTemplate {
        preview: None,
        error: None,
        currency_code: currency.code(),
        existing_lots: existing_lots(&pool).await,
        preview_limit: PREVIEW_ROWS,
    })
}

/// Read the uploaded file (`file`) or pasted text (`text`), whichever is set.
async fn read_upload(mut payload: Multipart) -> ActixResult<Result<String, String>> {
    let mut file: Vec<u8> = Vec::new();
    let mut text = String::new();
    while let Some(mut field) = payload.try_next().await? {
        let name = field.name().unwrap_or_default().to_string();
        let mut buf = Vec::new();
        while let Some(chunk) = field.try_next().await? {
            if buf.len() + chunk.len() > MAX_UPLOAD_BYTES {
                return Ok(Err(format!("File too large (max {} MB)", MAX_UPLOAD_BYTES / 1024 / 1024)));
            }
            buf.extend_from_slice(&chunk);
        }
        match name.as_str() {
            "file" => file = buf,
            "text" => text = import::decode(&buf),
            _ => {}
        }
    }
    Ok(if !file.is_empty() {
        Ok(import::decode(&file))
    } else if !text.trim().is_empty() {
        Ok(text)
    } else {
        Err("Choose a CSV file or paste CSV text".into())
    })
}

/// Parse and match a CSV, then show what would be imported.
pub async fn preview(
    pool: web::Data<PgPool>,
    currency: web::Data<Currency>,
    payload: Multipart,
) -> ActixResult<HttpResponse> {
    let currency = **currency;
    let base = |error: Option<String>, preview: Option<Preview>, existing: i64| ImportTemplate {
        preview,
        error,
        currency_code: currency.code(),
        existing_lots: existing,
        preview_limit: PREVIEW_ROWS,
    };
    let existing = existing_lots(&pool).await;

    let text = match read_upload(payload).await? {
        Ok(t) => t,
        Err(e) => return render(base(Some(e), None, existing)),
    };
    let parsed = match import::parse_csv(&text, currency) {
        Ok(p) => p,
        Err(e) => return render(base(Some(e), None, existing)),
    };
    let (matched, match_issues) = import::resolve(&pool, parsed.rows)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;

    let mut issues = parsed.issues;
    issues.extend(match_issues);
    issues.sort_by_key(|i| i.line);

    let lots: Vec<ImportLot> = matched.iter().map(ImportLot::from).collect();
    let rows = matched
        .iter()
        .take(PREVIEW_ROWS)
        .map(|m| PreviewRow {
            line: m.row.line,
            card_id: m.card.id.to_string(),
            name: m.card.name.clone(),
            set_code: m.card.set_code.to_uppercase(),
            collector_number: m.card.collector_number.clone(),
            quantity: m.row.quantity,
            foil: m.row.foil,
            condition: m.row.condition.clone(),
            price: m.row.price.map(|p| m.row.currency.format(p)).unwrap_or_default(),
            matched_by: m.kind.label(),
            guessed: m.kind.is_guess(),
        })
        .collect();

    let preview = Preview {
        source: parsed.source,
        rows,
        total_lots: lots.len(),
        total_cards: lots.iter().map(|l| l.quantity as i64).sum(),
        guessed: matched.iter().filter(|m| m.kind.is_guess()).count(),
        skipped: issues.iter().filter(|i| i.skipped).count(),
        issues,
        lots_json: serde_json::to_string(&lots).map_err(actix_web::error::ErrorInternalServerError)?,
    };
    render(base(None, Some(preview), existing))
}

#[derive(serde::Deserialize)]
pub struct ConfirmForm {
    lots: String,
    mode: Option<String>,
}

pub async fn confirm(pool: web::Data<PgPool>, form: web::Form<ConfirmForm>) -> ActixResult<HttpResponse> {
    let lots: Vec<ImportLot> = match serde_json::from_str(&form.lots) {
        Ok(l) => l,
        Err(_) => return Ok(bad_request("Import data is corrupted; please upload the file again")),
    };
    if lots.is_empty() {
        return Ok(bad_request("Nothing to import"));
    }
    if lots.len() > import::MAX_ROWS {
        return Ok(bad_request("Too many rows"));
    }
    if let Some((i, e)) = lots.iter().enumerate().find_map(|(i, l)| l.validate().err().map(|e| (i, e))) {
        return Ok(bad_request(&format!("Entry {}: {}", i + 1, e)));
    }
    let replace = form.mode.as_deref() == Some("replace");
    let inserted = import::save(&pool, &lots, replace)
        .await
        .map_err(actix_web::error::ErrorInternalServerError)?;
    Ok(see_other(&format!(
        "/collection?imported={}{}",
        inserted,
        if replace { "&replaced=1" } else { "" }
    )))
}
