CREATE TABLE organization_runs (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    scan_id INTEGER NOT NULL REFERENCES discovery_runs(id),
    process_id TEXT NOT NULL,
    parent_run_id TEXT REFERENCES organization_runs(id),
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'partial', 'failed', 'cancelled', 'interrupted')),
    budget_nanos INTEGER NOT NULL CHECK (budget_nanos > 0),
    manifest_json TEXT NOT NULL CHECK (json_valid(manifest_json)),
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    stop_reason TEXT,
    CHECK ((state = 'running') = (finished_at IS NULL))
) STRICT;
CREATE INDEX organization_runs_workspace ON organization_runs(workspace_id, started_at, id);
CREATE TABLE organization_steps (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES organization_runs(id),
    kind TEXT NOT NULL CHECK (kind IN ('direct', 'census', 'evidence', 'consolidate', 'assign')),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    state TEXT NOT NULL CHECK (state IN ('queued', 'claimed', 'awaitingValidation', 'validated', 'reused', 'failed', 'cancelled', 'skipped', 'interrupted')),
    input_digest BLOB CHECK (length(input_digest) = 32),
    reused_step_id TEXT REFERENCES organization_steps(id),
    receipt TEXT UNIQUE,
    output_json TEXT CHECK (json_valid(output_json) AND length(CAST(output_json AS BLOB)) <= 262144),
    failure_code TEXT,
    UNIQUE (run_id, kind, ordinal)
) STRICT;

CREATE TABLE inference_attempts_new (
    id TEXT PRIMARY KEY,
    run_item_id TEXT REFERENCES analysis_run_items(id),
    organization_step_id TEXT REFERENCES organization_steps(id),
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
    CHECK ((run_item_id IS NULL) <> (organization_step_id IS NULL)),
    UNIQUE (run_item_id, attempt_no),
    UNIQUE (organization_step_id, attempt_no)
) STRICT;
INSERT INTO inference_attempts_new(rowid, id, run_item_id, attempt_no, transport_state, accounting_state, reserve_nanos, input_tokens, output_tokens, cached_input_tokens, reasoning_tokens, estimated_nanos, upper_estimate, pricing_revision, reserved_at, dispatched_at, settled_at, failure_code, organization_step_id)
SELECT rowid, id, run_item_id, attempt_no, transport_state, accounting_state, reserve_nanos, input_tokens, output_tokens, cached_input_tokens, reasoning_tokens, estimated_nanos, upper_estimate, pricing_revision, reserved_at, dispatched_at, settled_at, failure_code, NULL FROM inference_attempts;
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
JOIN organization_runs r ON r.id = s.run_id;

CREATE TABLE organization_members (
    run_id TEXT NOT NULL REFERENCES organization_runs(id),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    alias TEXT NOT NULL,
    file_id TEXT NOT NULL REFERENCES files(id),
    file_version_id TEXT NOT NULL REFERENCES file_versions(id),
    display_name TEXT NOT NULL,
    source_sha256 BLOB CHECK (length(source_sha256) = 32),
    projection_sha256 BLOB CHECK (length(projection_sha256) = 32),
    analysis_result_id TEXT REFERENCES analysis_results(id) ON DELETE SET NULL,
    result_id_at_capture TEXT,
    analysis_profile_id TEXT REFERENCES analysis_profiles(id),
    representation TEXT CHECK (representation IN ('standard', 'preparedImage', 'originalImage')),
    disposition TEXT NOT NULL CHECK (disposition IN ('eligible', 'held', 'inherited')),
    hold_reason TEXT,
    PRIMARY KEY (run_id, ordinal),
    UNIQUE (run_id, alias),
    UNIQUE (run_id, file_version_id)
) STRICT;

CREATE TABLE organization_plans (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL UNIQUE REFERENCES organization_runs(id),
    edit_revision INTEGER NOT NULL DEFAULT 0 CHECK (edit_revision >= 0),
    completeness TEXT NOT NULL CHECK (completeness IN ('complete', 'partial')),
    created_at INTEGER NOT NULL,
    approved_at INTEGER,
    approval_sha256 BLOB CHECK (length(approval_sha256) = 32),
    approval_json TEXT CHECK (json_valid(approval_json) AND length(CAST(approval_json AS BLOB)) <= 8388608),
    validation_id TEXT REFERENCES organization_validations(id),
    UNIQUE (id, run_id),
    CHECK ((approved_at IS NULL) = (approval_sha256 IS NULL)),
    CHECK ((approved_at IS NULL) = (approval_json IS NULL)),
    CHECK ((approved_at IS NULL) = (validation_id IS NULL))
) STRICT;

CREATE TABLE organization_folders (
    plan_id TEXT NOT NULL REFERENCES organization_plans(id),
    id TEXT NOT NULL,
    parent_id TEXT,
    segment TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('create', 'existing')),
    origin TEXT NOT NULL CHECK (origin IN ('model', 'base', 'user')),
    model_json TEXT CHECK (json_valid(model_json) AND length(CAST(model_json AS BLOB)) <= 4096),
    directory_identity BLOB,
    PRIMARY KEY (plan_id, id),
    FOREIGN KEY (plan_id, parent_id) REFERENCES organization_folders(plan_id, id),
    CHECK (parent_id IS NULL OR parent_id <> id)
) STRICT;
CREATE INDEX organization_folders_children ON organization_folders(plan_id, parent_id);

CREATE TABLE organization_items (
    plan_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    member_ordinal INTEGER NOT NULL,
    step_id TEXT REFERENCES organization_steps(id),
    disposition TEXT NOT NULL CHECK (disposition IN ('place', 'keep', 'review', 'reasoningIncomplete', 'inherited', 'held')),
    reason TEXT,
    target_folder_id TEXT,
    suggested_stem TEXT,
    edited_folder_id TEXT,
    destination_edited INTEGER NOT NULL DEFAULT 0 CHECK (destination_edited IN (0, 1)),
    edited_stem TEXT,
    use_stem INTEGER NOT NULL DEFAULT 0 CHECK (use_stem IN (0, 1)),
    decision TEXT NOT NULL DEFAULT 'pending' CHECK (decision IN ('pending', 'accepted', 'rejected')),
    edited_at INTEGER,
    PRIMARY KEY (plan_id, member_ordinal),
    FOREIGN KEY (plan_id, run_id) REFERENCES organization_plans(id, run_id),
    FOREIGN KEY (run_id, member_ordinal) REFERENCES organization_members(run_id, ordinal),
    FOREIGN KEY (plan_id, target_folder_id) REFERENCES organization_folders(plan_id, id),
    FOREIGN KEY (plan_id, edited_folder_id) REFERENCES organization_folders(plan_id, id)
) STRICT;

CREATE TABLE organization_validations (
    id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL REFERENCES organization_plans(id),
    edit_revision INTEGER NOT NULL CHECK (edit_revision >= 0),
    schema_version INTEGER NOT NULL CHECK (schema_version > 0),
    observed_at INTEGER NOT NULL,
    facts_sha256 BLOB NOT NULL CHECK (length(facts_sha256) = 32),
    status TEXT NOT NULL CHECK (status IN ('clear', 'blocked', 'stale')),
    facts_json TEXT NOT NULL CHECK (json_valid(facts_json) AND length(CAST(facts_json AS BLOB)) <= 8388608)
) STRICT;
CREATE INDEX organization_validations_plan ON organization_validations(plan_id, edit_revision, observed_at DESC);

ALTER TABLE organization_runs ADD COLUMN base_plan_id TEXT REFERENCES organization_plans(id);
