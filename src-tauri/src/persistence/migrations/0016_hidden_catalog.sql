-- Keep past scans, analyses and operation records. Active files can be restored
-- by a later discovery if they become visible again.
UPDATE files AS f
SET removed_at = unixepoch() * 1000
WHERE f.removed_at IS NULL AND (
    substr(f.display_name, 1, 1) = '.'
    OR lower(f.display_name) IN ('thumbs.db', 'ehthumbs.db', 'desktop.ini')
    OR EXISTS (
        SELECT 1 FROM json_each(f.parent_path_json) p
        WHERE substr(p.value, 1, 1) = '.'
            OR lower(p.value) IN ('node_modules', '__pycache__', '$recycle.bin', 'system volume information')
    )
    OR (
        EXISTS (
            SELECT 1 FROM library_sources s
            WHERE s.workspace_id = f.workspace_id AND s.removed_at IS NULL
                AND (length(s.object_key) = 0 OR s.object_key = f.object_key)
                AND instr('/' || replace(s.locator, char(92), '/'), '/.') > 0
        )
        AND NOT EXISTS (
            SELECT 1 FROM library_sources s
            WHERE s.workspace_id = f.workspace_id AND s.removed_at IS NULL
                AND (length(s.object_key) = 0 OR s.object_key = f.object_key)
                AND instr('/' || replace(s.locator, char(92), '/'), '/.') = 0
        )
    )
);
