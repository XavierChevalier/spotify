CREATE TABLE library_item (
    key INTEGER PRIMARY KEY,
    kind INTEGER NOT NULL,
    -- Place in the listing of its kind: the greatest is at the top.
    rank INTEGER NOT NULL,
    uri TEXT NOT NULL UNIQUE,
    -- What the item is found by: normalized, one name per line.
    names TEXT NOT NULL,
    -- The whole entity as JSON.
    payload TEXT NOT NULL
) STRICT;

CREATE INDEX library_item_by_rank ON library_item (kind, rank);

-- Index of `library_item.names`, by `library_item.key`. Holds no copy of the text.
-- Names only contain letters, digits and separators: for them `ascii` splits exactly like
-- `sillon_domain::normalize`, whatever the script, which `unicode61` does not.
CREATE VIRTUAL TABLE library_search USING fts5 (
    names, content = '', contentless_delete = 1, detail = none, tokenize = 'ascii'
);
