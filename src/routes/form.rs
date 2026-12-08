//! Small helpers shared by form-handling routes.

use actix_web::{http::header, HttpResponse};
use rust_decimal::Decimal;
use std::str::FromStr;

pub fn see_other(location: &str) -> HttpResponse {
    HttpResponse::SeeOther()
        .insert_header((header::LOCATION, location.to_string()))
        .finish()
}

pub fn bad_request(msg: &str) -> HttpResponse {
    HttpResponse::BadRequest()
        .content_type("text/plain; charset=utf-8")
        .body(msg.to_string())
}

/// Only allow same-site relative redirects ("/card/..."), never "//host".
pub fn safe_redirect(target: Option<&str>, fallback: &str) -> String {
    match target {
        Some(t) if t.starts_with('/') && !t.starts_with("//") && !t.contains('\\') => t.to_string(),
        _ => fallback.to_string(),
    }
}

/// Parse an optional form number: empty -> None, otherwise a non-negative
/// decimal rounded to 2 places. A leading "$"/"€", trailing "%" and a
/// decimal comma are tolerated.
pub fn parse_optional_amount(field: &str, value: &Option<String>) -> Result<Option<Decimal>, String> {
    let raw = value
        .as_deref()
        .unwrap_or("")
        .trim()
        .trim_start_matches(['$', '\u{20ac}'])
        .trim_end_matches(['%', '\u{20ac}'])
        .trim();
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
        assert_eq!(parse_optional_amount("x", &s("\u{20ac}4")), Ok(Some(Decimal::from(4))));
        assert_eq!(parse_optional_amount("x", &s("4\u{20ac}")), Ok(Some(Decimal::from(4))));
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
