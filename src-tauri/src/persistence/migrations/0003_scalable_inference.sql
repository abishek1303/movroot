CREATE TABLE analysis_runs_new (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    profile_id TEXT NOT NULL REFERENCES analysis_profiles(id),
    process_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'cancelled', 'stopped', 'interrupted')),
    budget_nanos INTEGER NOT NULL CHECK (budget_nanos IN (
        5000000, 10000000, 20000000, 50000000, 250000000, 1000000000,
        5000000000, 20000000000, 60000000000
    )),
    requested_image_mode TEXT NOT NULL CHECK (requested_image_mode IN ('prepared', 'original')),
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    stop_reason TEXT,
    parent_run_id TEXT REFERENCES analysis_runs(id),
    CHECK ((state = 'running') = (finished_at IS NULL))
) STRICT;

INSERT INTO analysis_runs_new (
    rowid, id, workspace_id, profile_id, process_id, state, budget_nanos,
    requested_image_mode, started_at, finished_at, stop_reason
)
SELECT rowid, id, workspace_id, profile_id, process_id, state, budget_nanos,
       requested_image_mode, started_at, finished_at, stop_reason
FROM analysis_runs;

DROP TABLE analysis_runs;
ALTER TABLE analysis_runs_new RENAME TO analysis_runs;
CREATE INDEX analysis_runs_history ON analysis_runs(workspace_id, started_at, id);
CREATE INDEX analysis_runs_process ON analysis_runs(process_id, state);
CREATE INDEX analysis_runs_recovery ON analysis_runs(id) WHERE state = 'running';
CREATE INDEX analysis_runs_parent ON analysis_runs(parent_run_id) WHERE parent_run_id IS NOT NULL;

ALTER TABLE analysis_run_items
    ADD COLUMN reused_result_id TEXT REFERENCES analysis_results(id) ON DELETE SET NULL;
ALTER TABLE analysis_run_items
    ADD COLUMN completion_source TEXT CHECK (completion_source IN ('provider', 'cache'));
CREATE INDEX analysis_run_items_reused_result ON analysis_run_items(reused_result_id)
    WHERE reused_result_id IS NOT NULL;
CREATE INDEX analysis_run_items_state ON analysis_run_items(run_id, state, ordinal);

UPDATE inference_attempts
SET transport_state = 'interrupted',
    settled_at = CAST(unixepoch('subsec') * 1000 AS INTEGER),
    failure_code = 'legacyPossibleSend'
WHERE transport_state IN ('reserved', 'possibleSend') AND accounting_state = 'outstanding';
