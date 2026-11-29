CREATE TABLE workspaces (
    id TEXT PRIMARY KEY,
    root_key BLOB NOT NULL UNIQUE,
    label TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_opened_at INTEGER NOT NULL,
    last_scan_at INTEGER,
    last_scan_status TEXT CHECK (last_scan_status IN ('complete', 'partial', 'truncated'))
) STRICT;

CREATE TABLE files (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    object_key BLOB NOT NULL,
    name_key BLOB NOT NULL,
    display_name TEXT NOT NULL,
    extension TEXT,
    size_bytes INTEGER CHECK (size_bytes >= 0),
    last_seen_at INTEGER NOT NULL,
    removed_at INTEGER,
    UNIQUE (workspace_id, object_key)
) STRICT;
CREATE UNIQUE INDEX files_live_name ON files(workspace_id, name_key) WHERE removed_at IS NULL;
CREATE INDEX files_live_listing ON files(workspace_id, display_name, id) WHERE removed_at IS NULL;

CREATE TABLE file_versions (
    id TEXT PRIMARY KEY,
    file_id TEXT NOT NULL REFERENCES files(id),
    revision INTEGER NOT NULL CHECK (revision > 0),
    stat_stamp BLOB NOT NULL,
    preparation_suffix TEXT NOT NULL,
    source_sha256 BLOB CHECK (length(source_sha256) = 32),
    observed_at INTEGER NOT NULL,
    superseded_at INTEGER,
    UNIQUE (file_id, revision)
) STRICT;
CREATE UNIQUE INDEX file_versions_current ON file_versions(file_id) WHERE superseded_at IS NULL;

CREATE TABLE analysis_profiles (
    id TEXT PRIMARY KEY,
    provider_key TEXT NOT NULL,
    model_key TEXT NOT NULL,
    semantic_schema TEXT NOT NULL,
    pipeline_revision INTEGER NOT NULL CHECK (pipeline_revision > 0),
    UNIQUE (provider_key, model_key, semantic_schema, pipeline_revision)
) STRICT;

CREATE TABLE analysis_runs (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    profile_id TEXT NOT NULL REFERENCES analysis_profiles(id),
    process_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'completed', 'cancelled', 'stopped', 'interrupted')),
    budget_nanos INTEGER NOT NULL CHECK (budget_nanos IN (5000000, 10000000, 20000000, 50000000)),
    requested_image_mode TEXT NOT NULL CHECK (requested_image_mode IN ('prepared', 'original')),
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    stop_reason TEXT,
    CHECK ((state = 'running') = (finished_at IS NULL))
) STRICT;
CREATE INDEX analysis_runs_history ON analysis_runs(workspace_id, started_at, id);
CREATE INDEX analysis_runs_process ON analysis_runs(process_id, state);
CREATE INDEX analysis_runs_recovery ON analysis_runs(id) WHERE state = 'running';

CREATE TABLE analysis_run_items (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES analysis_runs(id),
    file_version_id TEXT NOT NULL REFERENCES file_versions(id),
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    representation TEXT NOT NULL CHECK (representation IN ('standard', 'preparedImage', 'originalImage')),
    state TEXT NOT NULL CHECK (state IN ('queued', 'claimed', 'awaitingValidation', 'succeeded', 'failed', 'cancelled', 'skipped', 'interrupted')),
    failure_code TEXT CHECK (length(failure_code) <= 64),
    UNIQUE (run_id, ordinal),
    UNIQUE (run_id, file_version_id)
) STRICT;
CREATE INDEX analysis_run_items_version ON analysis_run_items(file_version_id);

CREATE TABLE inference_attempts (
    id TEXT PRIMARY KEY,
    run_item_id TEXT NOT NULL REFERENCES analysis_run_items(id),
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
    UNIQUE (run_item_id, attempt_no)
) STRICT;
CREATE INDEX inference_attempts_outstanding ON inference_attempts(id, reserve_nanos) WHERE accounting_state = 'outstanding';

CREATE TABLE analysis_results (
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
    CHECK ((state = 'published') = (published_at IS NOT NULL)),
    UNIQUE (file_version_id, profile_id, representation)
) STRICT;
