CREATE TABLE library_sources (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    locator TEXT NOT NULL,
    object_key BLOB NOT NULL,
    label TEXT NOT NULL,
    native_name TEXT,
    sync_enabled INTEGER NOT NULL DEFAULT 1 CHECK (sync_enabled IN (0,1)),
    registered_at INTEGER NOT NULL,
    removed_at INTEGER,
    last_sync INTEGER,
    sync_status TEXT CHECK (sync_status IN ('Synced', 'Partial scan', 'Unavailable', 'Needs attention')),
    UNIQUE (workspace_id, object_key)
) STRICT;
CREATE INDEX library_sources_workspace ON library_sources(workspace_id, removed_at, object_key);
CREATE INDEX library_file_order ON files(display_name COLLATE NOCASE, id) WHERE removed_at IS NULL;
CREATE TRIGGER library_search_insert AFTER INSERT ON library_sources
BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER library_search_update AFTER UPDATE OF removed_at ON library_sources
BEGIN UPDATE search_index_stamp SET dirty=1; END;

CREATE TABLE active_workspace (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    locator TEXT NOT NULL,
    opened_at INTEGER NOT NULL,
    analysis_run TEXT,
    previous_analysis TEXT
) STRICT;


CREATE INDEX files_object_lookup ON files(object_key,workspace_id);
CREATE INDEX analysis_reuse_lookup ON analysis_run_items(file_version_id,reused_result_id)
    WHERE completion_source='cache' AND state='succeeded';
DROP VIEW published_file_result_refs;
CREATE VIEW published_file_result_refs AS
SELECT file_version_id, id AS analysis_result_id, profile_id, representation
FROM analysis_results WHERE state = 'published'
UNION ALL
SELECT link.file_version_id, a.id, a.profile_id, a.representation
FROM relocated_analysis_results link
JOIN analysis_results a ON a.id = link.analysis_result_id AND a.state = 'published'
JOIN file_versions original ON original.id = a.file_version_id
JOIN file_versions current ON current.id = link.file_version_id
WHERE original.file_id = current.file_id AND original.source_sha256 = current.source_sha256
  AND original.preparation_suffix = current.preparation_suffix
  AND NOT EXISTS (SELECT 1 FROM analysis_results direct
    WHERE direct.file_version_id = current.id AND direct.state = 'published'
      AND direct.profile_id = a.profile_id AND direct.representation = a.representation)
UNION ALL
SELECT DISTINCT item.file_version_id,a.id,a.profile_id,a.representation
FROM analysis_run_items item
JOIN analysis_results a ON a.id=item.reused_result_id AND a.state='published'
JOIN file_versions original ON original.id=a.file_version_id
JOIN file_versions current ON current.id=item.file_version_id
JOIN files ofile ON ofile.id=original.file_id
JOIN files cfile ON cfile.id=current.file_id
JOIN workspaces ow ON ow.id=ofile.workspace_id
JOIN workspaces cw ON cw.id=cfile.workspace_id
WHERE item.completion_source='cache' AND item.state='succeeded' AND original.id<>current.id
  AND ofile.object_key=cfile.object_key AND original.source_sha256=current.source_sha256
  AND original.preparation_suffix=current.preparation_suffix
  AND NOT EXISTS (SELECT 1 FROM relocated_analysis_results r
    WHERE r.file_version_id=current.id AND r.analysis_result_id=a.id)
  AND (ow.id=cw.id OR (hex(substr(ow.root_key,1,1))='01'  AND substr(ow.root_key,1,17)=substr(cw.root_key,1,17))
    OR (hex(substr(ow.root_key,1,1))='02' AND substr(ow.root_key,1,9)=substr(cw.root_key,1,9)));


CREATE TRIGGER library_cache_reuse_search AFTER INSERT ON analysis_run_items
WHEN NEW.completion_source='cache' AND EXISTS (
    SELECT 1 FROM analysis_results a WHERE a.id=NEW.reused_result_id
        AND a.file_version_id<>NEW.file_version_id
)
BEGIN UPDATE search_index_stamp SET dirty=1; END;

CREATE TABLE workspace_selections (
    workspace_id TEXT PRIMARY KEY REFERENCES workspaces(id),
    object_keys TEXT NOT NULL CHECK (json_valid(object_keys))
) STRICT;
