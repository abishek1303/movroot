DROP VIEW inference_attempt_context;

CREATE TABLE analysis_runs_new (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    profile_id TEXT NOT NULL REFERENCES analysis_profiles(id),
    process_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'cancelled', 'stopped', 'interrupted')),
    budget_nanos INTEGER NOT NULL CHECK (budget_nanos >= 0),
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

CREATE TABLE release_preferences (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    spending_limit INTEGER NOT NULL CHECK (spending_limit >= 0)
) STRICT;
INSERT INTO release_preferences VALUES (1, 0);
