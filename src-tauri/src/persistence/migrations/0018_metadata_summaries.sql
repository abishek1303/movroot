-- Keep metadata summaries distinct from content evidence and cache entries.
CREATE TABLE analysis_results_new (
    id TEXT PRIMARY KEY,
    file_version_id TEXT NOT NULL REFERENCES file_versions(id),
    profile_id TEXT NOT NULL REFERENCES analysis_profiles(id),
    representation TEXT NOT NULL CHECK (representation IN ('standard', 'preparedImage', 'originalImage', 'metadata')),
    source_attempt_id TEXT NOT NULL UNIQUE REFERENCES inference_attempts(id),
    state TEXT NOT NULL CHECK (state IN ('staged', 'published')),
    format TEXT NOT NULL CHECK (format IN ('png', 'jpeg', 'text', 'markdown', 'json', 'csv', 'pdf')),
    coverage_json TEXT NOT NULL CHECK (json_valid(coverage_json) AND length(CAST(coverage_json AS BLOB)) <= 4096),
    semantic_json TEXT NOT NULL CHECK (json_valid(semantic_json) AND length(CAST(semantic_json AS BLOB)) <= 262144),
    created_at INTEGER NOT NULL,
    published_at INTEGER,
    CHECK ((state = 'published') = (published_at IS NOT NULL))
) STRICT;

INSERT INTO analysis_results_new SELECT * FROM analysis_results;

DROP TABLE analysis_results;
PRAGMA legacy_alter_table = ON;
ALTER TABLE analysis_results_new RENAME TO analysis_results;
PRAGMA legacy_alter_table = OFF;
CREATE INDEX analysis_results_version ON analysis_results(file_version_id, profile_id, representation);

CREATE TRIGGER search_dirty_analysis_results_insert AFTER INSERT ON analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_analysis_results_update AFTER UPDATE ON analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_analysis_results_delete AFTER DELETE ON analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;

CREATE TABLE analysis_run_items_new (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES analysis_runs(id),
    file_version_id TEXT NOT NULL REFERENCES file_versions(id),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    representation TEXT NOT NULL CHECK (representation IN ('standard', 'preparedImage', 'originalImage', 'metadata')),
    state TEXT NOT NULL CHECK (state IN ('queued', 'claimed', 'awaitingValidation', 'succeeded', 'failed', 'cancelled', 'skipped', 'interrupted')),
    failure_code TEXT CHECK (length(failure_code) <= 64),
    display_name TEXT,
    reused_result_id TEXT REFERENCES analysis_results(id) ON DELETE SET NULL,
    completion_source TEXT CHECK (completion_source IN ('provider', 'cache')),
    UNIQUE (run_id, ordinal),
    UNIQUE (run_id, file_version_id)
) STRICT;

INSERT INTO analysis_run_items_new SELECT * FROM analysis_run_items;
DROP TABLE analysis_run_items;
PRAGMA legacy_alter_table = ON;
ALTER TABLE analysis_run_items_new RENAME TO analysis_run_items;
PRAGMA legacy_alter_table = OFF;

CREATE INDEX analysis_run_items_version ON analysis_run_items(file_version_id);
CREATE INDEX analysis_run_items_reused_result ON analysis_run_items(reused_result_id)
    WHERE reused_result_id IS NOT NULL;
CREATE INDEX analysis_run_items_state ON analysis_run_items(run_id, state, ordinal);
CREATE INDEX analysis_reuse_lookup ON analysis_run_items(file_version_id, reused_result_id)
    WHERE completion_source='cache' AND state='succeeded';

DROP VIEW published_file_result_refs;
CREATE VIEW published_file_result_refs AS
SELECT file_version_id, id AS analysis_result_id, profile_id, representation
FROM analysis_results WHERE state = 'published' AND representation <> 'metadata'
UNION ALL
SELECT link.file_version_id, a.id, a.profile_id, a.representation
FROM relocated_analysis_results link
JOIN analysis_results a ON a.id = link.analysis_result_id AND a.state = 'published' AND a.representation <> 'metadata'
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
JOIN analysis_results a ON a.id=item.reused_result_id AND a.state='published' AND a.representation <> 'metadata'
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
