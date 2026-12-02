CREATE TABLE equipment_products (
    id TEXT PRIMARY KEY NOT NULL,
    definition TEXT NOT NULL CHECK (json_valid(definition)),
    photo_sha256 TEXT REFERENCES equipment_photos(sha256)
) STRICT;

ALTER TABLE equipment ADD COLUMN product_id TEXT REFERENCES equipment_products(id)
    CHECK (product_id IS NULL OR catalog_owned = 1);

ALTER TABLE equipment ADD COLUMN product_overrides TEXT
    CHECK (product_overrides IS NULL OR (product_id IS NOT NULL AND json_valid(product_overrides)));

CREATE INDEX equipment_product ON equipment (product_id) WHERE product_id IS NOT NULL;
