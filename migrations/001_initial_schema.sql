-- Migration: 001_initial_schema
-- Designed for extendability (deck building features planned)

-- Cards table: stores the latest known metadata for each card printing
CREATE TABLE IF NOT EXISTS cards (
    id UUID PRIMARY KEY,                          -- Scryfall UUID
    oracle_id UUID,                               -- Groups all printings of the same card
    name TEXT NOT NULL,
    set_code TEXT NOT NULL,
    set_name TEXT NOT NULL,
    collector_number TEXT NOT NULL,
    rarity TEXT NOT NULL,
    mana_cost TEXT,
    cmc REAL,
    type_line TEXT,
    oracle_text TEXT,
    colors TEXT[],                                 -- Array of color letters
    color_identity TEXT[],
    image_uri TEXT,                                -- Small image URI from Scryfall
    scryfall_uri TEXT,
    released_at DATE,
    layout TEXT,
    legalities JSONB DEFAULT '{}',                -- Format legality map
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Price snapshots: one row per card per day
CREATE TABLE IF NOT EXISTS price_history (
    id BIGSERIAL PRIMARY KEY,
    card_id UUID NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    recorded_at DATE NOT NULL DEFAULT CURRENT_DATE,
    price_usd NUMERIC(10,2),
    price_usd_foil NUMERIC(10,2),
    price_eur NUMERIC(10,2),
    price_eur_foil NUMERIC(10,2),
    price_tix NUMERIC(10,2),
    UNIQUE(card_id, recorded_at)
);

-- Indexes for common queries
CREATE INDEX IF NOT EXISTS idx_cards_name ON cards USING gin (to_tsvector('english', name));
CREATE INDEX IF NOT EXISTS idx_cards_name_lower ON cards (LOWER(name));
CREATE INDEX IF NOT EXISTS idx_cards_oracle_id ON cards (oracle_id);
CREATE INDEX IF NOT EXISTS idx_cards_set_code ON cards (set_code);
CREATE INDEX IF NOT EXISTS idx_price_history_card_date ON price_history (card_id, recorded_at DESC);
CREATE INDEX IF NOT EXISTS idx_price_history_date ON price_history (recorded_at DESC);
CREATE INDEX IF NOT EXISTS idx_price_history_usd ON price_history (price_usd DESC NULLS LAST)
    WHERE price_usd IS NOT NULL;

-- Future: deck building tables (placeholder for planning)
-- CREATE TABLE IF NOT EXISTS decks ( ... );
-- CREATE TABLE IF NOT EXISTS deck_cards ( ... );

-- Materialized view for daily price movers (refreshed by cron after import)
CREATE MATERIALIZED VIEW IF NOT EXISTS daily_price_movers AS
WITH latest_two AS (
    SELECT
        card_id,
        recorded_at,
        price_usd,
        ROW_NUMBER() OVER (PARTITION BY card_id ORDER BY recorded_at DESC) AS rn
    FROM price_history
    WHERE price_usd IS NOT NULL
),
diffs AS (
    SELECT
        t.card_id,
        t.price_usd AS current_price,
        y.price_usd AS previous_price,
        t.price_usd - y.price_usd AS abs_change,
        CASE WHEN y.price_usd > 0
             THEN ROUND(((t.price_usd - y.price_usd) / y.price_usd) * 100, 2)
             ELSE NULL
        END AS pct_change,
        t.recorded_at
    FROM latest_two t
    JOIN latest_two y ON t.card_id = y.card_id AND y.rn = 2
    WHERE t.rn = 1
      AND t.price_usd IS NOT NULL
      AND y.price_usd IS NOT NULL
      AND t.price_usd != y.price_usd
)
SELECT
    d.card_id,
    c.name,
    c.set_code,
    c.set_name,
    c.image_uri,
    d.current_price,
    d.previous_price,
    d.abs_change,
    d.pct_change,
    d.recorded_at
FROM diffs d
JOIN cards c ON c.id = d.card_id
ORDER BY ABS(d.abs_change) DESC;

CREATE UNIQUE INDEX IF NOT EXISTS idx_daily_movers_card ON daily_price_movers (card_id);
