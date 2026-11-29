CREATE TABLE discovery_runs (
    id INTEGER PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    started_at INTEGER NOT NULL,
    finished_at INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('complete', 'partial', 'truncated')),
    examined INTEGER NOT NULL CHECK (examined >= 0),
    unavailable INTEGER NOT NULL CHECK (unavailable >= 0),
    file_count INTEGER NOT NULL CHECK (file_count >= 0)
) STRICT;
CREATE INDEX discovery_runs_workspace ON discovery_runs(workspace_id, id DESC);

CREATE TABLE discovery_run_files (
    id INTEGER PRIMARY KEY,
    scan_id INTEGER NOT NULL REFERENCES discovery_runs(id),
    file_version_id TEXT NOT NULL REFERENCES file_versions(id),
    display_name TEXT NOT NULL,
    size_bytes INTEGER CHECK (size_bytes >= 0),
    UNIQUE (scan_id, file_version_id)
) STRICT;
CREATE INDEX discovery_run_files_scan ON discovery_run_files(scan_id, id DESC);

ALTER TABLE analysis_run_items ADD COLUMN display_name TEXT;
