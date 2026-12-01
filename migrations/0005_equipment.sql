CREATE TABLE equipment_photos (
    sha256 TEXT PRIMARY KEY NOT NULL,
    bytes BLOB NOT NULL
) STRICT;

CREATE TABLE equipment (
    id TEXT PRIMARY KEY NOT NULL,
    details TEXT NOT NULL CHECK (json_valid(details)),
    revision INTEGER NOT NULL CHECK (revision > 0),
    photo_sha256 TEXT REFERENCES equipment_photos(sha256),
    catalog_owned INTEGER NOT NULL DEFAULT 0 CHECK (catalog_owned IN (0, 1)),
    catalog_archived INTEGER NOT NULL DEFAULT 0 CHECK (catalog_archived IN (0, 1)),
    CHECK (catalog_archived <= catalog_owned)
) STRICT;

CREATE INDEX equipment_catalog_active ON equipment (id)
    WHERE catalog_owned = 1 AND catalog_archived = 0;
CREATE TABLE equipment_tasks (
    equipment_id TEXT NOT NULL REFERENCES equipment(id),
    item_id TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    PRIMARY KEY (equipment_id, item_id)
) WITHOUT ROWID, STRICT;

-- Task deletion needs to locate associated equipment without scanning it.
CREATE INDEX equipment_tasks_item ON equipment_tasks (item_id);
