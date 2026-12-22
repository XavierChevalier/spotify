CREATE TABLE page (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    stored_ms INTEGER NOT NULL,
    -- Greater is more recent. A counter: unlike a clock, it never goes back nor repeats.
    last_use INTEGER NOT NULL,
    bytes INTEGER NOT NULL AS (octet_length(key) + octet_length(value)) STORED
) STRICT;

-- Covers the choice of the pages to evict, which then reads no value.
CREATE INDEX page_by_last_use ON page (last_use, bytes);
