// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! SQL of the applied migrations. Never edit an applied migration: append a
//! new one.

/// Migration 1: the initial schema.
pub(crate) const SCHEMA_V1_SQL: &str = r#"
CREATE TABLE media_items (
    id INTEGER PRIMARY KEY,
    -- 0 photo, 1 video.
    kind INTEGER NOT NULL CHECK (kind IN (0, 1)),
    -- The raw bytes of the Unix path relative to the library root: Linux
    -- file names are bytes and need not be UTF-8.
    relative_path BLOB NOT NULL UNIQUE,
    file_size INTEGER NOT NULL CHECK (file_size >= 0),
    mime_type TEXT NOT NULL,
    -- Wall-clock capture time, in seconds from 1970-01-01 00:00:00 on the
    -- same wall clock, and its offset from UTC in seconds when known.
    captured_local INTEGER,
    captured_utc_offset INTEGER CHECK (captured_utc_offset IS NULL OR captured_local IS NOT NULL),
    imported_at_unix INTEGER NOT NULL,
    -- Stored pixel dimensions, before orientation; both or neither.
    width INTEGER CHECK (width > 0),
    height INTEGER CHECK (height > 0),
    -- EXIF orientation, 1 to 8.
    orientation INTEGER NOT NULL DEFAULT 1 CHECK (orientation BETWEEN 1 AND 8),
    video_duration_ms INTEGER CHECK (video_duration_ms >= 0),
    favourite INTEGER NOT NULL DEFAULT 0 CHECK (favourite IN (0, 1)),
    trashed_at_unix INTEGER,
    title TEXT,
    comment TEXT,
    event_id INTEGER REFERENCES events (id) ON DELETE SET NULL,
    camera_make TEXT,
    camera_model TEXT,
    lens TEXT,
    f_number REAL,
    exposure_time_seconds REAL,
    iso INTEGER,
    focal_length_mm REAL,
    focal_length_35mm INTEGER,
    latitude REAL,
    longitude REAL,
    -- glister_domain::CaptureModes bits.
    capture_modes INTEGER NOT NULL DEFAULT 0,
    CHECK ((width IS NULL) = (height IS NULL)),
    CHECK ((latitude IS NULL) = (longitude IS NULL))
);

-- The timeline order: capture time, or import time for an item without
-- one (glister_domain::MediaItem::timeline_time), newest first. Queries
-- must repeat this exact expression and filter for SQLite to use it.
CREATE INDEX media_items_timeline
    ON media_items (COALESCE(captured_local, imported_at_unix) DESC, id DESC)
    WHERE trashed_at_unix IS NULL;

CREATE INDEX media_items_event ON media_items (event_id);

CREATE TABLE events (
    id INTEGER PRIMARY KEY,
    name TEXT,
    key_item_id INTEGER REFERENCES media_items (id) ON DELETE SET NULL
);

CREATE INDEX events_key_item ON events (key_item_id);

CREATE TABLE albums (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL
);

CREATE TABLE album_items (
    album_id INTEGER NOT NULL REFERENCES albums (id) ON DELETE CASCADE,
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    PRIMARY KEY (album_id, item_id)
) WITHOUT ROWID;

CREATE INDEX album_items_item ON album_items (item_id);

CREATE TABLE tags (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE item_tags (
    tag_id INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    PRIMARY KEY (tag_id, item_id)
) WITHOUT ROWID;

CREATE INDEX item_tags_item ON item_tags (item_id);

-- Which Shotwell row each imported item came from, so a new import
-- updates it rather than adding it again. `item_id` becomes NULL when the
-- item is deleted from Glister, and a new import then leaves it deleted.
-- `shotwell_path` is the raw bytes of Shotwell's absolute `filename` at
-- import: a row whose path differs is a Shotwell id reused for another
-- file. Glister's own path may change without breaking the mapping.
-- `flags`, `rating` and `transformations` are Shotwell's values verbatim:
-- the hidden, offline and rating states Glister has no equivalent for,
-- and the edits a later milestone renders. `editable_path` holds the raw
-- bytes of the absolute path of Shotwell's externally edited copy.
CREATE TABLE shotwell_items (
    -- 0 PhotoTable, 1 VideoTable.
    shotwell_kind INTEGER NOT NULL CHECK (shotwell_kind IN (0, 1)),
    shotwell_id INTEGER NOT NULL,
    item_id INTEGER UNIQUE REFERENCES media_items (id) ON DELETE SET NULL,
    shotwell_path BLOB NOT NULL,
    flags INTEGER NOT NULL,
    rating INTEGER NOT NULL,
    transformations TEXT,
    editable_path BLOB,
    PRIMARY KEY (shotwell_kind, shotwell_id)
) WITHOUT ROWID;

-- Which Shotwell event each imported event came from; as above.
CREATE TABLE shotwell_events (
    shotwell_id INTEGER PRIMARY KEY,
    event_id INTEGER UNIQUE REFERENCES events (id) ON DELETE SET NULL
);
"#;

/// Migration 2: file facts and the library root.
pub(crate) const SCHEMA_V2_SQL: &str = r#"
-- 1 once the file-derived columns were read from the file itself: size,
-- MIME type, capture time, pixel size, orientation, video duration, camera
-- and exposure facts, location and capture modes. Until then they hold
-- what the import knew (Shotwell's values). A Shotwell import never
-- overwrites them afterwards.
ALTER TABLE media_items
    ADD COLUMN file_facts_read INTEGER NOT NULL DEFAULT 0 CHECK (file_facts_read IN (0, 1));

CREATE INDEX media_items_file_facts_unread ON media_items (id) WHERE file_facts_read = 0;

-- The one library the database describes: the raw bytes of the absolute
-- path its items' relative paths start from.
CREATE TABLE library (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    root BLOB NOT NULL
);
"#;
