ALTER TABLE organization_items ADD COLUMN explicit_operation INTEGER NOT NULL DEFAULT 0 CHECK (explicit_operation IN (0, 1));
