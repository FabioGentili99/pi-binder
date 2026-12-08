-- Migration: 005_collection
-- Owned cards. One row per "lot": a quantity of one printing bought at the
-- same price/condition. Buying more copies later adds another lot, so
-- profit/loss stays accurate per purchase.

CREATE TABLE IF NOT EXISTS collection (
    id BIGSERIAL PRIMARY KEY,
    card_id UUID NOT NULL REFERENCES cards(id) ON DELETE CASCADE,
    quantity INTEGER NOT NULL CHECK (quantity > 0),
    foil BOOLEAN NOT NULL DEFAULT FALSE,
    condition TEXT NOT NULL DEFAULT 'NM'
        CHECK (condition IN ('NM', 'LP', 'MP', 'HP', 'DMG')),
    purchase_price NUMERIC(10,2) CHECK (purchase_price >= 0),   -- per card
    -- Currency the purchase price is in (COLLECTION_CURRENCY when added), so
    -- switching the setting later never silently mislabels old prices.
    purchase_currency TEXT NOT NULL DEFAULT 'USD'
        CHECK (purchase_currency IN ('USD', 'EUR')),
    acquired_on DATE,
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_collection_card ON collection (card_id);
