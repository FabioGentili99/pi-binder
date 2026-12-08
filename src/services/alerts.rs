//! Price alerts for watchlisted cards.
//!
//! After each import, `run` evaluates every watchlist rule against the newest
//! price snapshot, records triggered alerts in `price_alerts`, and pushes any
//! not-yet-sent alerts as one digest message to ntfy (if `NTFY_URL` is set).

use crate::models::PriceAlert;
use sqlx::PgPool;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Unsent alerts older than this are not pushed (e.g. when a notifier is
/// configured for the first time), only shown in the web UI.
const PENDING_MAX_AGE_DAYS: i32 = 7;
/// ntfy's message body limit is 4096 bytes; stay safely below it.
const MAX_BODY_BYTES: usize = 3500;

/// Record alerts triggered by the most recent price snapshot.
/// Idempotent: re-running for the same date inserts nothing new.
/// Returns the number of new alerts.
pub async fn evaluate(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        r#"
        WITH latest AS (
            SELECT MAX(recorded_at) AS d FROM price_history
        ),
        cur AS (
            SELECT
                w.card_id, w.alert_above_usd, w.alert_below_usd, w.alert_pct_change,
                ph.recorded_at, ph.price_usd AS price,
                (SELECT p.price_usd FROM price_history p
                  WHERE p.card_id = w.card_id
                    AND p.recorded_at < ph.recorded_at
                    AND p.price_usd IS NOT NULL
                  ORDER BY p.recorded_at DESC LIMIT 1) AS prev
            FROM watchlist w
            JOIN latest ON true
            JOIN price_history ph ON ph.card_id = w.card_id AND ph.recorded_at = latest.d
            WHERE ph.price_usd IS NOT NULL
        ),
        hits AS (
            -- Edge-triggered: fire on the day the threshold is crossed.
            SELECT card_id, recorded_at, 'above' AS kind, alert_above_usd AS threshold, price, prev
              FROM cur
             WHERE alert_above_usd IS NOT NULL AND price >= alert_above_usd
               AND (prev IS NULL OR prev < alert_above_usd)
            UNION ALL
            SELECT card_id, recorded_at, 'below', alert_below_usd, price, prev
              FROM cur
             WHERE alert_below_usd IS NOT NULL AND price <= alert_below_usd
               AND (prev IS NULL OR prev > alert_below_usd)
            UNION ALL
            SELECT card_id, recorded_at, 'pct_change', alert_pct_change, price, prev
              FROM cur
             WHERE alert_pct_change IS NOT NULL AND prev > 0
               AND ABS(price - prev) / prev * 100 >= alert_pct_change
        )
        INSERT INTO price_alerts (card_id, triggered_on, kind, threshold, price_usd, previous_price_usd)
        SELECT card_id, recorded_at, kind, threshold, price, prev FROM hits
        ON CONFLICT (card_id, triggered_on, kind) DO NOTHING
        "#,
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Base query for alerts joined with their card.
pub const ALERT_SELECT: &str = r#"
    SELECT a.id, a.card_id, c.name, c.set_code, a.triggered_on, a.kind,
           a.threshold, a.price_usd, a.previous_price_usd, a.notified_at
    FROM price_alerts a
    JOIN cards c ON c.id = a.card_id
"#;

async fn pending_alerts(pool: &PgPool) -> Result<Vec<PriceAlert>, sqlx::Error> {
    sqlx::query_as::<_, PriceAlert>(&format!(
        "{ALERT_SELECT}
         WHERE a.notified_at IS NULL
           AND a.created_at > NOW() - make_interval(days => $1)
         ORDER BY a.triggered_on, c.name, a.kind"
    ))
    .bind(PENDING_MAX_AGE_DAYS)
    .fetch_all(pool)
    .await
}

/// Build the notification title and body for a set of alerts.
pub fn build_digest(alerts: &[PriceAlert]) -> (String, String) {
    let title = match alerts.len() {
        1 => "MTG price alert".to_string(),
        n => format!("MTG price alerts: {} triggered", n),
    };

    let mut body = String::new();
    for (i, a) in alerts.iter().enumerate() {
        let line = format!(
            "{} {} ({}) {}\n",
            if a.is_up() { "\u{2191}" } else { "\u{2193}" },
            a.name,
            a.set_code_upper(),
            a.description()
        );
        if body.len() + line.len() > MAX_BODY_BYTES {
            body.push_str(&format!("...and {} more", alerts.len() - i));
            break;
        }
        body.push_str(&line);
    }
    (title, body.trim_end().to_string())
}

/// Push notifications to an ntfy topic (https://ntfy.sh or self-hosted).
pub struct Notifier {
    client: reqwest::Client,
    url: String,
    token: Option<String>,
    public_base_url: Option<String>,
}

impl Notifier {
    /// Configured from `NTFY_URL` (full topic URL), optional `NTFY_TOKEN`
    /// (access token for protected topics) and optional `PUBLIC_BASE_URL`
    /// (makes the notification open the watchlist when tapped).
    /// Returns None when `NTFY_URL` is unset or empty.
    pub fn from_env() -> Option<Self> {
        let non_empty = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let url = non_empty("NTFY_URL")?;
        Some(Self {
            client: reqwest::Client::new(),
            url,
            token: non_empty("NTFY_TOKEN"),
            public_base_url: non_empty("PUBLIC_BASE_URL").map(|u| u.trim_end_matches('/').to_string()),
        })
    }

    pub async fn send(&self, title: &str, body: &str, tags: &str) -> Result<(), BoxError> {
        let mut req = self
            .client
            .post(&self.url)
            .header("Title", title)
            .header("Tags", tags)
            .body(body.to_string());
        if let Some(base) = &self.public_base_url {
            req = req.header("Click", format!("{}/watchlist", base));
        }
        if let Some(token) = &self.token {
            req = req.bearer_auth(token);
        }
        req.send().await?.error_for_status()?;
        Ok(())
    }
}

/// Push all pending alerts as one message and mark them as sent.
/// Returns how many alerts were sent (0 when no notifier is configured).
pub async fn notify_pending(pool: &PgPool, notifier: Option<&Notifier>) -> Result<usize, BoxError> {
    let Some(notifier) = notifier else {
        return Ok(0);
    };
    let pending = pending_alerts(pool).await?;
    if pending.is_empty() {
        return Ok(0);
    }

    let (title, body) = build_digest(&pending);
    notifier.send(&title, &body, "chart_with_upwards_trend").await?;

    let ids: Vec<i64> = pending.iter().map(|a| a.id).collect();
    sqlx::query("UPDATE price_alerts SET notified_at = NOW() WHERE id = ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await?;
    Ok(pending.len())
}

/// Evaluate rules for the latest snapshot and push pending alerts.
pub async fn run(pool: &PgPool) -> Result<(), BoxError> {
    let new = evaluate(pool).await?;
    log::info!("Price alerts: {} new", new);

    let notifier = Notifier::from_env();
    if notifier.is_none() {
        log::info!("NTFY_URL not set; alerts are only shown on the /watchlist page");
    }
    let sent = notify_pending(pool, notifier.as_ref()).await?;
    if sent > 0 {
        log::info!("Price alerts: sent {} via ntfy", sent);
    }
    Ok(())
}

/// Send a test message to verify the ntfy configuration.
pub async fn send_test() -> Result<(), BoxError> {
    let notifier = Notifier::from_env().ok_or("NTFY_URL is not set")?;
    notifier
        .send(
            "MTG Price Tracker",
            "Test notification: price alerts are set up correctly.",
            "white_check_mark",
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use rust_decimal::Decimal;
    use std::str::FromStr;

    fn alert(kind: &str, threshold: &str, price: &str, prev: Option<&str>) -> PriceAlert {
        PriceAlert {
            id: 1,
            card_id: uuid::Uuid::nil(),
            name: "Lightning Bolt".into(),
            set_code: "lea".into(),
            triggered_on: NaiveDate::from_ymd_opt(2026, 12, 8).unwrap(),
            kind: kind.into(),
            threshold: Decimal::from_str(threshold).unwrap(),
            price_usd: Decimal::from_str(price).unwrap(),
            previous_price_usd: prev.map(|p| Decimal::from_str(p).unwrap()),
            notified_at: None,
        }
    }

    #[test]
    fn describes_each_alert_kind() {
        assert_eq!(
            alert("above", "500", "512.3", Some("480")).description(),
            "rose to $512.30 (alert at >= $500.00)"
        );
        assert_eq!(
            alert("below", "2.5", "2.4", Some("2.6")).description(),
            "fell to $2.40 (alert at <= $2.50)"
        );
        assert_eq!(
            alert("pct_change", "10.00", "3.30", Some("3.00")).description(),
            "moved +10.0% in a day, $3.00 -> $3.30 (alert at 10%)"
        );
        assert!(!alert("pct_change", "10", "2.70", Some("3.00")).is_up());
    }

    #[test]
    fn digest_single_and_multiple() {
        let (title, body) = build_digest(&[alert("above", "500", "512.30", Some("480"))]);
        assert_eq!(title, "MTG price alert");
        assert_eq!(body, "\u{2191} Lightning Bolt (LEA) rose to $512.30 (alert at >= $500.00)");

        let (title, body) = build_digest(&[alert("above", "1", "2", None), alert("below", "5", "4", None)]);
        assert_eq!(title, "MTG price alerts: 2 triggered");
        assert_eq!(body.lines().count(), 2);
    }

    #[test]
    fn digest_truncates_long_lists() {
        let many: Vec<_> = (0..200).map(|_| alert("above", "1", "2", None)).collect();
        let (_, body) = build_digest(&many);
        assert!(body.len() <= MAX_BODY_BYTES + 32);
        assert!(body.ends_with("more"));
    }
}
