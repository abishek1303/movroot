-- Keep prior results and their receipts while allowing an explicitly refreshed result.
ALTER TABLE analysis_runs ADD COLUMN fresh_scan INTEGER NOT NULL DEFAULT 0 CHECK (fresh_scan IN (0,1));

CREATE TABLE analysis_results_new (
    id TEXT PRIMARY KEY,
    file_version_id TEXT NOT NULL REFERENCES file_versions(id),
    profile_id TEXT NOT NULL REFERENCES analysis_profiles(id),
    representation TEXT NOT NULL CHECK (representation IN ('standard', 'preparedImage', 'originalImage')),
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
