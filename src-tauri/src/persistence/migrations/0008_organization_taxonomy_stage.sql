DROP VIEW inference_attempt_context;
CREATE TABLE organization_steps_new (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES organization_runs(id),
    kind TEXT NOT NULL CHECK (kind IN ('direct', 'census', 'taxonomy', 'evidence', 'consolidate', 'assign')),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    state TEXT NOT NULL CHECK (state IN ('queued', 'claimed', 'awaitingValidation', 'validated', 'reused', 'failed', 'cancelled', 'skipped', 'interrupted')),
    input_digest BLOB CHECK (length(input_digest) = 32),
    reused_step_id TEXT REFERENCES organization_steps(id),
    receipt TEXT UNIQUE,
    output_json TEXT CHECK (json_valid(output_json) AND length(CAST(output_json AS BLOB)) <= 262144),
    failure_code TEXT,
    UNIQUE (run_id, kind, ordinal)
) STRICT;

INSERT INTO organization_steps_new(rowid, id, run_id, kind, ordinal, state, input_digest, reused_step_id, receipt, output_json, failure_code)
SELECT rowid, id, run_id, kind, ordinal, state, input_digest, reused_step_id, receipt, output_json, failure_code FROM organization_steps;
DROP TABLE organization_steps;
ALTER TABLE organization_steps_new RENAME TO organization_steps;

CREATE VIEW inference_attempt_context AS
SELECT a.id AS attempt_id, r.process_id, i.state AS owner_state, r.state AS run_state
FROM inference_attempts a JOIN analysis_run_items i ON i.id = a.run_item_id
JOIN analysis_runs r ON r.id = i.run_id
UNION ALL
SELECT a.id, r.process_id, s.state, r.state
FROM inference_attempts a JOIN organization_steps s ON s.id = a.organization_step_id
JOIN organization_runs r ON r.id = s.run_id;
