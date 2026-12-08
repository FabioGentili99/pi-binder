-- Migration: 004_watchlist_alerts
-- Watchlist of card printings with optional price alert rules, plus a log of
-- triggered alerts. All prices are USD non-foil, like the movers view.

CREATE TABLE IF NOT EXISTS watchlist (
    card_id UUID PRIMARY KEY REFERENCES cards(id) ON DELETE CASCADE,
    added_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    added_price_usd NUMERIC(10,2),          -- price when added, for "change since added"
    -- Alert rules (NULL = rule disabled)
    alert_above_usd NUMERIC(10,2) CHECK (alert_above_usd >= 0),
    alert_below_usd NUMERIC(10,2) CHECK (alert_below_usd >= 0),
    alert_pct_change NUMERIC(6,2) CHECK (alert_pct_change > 0)  -- |daily change| >= this %
);

-- One row per triggered rule per card per price date. Alerts are
-- edge-triggered: 'above'/'below' fire on the day the price crosses the
-- threshold, not on every day it stays past it.
CREATE TABLE IF NOT EXISTS price_alerts (
    id BIGSERIAL PRIMARY KEY,
    card_id UUID NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    triggered_on DATE NOT NULL,             -- price_history.recorded_at that triggered it
    kind TEXT NOT NULL CHECK (kind IN ('above', 'below', 'pct_change')),
    threshold NUMERIC(10,2) NOT NULL,
    price_usd NUMERIC(10,2) NOT NULL,
    previous_price_usd NUMERIC(10,2),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    notified_at TIMESTAMPTZ,                -- NULL = not pushed yet (or no notifier configured)
    UNIQUE (card_id, triggered_on, kind)
);

CREATE INDEX IF NOT EXISTS idx_price_alerts_created ON price_alerts (created_at DESC);
CREATE INDEX IF NOT EXISTS idx_price_alerts_pending ON price_alerts (created_at)
    WHERE notified_at IS NULL;
