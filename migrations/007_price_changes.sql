-- Migration: 007_price_changes
-- Replaces daily_price_movers (USD non-foil, previous snapshot only) with
-- price_changes: one row per card with its latest prices and the prices at
-- four comparison dates, for USD / USD foil / EUR / EUR foil. The movers page
-- filters and sorts this at request time. Refreshed after every import.
--
-- Comparison dates are global snapshot dates (imports cover all cards):
--   d1  = the previous snapshot
--   d7/d30/d90 = the latest snapshot at least 7/30/90 days before the latest
-- Each is a single index lookup on idx_price_history_date. A date is NULL
-- when there is not enough history yet.

DROP MATERIALIZED VIEW IF EXISTS daily_price_movers;

CREATE MATERIALIZED VIEW IF NOT EXISTS price_changes AS
WITH latest AS (
    SELECT MAX(recorded_at) AS d FROM price_history
),
dates AS (
    SELECT
        l.d AS latest,
        (SELECT MAX(recorded_at) FROM price_history WHERE recorded_at < l.d)       AS d1,
        (SELECT MAX(recorded_at) FROM price_history WHERE recorded_at <= l.d - 7)  AS d7,
        (SELECT MAX(recorded_at) FROM price_history WHERE recorded_at <= l.d - 30) AS d30,
        (SELECT MAX(recorded_at) FROM price_history WHERE recorded_at <= l.d - 90) AS d90
    FROM latest l
)
SELECT
    cur.card_id,
    dates.latest, dates.d1, dates.d7, dates.d30, dates.d90,
    cur.price_usd       AS usd_now,
    cur.price_usd_foil  AS usd_foil_now,
    cur.price_eur       AS eur_now,
    cur.price_eur_foil  AS eur_foil_now,
    b1.price_usd  AS usd_1,  b1.price_usd_foil  AS usd_foil_1,  b1.price_eur  AS eur_1,  b1.price_eur_foil  AS eur_foil_1,
    b7.price_usd  AS usd_7,  b7.price_usd_foil  AS usd_foil_7,  b7.price_eur  AS eur_7,  b7.price_eur_foil  AS eur_foil_7,
    b30.price_usd AS usd_30, b30.price_usd_foil AS usd_foil_30, b30.price_eur AS eur_30, b30.price_eur_foil AS eur_foil_30,
    b90.price_usd AS usd_90, b90.price_usd_foil AS usd_foil_90, b90.price_eur AS eur_90, b90.price_eur_foil AS eur_foil_90
FROM dates
JOIN price_history cur ON cur.recorded_at = dates.latest
LEFT JOIN price_history b1  ON b1.card_id  = cur.card_id AND b1.recorded_at  = dates.d1
LEFT JOIN price_history b7  ON b7.card_id  = cur.card_id AND b7.recorded_at  = dates.d7
LEFT JOIN price_history b30 ON b30.card_id = cur.card_id AND b30.recorded_at = dates.d30
LEFT JOIN price_history b90 ON b90.card_id = cur.card_id AND b90.recorded_at = dates.d90;

-- Required for REFRESH MATERIALIZED VIEW CONCURRENTLY.
CREATE UNIQUE INDEX IF NOT EXISTS idx_price_changes_card ON price_changes (card_id);
