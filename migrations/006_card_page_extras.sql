-- Migration: 006_card_page_extras
-- Extra Scryfall data for the card page. Filled in by the next import;
-- until then the page falls back to the small image and search links.

-- Store links from Scryfall, e.g. {"tcgplayer": "...", "cardmarket": "..."}
ALTER TABLE cards ADD COLUMN IF NOT EXISTS purchase_uris JSONB;
-- 488x680 "normal" image (image_uri is the 146x204 "small" one)
ALTER TABLE cards ADD COLUMN IF NOT EXISTS image_uri_normal TEXT;
