CREATE TABLE filesystem_runs (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL UNIQUE,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    plan_id TEXT NOT NULL REFERENCES organization_plans(id),
    approval_sha256 BLOB NOT NULL CHECK (length(approval_sha256) = 32),
    edit_revision INTEGER NOT NULL CHECK (edit_revision >= 0),
    validation_id TEXT NOT NULL REFERENCES organization_validations(id),
    kind TEXT NOT NULL CHECK (kind IN ('apply', 'undo')),
    apply_run_id TEXT REFERENCES filesystem_runs(id),
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'partial', 'failed', 'cancelled', 'interrupted')),
    process_id TEXT NOT NULL,
    policy_version INTEGER NOT NULL CHECK (policy_version = 1),
    authorization_sha256 BLOB NOT NULL CHECK (length(authorization_sha256) = 32),
    origin_scope_id TEXT NOT NULL,
    origin_listing_generation TEXT NOT NULL,
    authorized_at INTEGER NOT NULL,
    finished_at INTEGER,
    stop_reason TEXT,
    CHECK ((kind = 'undo') = (apply_run_id IS NOT NULL)),
    CHECK ((state = 'running') = (finished_at IS NULL))
) STRICT;
CREATE UNIQUE INDEX filesystem_apply_once ON filesystem_runs(plan_id) WHERE kind = 'apply';
CREATE UNIQUE INDEX filesystem_workspace_running ON filesystem_runs(workspace_id) WHERE state = 'running';
CREATE INDEX filesystem_workspace_history ON filesystem_runs(workspace_id, authorized_at DESC);

CREATE TABLE filesystem_steps (
    id INTEGER PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES filesystem_runs(id),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('mkdir', 'move')),
    folder_id TEXT,
    parent_step_id INTEGER REFERENCES filesystem_steps(id),
    file_id TEXT REFERENCES files(id),
    source_version_id TEXT REFERENCES file_versions(id),
    source_object_key BLOB,
    source_stamp BLOB,
    source_sha256 BLOB CHECK (length(source_sha256) = 32),
    from_path_json TEXT CHECK (json_valid(from_path_json) AND json_type(from_path_json) = 'array' AND length(from_path_json) <= 2048),
    to_path_json TEXT NOT NULL CHECK (json_valid(to_path_json) AND json_type(to_path_json) = 'array' AND length(to_path_json) <= 2048),
    from_parents_json TEXT CHECK (json_valid(from_parents_json) AND json_type(from_parents_json) = 'array' AND length(from_parents_json) <= 4096),
    to_parents_json TEXT CHECK (json_valid(to_parents_json) AND json_type(to_parents_json) = 'array' AND length(to_parents_json) <= 4096),
    inverse_of_step_id INTEGER REFERENCES filesystem_steps(id),
    previous_apply_step_id INTEGER REFERENCES filesystem_steps(id),
    state TEXT NOT NULL CHECK (state IN ('queued', 'intent', 'done', 'failed', 'skipped', 'needsReview', 'closedUnresolved')),
    attempted_at INTEGER,
    settled_at INTEGER,
    error_code TEXT,
    observed_from_json TEXT CHECK (json_valid(observed_from_json) AND length(observed_from_json) <= 4096),
    observed_to_json TEXT CHECK (json_valid(observed_to_json) AND length(observed_to_json) <= 4096),
    observed_at INTEGER,
    evidence_origin TEXT CHECK (evidence_origin IN ('live', 'recovered')),
    result_version_id TEXT REFERENCES file_versions(id),
    created_directory_key BLOB,
    verification TEXT NOT NULL DEFAULT 'unverified' CHECK (verification IN ('unverified', 'verified', 'changed', 'uncertain')),
    resolution_at INTEGER,
    resolution_reason TEXT,
    UNIQUE (run_id, ordinal),
    CHECK ((kind = 'move') = (file_id IS NOT NULL)),
    CHECK ((kind = 'move') = (source_version_id IS NOT NULL)),
    CHECK ((kind = 'move') = (source_object_key IS NOT NULL)),
    CHECK ((kind = 'move') = (source_stamp IS NOT NULL)),
    CHECK ((kind = 'move') = (source_sha256 IS NOT NULL)),
    CHECK ((kind = 'move') = (from_path_json IS NOT NULL)),
    CHECK ((kind = 'mkdir') = (folder_id IS NOT NULL)),
    CHECK (kind = 'move' OR inverse_of_step_id IS NULL)
) STRICT;
CREATE UNIQUE INDEX filesystem_inverse_once ON filesystem_steps(inverse_of_step_id)
    WHERE inverse_of_step_id IS NOT NULL AND state = 'done';
CREATE INDEX filesystem_steps_file ON filesystem_steps(file_id, id DESC);
CREATE INDEX filesystem_pending ON filesystem_steps(run_id, ordinal)
    WHERE state IN ('intent', 'needsReview');

CREATE TABLE filesystem_file_heads (
    file_id TEXT PRIMARY KEY REFERENCES files(id),
    apply_step_id INTEGER NOT NULL REFERENCES filesystem_steps(id),
    expected_version_id TEXT NOT NULL REFERENCES file_versions(id)
) STRICT;

CREATE TABLE relocated_analysis_results (
    file_version_id TEXT NOT NULL REFERENCES file_versions(id),
    analysis_result_id TEXT NOT NULL REFERENCES analysis_results(id) ON DELETE CASCADE,
    filesystem_step_id INTEGER NOT NULL REFERENCES filesystem_steps(id),
    PRIMARY KEY (file_version_id, analysis_result_id)
) STRICT;
CREATE INDEX relocated_results_origin ON relocated_analysis_results(analysis_result_id);

ALTER TABLE files ADD COLUMN parent_key BLOB NOT NULL DEFAULT X'';
ALTER TABLE files ADD COLUMN parent_path_json TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(parent_path_json) AND json_type(parent_path_json) = 'array');
ALTER TABLE files ADD COLUMN parent_proofs_json TEXT NOT NULL DEFAULT '[]'
    CHECK (json_valid(parent_proofs_json) AND json_type(parent_proofs_json) = 'array');
DROP INDEX files_live_name;
CREATE UNIQUE INDEX files_live_name ON files(workspace_id, parent_key, name_key) WHERE removed_at IS NULL;
ALTER TABLE discovery_run_files ADD COLUMN location_json TEXT CHECK (json_valid(location_json));
ALTER TABLE organization_members ADD COLUMN location_json TEXT CHECK (json_valid(location_json));
