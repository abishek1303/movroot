DROP VIEW inference_attempt_context;

CREATE TABLE inference_attempts_new (
    id TEXT PRIMARY KEY,
    run_item_id TEXT REFERENCES analysis_run_items(id),
    organization_step_id TEXT REFERENCES organization_steps(id),
    search_process_id TEXT,
    attempt_no INTEGER NOT NULL CHECK (attempt_no > 0),
    transport_state TEXT NOT NULL CHECK (transport_state IN ('reserved', 'possibleSend', 'reply', 'failed', 'notSent', 'interrupted')),
    accounting_state TEXT NOT NULL CHECK (accounting_state IN ('outstanding', 'reconciled', 'released')),
    reserve_nanos INTEGER NOT NULL CHECK (reserve_nanos > 0),
    input_tokens INTEGER CHECK (input_tokens >= 0),
    output_tokens INTEGER CHECK (output_tokens >= 0),
    cached_input_tokens INTEGER CHECK (input_tokens IS NOT NULL AND cached_input_tokens BETWEEN 0 AND input_tokens OR cached_input_tokens IS NULL),
    reasoning_tokens INTEGER CHECK (output_tokens IS NOT NULL AND reasoning_tokens BETWEEN 0 AND output_tokens OR reasoning_tokens IS NULL),
    estimated_nanos INTEGER CHECK (estimated_nanos >= 0),
    upper_estimate INTEGER NOT NULL DEFAULT 0 CHECK (upper_estimate IN (0, 1)),
    pricing_revision TEXT NOT NULL,
    reserved_at INTEGER NOT NULL,
    dispatched_at INTEGER,
    settled_at INTEGER,
    failure_code TEXT CHECK (length(failure_code) <= 64),
    CHECK ((accounting_state = 'reconciled') = (estimated_nanos IS NOT NULL)),
    CHECK (accounting_state <> 'released' OR transport_state = 'notSent'),
    CHECK (accounting_state <> 'reconciled' OR (input_tokens IS NOT NULL AND output_tokens IS NOT NULL)),
    CHECK ((run_item_id IS NOT NULL) + (organization_step_id IS NOT NULL) + (search_process_id IS NOT NULL) = 1),
    UNIQUE (run_item_id, attempt_no),
    UNIQUE (organization_step_id, attempt_no)
) STRICT;
INSERT INTO inference_attempts_new(rowid, id, run_item_id, attempt_no, transport_state, accounting_state, reserve_nanos, input_tokens, output_tokens, cached_input_tokens, reasoning_tokens, estimated_nanos, upper_estimate, pricing_revision, reserved_at, dispatched_at, settled_at, failure_code, organization_step_id)
SELECT rowid, id, run_item_id, attempt_no, transport_state, accounting_state, reserve_nanos, input_tokens, output_tokens, cached_input_tokens, reasoning_tokens, estimated_nanos, upper_estimate, pricing_revision, reserved_at, dispatched_at, settled_at, failure_code, organization_step_id FROM inference_attempts;
DROP TABLE inference_attempts;
ALTER TABLE inference_attempts_new RENAME TO inference_attempts;
CREATE INDEX inference_attempts_outstanding ON inference_attempts(id, reserve_nanos)
    WHERE accounting_state = 'outstanding';

CREATE VIEW inference_attempt_context AS
SELECT a.id AS attempt_id, r.process_id, i.state AS owner_state, r.state AS run_state
FROM inference_attempts a JOIN analysis_run_items i ON i.id = a.run_item_id
JOIN analysis_runs r ON r.id = i.run_id
UNION ALL
SELECT a.id, r.process_id, s.state, r.state
FROM inference_attempts a JOIN organization_steps s ON s.id = a.organization_step_id
JOIN organization_runs r ON r.id = s.run_id
UNION ALL
SELECT id, search_process_id,
       CASE WHEN transport_state IN ('reserved','possibleSend') THEN 'claimed' ELSE 'finished' END,
       CASE WHEN transport_state IN ('reserved','possibleSend') THEN 'running' ELSE 'completed' END
FROM inference_attempts WHERE search_process_id IS NOT NULL;


-- The catalog remains authoritative. Rebuild only after a committed input change.
CREATE TABLE search_index_stamp (dirty INTEGER NOT NULL CHECK (dirty IN (0,1))) STRICT;
INSERT INTO search_index_stamp VALUES (1);
CREATE VIRTUAL TABLE search_catalog USING fts5(
    file_id UNINDEXED, workspace_id UNINDEXED, name, location, evidence,
    tokenize = 'porter unicode61'
);
CREATE INDEX organization_members_search ON organization_members(file_id, file_version_id);
CREATE TRIGGER search_dirty_files_insert AFTER INSERT ON files
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_files_update AFTER UPDATE OF display_name,parent_path_json,removed_at ON files
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_files_delete AFTER DELETE ON files
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_file_versions_insert AFTER INSERT ON file_versions
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_file_versions_update AFTER UPDATE OF superseded_at,source_sha256 ON file_versions
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_file_versions_delete AFTER DELETE ON file_versions
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_analysis_results_insert AFTER INSERT ON analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_analysis_results_update AFTER UPDATE ON analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_analysis_results_delete AFTER DELETE ON analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_relocated_analysis_results_insert AFTER INSERT ON relocated_analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_relocated_analysis_results_delete AFTER DELETE ON relocated_analysis_results
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_organization_items_update AFTER UPDATE OF decision ON organization_items
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_organization_items_insert AFTER INSERT ON organization_items
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
CREATE TRIGGER search_dirty_organization_items_delete AFTER DELETE ON organization_items
WHEN (SELECT dirty FROM search_index_stamp)=0 BEGIN UPDATE search_index_stamp SET dirty=1; END;
