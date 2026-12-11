// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! SQL of the applied migrations. Never edit an applied migration: append a
//! new one.

/// Migration 1: the library, as the alpha's migrations had built it, in the
/// order they made each table, index and trigger; a column added to a
/// table after it was made comes last in it.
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
    file_facts_read INTEGER NOT NULL DEFAULT 0 CHECK (file_facts_read IN (0, 1)),
    -- Which of the item's capture time (1), location (2), title (4) and
    -- comment (8) the user set, in Glister or in Shotwell, without the file
    -- holding it: reading the file never replaces them, and the metadata
    -- mirror is to write them to its XMP sidecar. A Shotwell import makes the
    -- first read of each file compare the two.
    edited INTEGER NOT NULL DEFAULT 0,
    -- The capture time last written to the item's XMP sidecar, or read from
    -- it, with its UTC offset. An item whose edited capture time differs is
    -- due a write: a change not yet written (Glister stopped, or the write
    -- failed) is found again at the next start.
    sidecar_captured_local INTEGER,
    sidecar_captured_utc_offset INTEGER,
    -- The import that brought the item in, named by the Unix second it
    -- started: items imported together share it. A Shotwell import uses
    -- Shotwell's own import id, which is that second (ImportID.generate).
    -- The default only serves this migration: every insert sets it.
    import_batch INTEGER NOT NULL DEFAULT 0,
    content_hash BLOB CHECK (content_hash IS NULL OR length(content_hash) = 32),
    hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    -- The modification time of the item's file, in Unix seconds, when it was
    -- last read (with `file_size`): a file whose size or time differs from
    -- these was changed outside Glister. NULL until the file is read again or
    -- the library check first sees it.
    file_modified_unix INTEGER,
    -- The item's place in `places`; 0 when no place is near enough, so no
    -- foreign key. NULL until named, and again whenever the location changes.
    place_id INTEGER,
    -- 1 once the user changed the item's date or tags in Glister, from this
    -- version on: its XMP sidecar then mirrors all its edited values, title
    -- and comment included, and all its tags. Never cleared, so an undo
    -- leaves the other values mirrored. Items changed before this version
    -- keep their sidecars as they were written until they are changed again:
    -- nothing is written for an item the user did not touch.
    sidecar_mirror INTEGER NOT NULL DEFAULT 0,
    -- The title and comment last written to the item's sidecar (`dc:title`,
    -- `dc:description`), which Glister alone takes back out of it.
    sidecar_title TEXT,
    sidecar_comment TEXT,
    -- The orientation last written to the item's sidecar (`tiff:Orientation`),
    -- which Glister alone takes back out of it.
    sidecar_orientation INTEGER CHECK (sidecar_orientation BETWEEN 1 AND 8),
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

-- Which Shotwell event each imported event came from; as above.
CREATE TABLE shotwell_events (
    shotwell_id INTEGER PRIMARY KEY,
    event_id INTEGER UNIQUE REFERENCES events (id) ON DELETE SET NULL
);

CREATE INDEX media_items_file_facts_unread ON media_items (id) WHERE file_facts_read = 0;

-- The one library the database describes: the raw bytes of the absolute
-- path its items' relative paths start from.
CREATE TABLE library (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    root BLOB NOT NULL
);

-- People's own state. `enabled`: the face scanner runs only once the user
-- turns People on. `next_face_id`: no face id is ever handed out twice, so
-- a correction aimed at a face a rescan deleted fails instead of landing
-- on another face.
CREATE TABLE face_index (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    next_face_id INTEGER NOT NULL DEFAULT 1 CHECK (next_face_id >= 1)
);

-- People, created only by the user. Ids are never reused, so a stale
-- reference to a deleted person cannot name a new one.
CREATE TABLE persons (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL CHECK (name <> ''),
    hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    main_face_id INTEGER REFERENCES faces (id) ON DELETE SET NULL
);

-- Faces in photos. Boxes and landmarks are fractions of the picture as
-- displayed. The user owns `origin` = 1, `status` <> 0, `assigned_by` = 1
-- and `face_rejections`; the rest is machine state, which a rescan or a
-- recompute may rewrite. Ids come from the face set, never reused.
CREATE TABLE faces (
    id INTEGER PRIMARY KEY,
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    x REAL NOT NULL,
    y REAL NOT NULL,
    width REAL NOT NULL,
    height REAL NOT NULL,
    -- 0 found by the detector, 1 drawn by the user.
    origin INTEGER NOT NULL CHECK (origin IN (0, 1)),
    -- 0 a face, 1 not a face, 2 ignored.
    status INTEGER NOT NULL CHECK (status IN (0, 1, 2)),
    person_id INTEGER REFERENCES persons (id),
    -- 0 by the machine, 1 by the user.
    assigned_by INTEGER CHECK (assigned_by IN (0, 1)),
    -- Unnamed cluster, renumbered by each recompute.
    cluster_id INTEGER,
    -- The latest analysis of the face in the box, by `embedder`; all NULL
    -- until the face is embedded. `landmarks`: five (x, y) pairs and
    -- `embedding`: a unit vector, both as little-endian f32.
    embedder TEXT,
    landmarks BLOB,
    score REAL,
    size REAL,
    sharpness REAL,
    frontality REAL,
    embedding BLOB,
    CHECK ((person_id IS NULL) = (assigned_by IS NULL)),
    -- An inactive face (not a face, ignored) keeps only the user's name.
    CHECK (status = 0 OR assigned_by IS NULL OR assigned_by = 1),
    CHECK ((embedder IS NULL) = (landmarks IS NULL) AND (embedder IS NULL) = (score IS NULL) AND (embedder IS NULL) = (size IS NULL) AND (embedder IS NULL) = (sharpness IS NULL) AND (embedder IS NULL) = (frontality IS NULL) AND (embedder IS NULL) = (embedding IS NULL))
);

CREATE INDEX faces_item ON faces (item_id);

CREATE INDEX faces_person ON faces (person_id) WHERE person_id IS NOT NULL;

-- "Not this person": the face is never assigned to that person again.
CREATE TABLE face_rejections (
    face_id INTEGER NOT NULL REFERENCES faces (id) ON DELETE CASCADE,
    person_id INTEGER NOT NULL REFERENCES persons (id),
    PRIMARY KEY (face_id, person_id)
) WITHOUT ROWID;

CREATE INDEX face_rejections_person ON face_rejections (person_id);

-- "Is this X?" for the unnamed clusters that resemble a person: machine
-- state, replaced by each recompute.
CREATE TABLE face_suggestions (
    cluster_id INTEGER PRIMARY KEY,
    person_id INTEGER NOT NULL REFERENCES persons (id) ON DELETE CASCADE,
    similarity REAL NOT NULL
);

CREATE INDEX face_suggestions_person ON face_suggestions (person_id);

-- The photos the scanner has analysed, and with which embedder; finding
-- no face is a result too. A photo is scanned again when the embedder
-- changes.
CREATE TABLE face_scans (
    item_id INTEGER PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE,
    embedder TEXT NOT NULL,
    failed INTEGER NOT NULL DEFAULT 0 CHECK (failed IN (0, 1))
);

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
    shotwell_kind INTEGER NOT NULL CHECK (shotwell_kind IN (0, 1)),
    shotwell_id INTEGER NOT NULL,
    item_id INTEGER UNIQUE REFERENCES media_items (id) ON DELETE SET NULL,
    shotwell_path BLOB NOT NULL,
    flags INTEGER NOT NULL,
    rating INTEGER NOT NULL,
    transformations TEXT,
    editable_path BLOB,
    -- Whether Shotwell marked the item a favourite, and had it in its trash,
    -- at the last import. A re-import changes the item's favourite or Trash
    -- only where these changed. Until now only Shotwell set either, so the
    -- item's own values are Shotwell's.
    favourite INTEGER NOT NULL DEFAULT 0,
    trashed INTEGER NOT NULL DEFAULT 0,
    -- The item's capture time (`exposure_time`, as Shotwell stores it),
    -- location, title and comment at the last import, once `described`: a
    -- re-import changes only what changed since, and clears what Shotwell no
    -- longer has. An item whose file is unread still holds Shotwell's
    -- location, title and comment; its time, as this computer's wall clock,
    -- cannot give back Shotwell's, and is left unknown (NULL), which the next
    -- import replaces.
    described INTEGER NOT NULL DEFAULT 0,
    exposure_time INTEGER,
    latitude REAL,
    longitude REAL,
    title TEXT,
    comment TEXT,
    -- Whether Shotwell hid the item at the last import: a re-import changes
    -- the item's hidden state only where this changed, as for favourites.
    -- Shotwell hides a photo with its deprecated HIDDEN flag (0x01 in
    -- PhotoTable.flags) or a rejected rating (-1), and a video with a
    -- rejected rating (glister_shotwell_import::flags). The mapping keeps
    -- both verbatim: the items imported so far take Shotwell's state.
    hidden INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (shotwell_kind, shotwell_id, shotwell_path)
) WITHOUT ROWID;

-- The faces of one unnamed group, for its page.
CREATE INDEX faces_cluster ON faces (cluster_id) WHERE cluster_id IS NOT NULL;

CREATE TABLE preferences (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    -- 1 when the viewer fills the space around a picture with the picture
    -- blurred, 0 for the plain backdrop.
    viewer_blurred_fill INTEGER NOT NULL DEFAULT 1 CHECK (viewer_blurred_fill IN (0, 1)),
    -- 1 when an exported copy lists its picture's tags as keywords, 0 (the
    -- default) for none: a copy for sharing says only what the user chose.
    export_tags INTEGER NOT NULL DEFAULT 0 CHECK (export_tags IN (0, 1)),
    -- 1 when Glister keeps the library organised: it moves each file into the
    -- Year/Month/Day folder of its date. 0 (the default): it never moves or
    -- renames a file.
    keep_organised INTEGER NOT NULL DEFAULT 0 CHECK (keep_organised IN (0, 1)),
    -- 1 (the default) when a video in the timeline plays in its thumbnail,
    -- muted, while the pointer rests on it; 0 for still thumbnails only.
    play_videos_on_hover INTEGER NOT NULL DEFAULT 1 CHECK (play_videos_on_hover IN (0, 1)),
    -- 1 when a person's page opens on their faces, as the user last chose;
    -- 0 (the default) for their photos.
    person_page_faces INTEGER NOT NULL DEFAULT 0 CHECK (person_page_faces IN (0, 1)),
    -- What heavy pictures become (glister_domain::PhotoEncoding): 0 JPEG and
    -- 1 JPEG XL, both downscaled to photo_long_edge, or 2 JPEG XL lossless at
    -- full size, the default, which loses nothing. The settings say how,
    -- never when: pictures are shrunk only when the user asks.
    photo_encoding INTEGER NOT NULL DEFAULT 2 CHECK (photo_encoding IN (0, 1, 2)),
    -- The long edge the downscaling modes fit pictures to, in pixels: 2048
    -- to 8192 in steps of 256. Never upscaled.
    photo_long_edge INTEGER NOT NULL DEFAULT 4096 CHECK (photo_long_edge BETWEEN 2048 AND 8192 AND photo_long_edge % 256 = 0),
    -- The codec heavy videos become (glister_domain::VideoCodec): 0 HEVC, the
    -- default, or 1 AV1. The settings say how, never when: videos are
    -- re-encoded only when the user asks.
    video_codec INTEGER NOT NULL DEFAULT 0 CHECK (video_codec IN (0, 1)),
    -- The quality level, 0 (smallest) to 9 (best); 3 is HEVC QP 28.
    video_quality INTEGER NOT NULL DEFAULT 3 CHECK (video_quality BETWEEN 0 AND 9),
    -- The largest short side kept, in pixels; 0 keeps the resolution, the
    -- default. Never upscaled.
    video_max_short_side INTEGER NOT NULL DEFAULT 0 CHECK (video_max_short_side IN (0, 720, 1080, 1440, 2160)),
    -- The SHA-256 of the place index the places were looked up in, NULL
    -- before any: another index clears them all, to be named again from it.
    place_index TEXT,
    -- glister_domain::BackgroundUsage: 0 Innocuous, 1 Balanced, 2 Aggressive.
    background_usage INTEGER NOT NULL DEFAULT 1 CHECK (background_usage IN (0, 1, 2)),
    -- 1 (the default) when exported copies, and the copies sent by e-mail or
    -- opened in another application, carry no GPS position nor place name; 0
    -- when they carry the original's.
    remove_location INTEGER NOT NULL DEFAULT 1 CHECK (remove_location IN (0, 1)),
    -- 1 when exported copies carry no metadata (no location, date, camera,
    -- title, comment nor tags); 0 (the default) when they keep it, the location
    -- as `remove_location` says.
    remove_all_metadata INTEGER NOT NULL DEFAULT 0 CHECK (remove_all_metadata IN (0, 1))
);

-- For the foreign key, when faces are deleted.
CREATE INDEX persons_main_face ON persons (main_face_id) WHERE main_face_id IS NOT NULL;

-- Ids are never reused, so a stale reference to a deleted album (a window
-- that has not seen the deletion yet, an undo) cannot land in a new one.
-- A name is never empty.
CREATE TABLE albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL CHECK (name <> ''),
    -- The search a smart album saves, as the user typed it: its items are what
    -- the search finds each time it is read, and it has no rows in
    -- album_items. NULL for an album assembled by hand.
    search_query TEXT CHECK (search_query <> '')
);

CREATE TABLE album_items (
    album_id INTEGER NOT NULL REFERENCES "albums" (id) ON DELETE CASCADE,
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    PRIMARY KEY (album_id, item_id)
) WITHOUT ROWID;

CREATE INDEX album_items_item ON album_items (item_id);

-- The SHA-256 of a file an import read, on a phone, a camera, a card or in
-- a folder, by the file's URI: the next import from there takes it from
-- here instead of reading the file again (a phone reads at tens of MB/s),
-- as long as the file still has the size and modification time (Unix
-- seconds) it had then. It only says what the file holds: whether the
-- library holds those bytes is checked as for any hash.
CREATE TABLE source_files (
    uri TEXT PRIMARY KEY NOT NULL,
    file_size INTEGER NOT NULL,
    modified_unix INTEGER NOT NULL,
    content_hash BLOB NOT NULL CHECK (length(content_hash) = 32)
) WITHOUT ROWID;

-- Ids are never reused, so a stale reference to a deleted tag (an undo)
-- cannot land on a new one. A tag sits at the top (`parent_id` NULL) or
-- under another, and goes with it. A name is never empty, and unique
-- among the tags beside it (`tags_name`).
CREATE TABLE tags (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_id INTEGER REFERENCES "tags" (id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (name <> '')
);

CREATE TABLE item_tags (
    tag_id INTEGER NOT NULL REFERENCES "tags" (id) ON DELETE CASCADE,
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    PRIMARY KEY (tag_id, item_id)
) WITHOUT ROWID;

-- Each tag Shotwell names (`/Places/Paris`, or `Places`), and each level
-- above one named by its path (`/Places`), with the tag it became in
-- Glister: a later import finds it there even once renamed. `path` is the
-- name as Glister writes it to sidecars, its levels joined by '|'
-- (`Places|Paris`). A tag deleted in Glister leaves `tag_id` NULL: a later
-- import then makes it again, as for a tag new in Shotwell.
CREATE TABLE shotwell_tags (
    name TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    tag_id INTEGER REFERENCES "tags" (id) ON DELETE SET NULL
) WITHOUT ROWID;

CREATE INDEX shotwell_tags_tag ON shotwell_tags (tag_id) WHERE tag_id IS NOT NULL;

-- The tags each item had in Shotwell, by Shotwell's name, as imported. An
-- item whose tags, by path, differ from these had them edited in Glister:
-- its XMP sidecar mirrors them. A later import adds an item only the tags
-- new in Shotwell since. Every membership so far came from Shotwell.
CREATE TABLE shotwell_item_tags (
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    name TEXT NOT NULL REFERENCES shotwell_tags (name),
    PRIMARY KEY (item_id, name)
) WITHOUT ROWID;

CREATE INDEX item_tags_item ON item_tags (item_id);

-- Top-level tags have no parent: 0, which no tag id is, stands for it.
CREATE UNIQUE INDEX tags_name ON tags (COALESCE(parent_id, 0), name);

-- For the foreign key, when a tag is deleted.
CREATE INDEX tags_parent ON tags (parent_id) WHERE parent_id IS NOT NULL;

-- The keywords last written to each item's XMP sidecar from its edited
-- tags: each tag's name in `dc:subject` (`property` 0) and its path, its
-- levels joined by '|', in `lr:hierarchicalSubject` (1). `added` is 1 for
-- a value Glister put there, which it alone takes out again, and 0 for
-- one the sidecar held already, from another program, which stays.
-- `written` is 1 for a value of that last write, and 0 for one Glister
-- claimed (`added` 1) before a write it has not recorded yet: should it
-- stop in between, the next write still knows the value is Glister's.
CREATE TABLE sidecar_keywords (
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    property INTEGER NOT NULL CHECK (property IN (0, 1)),
    value TEXT NOT NULL,
    added INTEGER NOT NULL CHECK (added IN (0, 1)),
    written INTEGER NOT NULL CHECK (written IN (0, 1)),
    PRIMARY KEY (item_id, property, value)
) WITHOUT ROWID;

-- The moves under way: an item's file, with its XMP sidecar if it has
-- one, going from `from_path` to `to_path`, the raw bytes of paths
-- relative to the library root. A row is written durably before the file
-- gets its new name, and deleted once the old name is gone: the rows a
-- crash leaves say which items to settle at the next start. `device` and
-- `inode` identify the file on its disk, and `sidecar_device` and
-- `sidecar_inode` its sidecar, so that what lies at either name is known
-- to be it, or not. No foreign key: a row outlives its item, so that a
-- move begun is always settled.
CREATE TABLE file_moves (
    item_id INTEGER PRIMARY KEY,
    from_path BLOB NOT NULL,
    to_path BLOB NOT NULL CHECK (to_path <> from_path),
    device INTEGER NOT NULL,
    inode INTEGER NOT NULL,
    sidecar_device INTEGER,
    sidecar_inode INTEGER,
    CHECK ((sidecar_device IS NULL) = (sidecar_inode IS NULL))
);

-- The month and day of each dated item out of the Trash, as its camera's
-- clock showed them: capture times are wall-clock seconds, which
-- `unixepoch` reads back as the same calendar date. Queries must repeat
-- this exact expression and filter for SQLite to use it
-- (crate::on_this_day::ON_THIS_DAY_SQL).
CREATE INDEX media_items_month_day
    ON media_items (strftime('%m-%d', captured_local, 'unixepoch'))
    WHERE trashed_at_unix IS NULL AND captured_local IS NOT NULL;

-- The photo's perceptual signature (glister_media::picture_signature): the
-- brightness of a 16 x 16 grid of cells, 256 bytes. Copies of a picture,
-- resized or recompressed, have nearly the same cells (crate::duplicates).
-- A row with a NULL signature is a photo that could not be decoded; a
-- photo without a row has not been looked at yet. A table of its own, so
-- the timeline's reads of media_items stay as small as they were.
CREATE TABLE picture_signatures (
    item_id INTEGER PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE,
    signature BLOB CHECK (signature IS NULL OR length(signature) = 256)
);

-- Items the user chose to keep among their copies, in Duplicates: such an
-- item is offered for keeping first, and never marked for removal.
CREATE TABLE duplicate_keepers (
    item_id INTEGER PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE
);

-- Pairs of items the user said are not copies of each other, the smaller
-- id first: Duplicates never groups them together again.
CREATE TABLE duplicate_dismissals (
    item_a INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    item_b INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    PRIMARY KEY (item_a, item_b),
    CHECK (item_a < item_b)
) WITHOUT ROWID;

-- For the foreign key, when an item is deleted.
CREATE INDEX duplicate_dismissals_b ON duplicate_dismissals (item_b);

-- A file a replacement took the place of ("Replace with…"): an item of
-- its own, `file_id`, in the Trash, which was `item_id`'s file. It goes
-- with the Trash, by hand or 30 days after it came there. Restoring it
-- puts it back as `item_id`'s file, and the file the item had takes its
-- place in the Trash. Once `item_id` is deleted for good, it is an item
-- in the Trash like any other.
CREATE TABLE replaced_files (
    file_id INTEGER PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE,
    item_id INTEGER NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    CHECK (file_id <> item_id)
);

-- For the foreign key, when an item is deleted.
CREATE INDEX replaced_files_item ON replaced_files (item_id);

-- The replacements under way: an item's file changing from `from_path`
-- to `to_path`, the raw bytes of paths relative to the library root, its
-- XMP sidecar following it. For a new file, `temporary_path` is where it
-- was copied before taking its name, and `device` and `inode` identify
-- it; all three are NULL for a file put back from the Trash, which is in
-- place already. `sidecar_device` and `sidecar_inode` identify the
-- sidecar, if the item had one. A row is written durably before any name
-- changes, and deleted in the transaction that points the item at its new
-- file: a row a crash leaves is a replacement to undo at the next start.
-- No foreign key: a row outlives its item, so that it is always undone.
CREATE TABLE file_replacements (
    item_id INTEGER PRIMARY KEY,
    from_path BLOB NOT NULL,
    to_path BLOB NOT NULL CHECK (to_path <> from_path),
    temporary_path BLOB,
    device INTEGER,
    inode INTEGER,
    sidecar_device INTEGER,
    sidecar_inode INTEGER,
    CHECK ((temporary_path IS NULL) = (device IS NULL) AND (device IS NULL) = (inode IS NULL)),
    CHECK ((sidecar_device IS NULL) = (sidecar_inode IS NULL))
);

-- The places items are named after, each once: the place nearest to an
-- item's location in the place index, its first-level region ('' when
-- unknown) and its country; and the three, one per line, folded as search
-- folds what the user types, so that no search folds them again.
CREATE TABLE places (
    id INTEGER PRIMARY KEY CHECK (id > 0),
    name TEXT NOT NULL,
    region TEXT NOT NULL,
    country TEXT NOT NULL,
    folded TEXT NOT NULL,
    UNIQUE (name, region, country)
);

-- The located items not named yet: what naming reads.
CREATE INDEX media_items_unnamed_place ON media_items (id)
    WHERE place_id IS NULL AND latitude IS NOT NULL;

-- Whatever writes a location, the old one's place goes, to be looked up
-- again.
CREATE TRIGGER media_items_place_moved
    AFTER UPDATE OF latitude, longitude ON media_items
    WHEN NEW.latitude IS NOT OLD.latitude OR NEW.longitude IS NOT OLD.longitude
BEGIN
    UPDATE media_items SET place_id = NULL WHERE id = NEW.id;
END;

-- The photos rotated in Glister (bit 32 of `edited`), which are shown as
-- `orientation` says instead of as their file does: found without reading
-- every item. A query uses it only by repeating this condition exactly.
CREATE INDEX media_items_turned ON media_items (id) WHERE edited & 32 <> 0;

-- A photo's theme vector (glister_faces::theme): 384 little-endian f32 of
-- unit length, by `embedder`; NULL when the photo cannot be decoded. Machine
-- state, made again when the file changes or the model does.
CREATE TABLE photo_themes (
    item_id INTEGER PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE,
    embedder TEXT NOT NULL,
    vector BLOB CHECK (vector IS NULL OR length(vector) = 1536)
);

-- For each DCIM folder of a phone, a camera or a card, by a key naming the
-- device and the folder: the modification time (Unix seconds) its files
-- were all imported up to. An import from there leaves the files older
-- than it, less a margin, unread. It only moves forward.
CREATE TABLE device_marks (
    folder_key TEXT PRIMARY KEY NOT NULL,
    modified_unix INTEGER NOT NULL
) WITHOUT ROWID;

-- The only row of each.
INSERT INTO face_index (id) VALUES (1);
INSERT INTO preferences (id) VALUES (1);
"#;

/// Migration 3: tag suggestions on or off (`crate::themes`).
pub(crate) const SCHEMA_V3_SQL: &str = r#"
-- 1 when the user turned tag suggestions on: the photos are then described
-- in the background (photo_themes). 0, the default: none is described, and
-- what was described is kept.
ALTER TABLE preferences ADD COLUMN tag_suggestions INTEGER NOT NULL DEFAULT 0 CHECK (tag_suggestions IN (0, 1));
"#;

/// Migration 4: the library keeps nothing of where an import came from
/// (#119, `crate::import`).
pub(crate) const SCHEMA_V4_SQL: &str = r#"
-- What an import from Shotwell remembered of it, to merge the next one:
-- an import now adds what the library does not hold, once, as Glister's
-- own. The edits kept there as Shotwell's text, for the photos never
-- edited in Glister, go with it: only the importer can convert them.
DROP TABLE shotwell_item_tags;
DROP TABLE shotwell_tags;
DROP TABLE shotwell_events;
DROP TABLE shotwell_items;

-- Bit 4 of `edited` told a capture time set in Glister from one set in
-- Shotwell, for the merge: nothing reads it any more.
UPDATE media_items SET edited = edited & ~16 WHERE edited & 16 <> 0;
"#;

/// Migration 5: a video has themes too, one for each frame looked at, and
/// a vector is kept in a quarter of the space (#120, `crate::themes`).
/// `migrations::themes_in_bytes` then moves `photo_themes` into it.
pub(crate) const SCHEMA_V5_SQL: &str = r#"
-- What an item shows (glister_faces::theme), by `embedder`: one vector for
-- a photo, one for each frame looked at in a video
-- (glister_media::video_frames), in the video's order. A vector is 384
-- signed bytes, its values scaled so that the largest is 127 or -127:
-- only its direction counts. NULL when the file cannot be decoded.
-- Machine state, made again when the file changes or the model does.
CREATE TABLE item_themes (
    item_id INTEGER PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE,
    embedder TEXT NOT NULL,
    vectors BLOB CHECK (vectors IS NULL OR (length(vectors) > 0 AND length(vectors) % 384 = 0))
);
"#;

/// Migration 6: folders for albums in the sidebar (#130, `crate::albums`).
pub(crate) const SCHEMA_V6_SQL: &str = r#"
-- The folder the sidebar shows the album in, by its name: the albums with
-- the same `folder` are the folder, which holds nothing else and is gone
-- with the last of them. NULL for an album at the top.
ALTER TABLE albums ADD COLUMN folder TEXT CHECK (folder <> '');
"#;

/// Migration 7: a place set by hand goes to the sidecar (#132,
/// `crate::locations`, `crate::sidecars`).
pub(crate) const SCHEMA_V7_SQL: &str = r#"
-- The position the item's sidecar was last written with; both NULL when
-- Glister wrote none there.
ALTER TABLE media_items ADD COLUMN sidecar_latitude REAL;
ALTER TABLE media_items ADD COLUMN sidecar_longitude REAL;
"#;

/// Migration 8: tags and places over the grid's thumbnails, each on or
/// off (#134).
pub(crate) const SCHEMA_V8_SQL: &str = r#"
-- 1 when the grid shows each picture's tags over its thumbnail, 0 (the
-- default) for the picture alone; `grid_places`, the same for the name of
-- the place it was taken in.
ALTER TABLE preferences ADD COLUMN grid_tags INTEGER NOT NULL DEFAULT 0 CHECK (grid_tags IN (0, 1));
ALTER TABLE preferences ADD COLUMN grid_places INTEGER NOT NULL DEFAULT 0 CHECK (grid_places IN (0, 1));
"#;

/// Migration 9: how much of the world the map of a picture's place shows.
pub(crate) const SCHEMA_V9_SQL: &str = r#"
-- How many kilometres across the map among a picture's facts shows,
-- around the place: 0 (the default) for the whole world.
ALTER TABLE preferences ADD COLUMN place_map_width_km INTEGER NOT NULL DEFAULT 0 CHECK (place_map_width_km IN (0, 1000, 2000, 3000));
"#;

/// Migration 10: the quality heavy pictures are made at.
pub(crate) const SCHEMA_V10_SQL: &str = r#"
-- The quality the two lossy modes of photo_encoding encode at, on JPEG's
-- scale (JPEG XL takes the same): 70 to 99, 90 in a new library.
ALTER TABLE preferences ADD COLUMN photo_quality INTEGER NOT NULL DEFAULT 90 CHECK (photo_quality BETWEEN 70 AND 99);
"#;

/// Migration 2: the edits made in Glister (`crate::photo_edits`).
pub(crate) const SCHEMA_V2_SQL: &str = r#"
-- A photo's edits made in Glister, in the form Shotwell stores its own
-- (`shotwell_items.transformations`): they replace Shotwell's, which a
-- Shotwell import keeps updating underneath. Empty once reverted: the
-- photo is shown without any edit, Shotwell's included. NULL once undone
-- to none: Shotwell's are shown again. The edits are in the frame of the
-- item's file, and go with it when the file is replaced.
-- `sidecar_transformations`: what its sidecar was last written with.
CREATE TABLE photo_edits (
    item_id INTEGER PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE,
    transformations TEXT,
    sidecar_transformations TEXT
);
"#;
