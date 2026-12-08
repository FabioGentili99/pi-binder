-- Migration: 002_trigram_search
-- Trigram index so substring search (LOWER(name) LIKE '%...%') and fuzzy
-- matching (word_similarity / <% operator) use an index instead of scanning
-- the whole cards table.
--
-- pg_trgm ships with postgresql-contrib and is a trusted extension
-- (PostgreSQL 13+), so the database owner can create it without superuser.

CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE INDEX IF NOT EXISTS idx_cards_name_trgm
    ON cards USING gin (LOWER(name) gin_trgm_ops);
