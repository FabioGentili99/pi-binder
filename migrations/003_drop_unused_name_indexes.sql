-- Migration: 003_drop_unused_name_indexes
-- Both indexes were created in 001 but no query uses them; they only add
-- write cost to every daily import. Name search uses idx_cards_name_trgm (002).
--
-- idx_cards_name:       full-text (to_tsvector) index; nothing queries with @@.
-- idx_cards_name_lower: btree on LOWER(name); can't serve LIKE '%...%', and
--                       there are no equality lookups on LOWER(name).

DROP INDEX IF EXISTS idx_cards_name;
DROP INDEX IF EXISTS idx_cards_name_lower;
