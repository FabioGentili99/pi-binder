//! Dashboard counters that stay cheap as price_history grows
//! (~110k rows per daily import, i.e. tens of millions after a year).

use sqlx::PgPool;

/// Number of distinct snapshot dates, exact.
///
/// `COUNT(DISTINCT recorded_at)` reads every row. This "loose index scan"
/// instead hops from one date to the next older one through
/// idx_price_history_date: one index lookup per day of data.
pub async fn days_tracked(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"
        WITH RECURSIVE days AS (
            (SELECT recorded_at FROM price_history ORDER BY recorded_at DESC LIMIT 1)
            UNION ALL
            SELECT (SELECT p.recorded_at FROM price_history p
                    WHERE p.recorded_at < days.recorded_at
                    ORDER BY p.recorded_at DESC LIMIT 1)
            FROM days
            WHERE days.recorded_at IS NOT NULL
        )
        SELECT COUNT(recorded_at) FROM days
        "#,
    )
    .fetch_one(pool)
    .await
}

/// Number of price rows: Postgres's planner estimate (kept fresh by the
/// `ANALYZE` after each import) instead of an exact `COUNT(*)`, which would
/// read the whole table. Returns (count, is_exact). Falls back to an exact
/// count when the table has never been analyzed.
pub async fn price_points(pool: &PgPool) -> Result<(i64, bool), sqlx::Error> {
    let estimate: f32 = sqlx::query_scalar("SELECT reltuples FROM pg_class WHERE oid = 'price_history'::regclass")
        .fetch_one(pool)
        .await?;
    if estimate >= 0.0 {
        return Ok((estimate.round() as i64, false));
    }
    let exact: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM price_history").fetch_one(pool).await?;
    Ok((exact, true))
}

/// Refresh planner statistics (and the row estimate) after an import.
pub async fn analyze_price_history(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("ANALYZE price_history").execute(pool).await.map(|_| ())
}

/// "1234567" -> "1,234,567"
pub fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{}", out) } else { out }
}

/// Compact approximate count: "469k", "12.3M".
pub fn approx(n: i64) -> String {
    match n {
        n if n >= 10_000_000 => format!("{:.0}M", n as f64 / 1e6),
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{:.0}k", n as f64 / 1e3),
        n => thousands(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_counts() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(120527), "120,527");
        assert_eq!(thousands(-1234567), "-1,234,567");
        assert_eq!(approx(9_999), "9,999");
        assert_eq!(approx(469_354), "469k");
        assert_eq!(approx(1_234_567), "1.2M");
        assert_eq!(approx(40_150_000), "40M");
    }
}
