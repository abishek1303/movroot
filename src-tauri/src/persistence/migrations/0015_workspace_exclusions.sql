CREATE TABLE workspace_exclusions (
    workspace_id TEXT NOT NULL REFERENCES workspaces(id),
    kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'proposalFile')),
    resource_key BLOB NOT NULL CHECK (length(resource_key) > 0),
    PRIMARY KEY (workspace_id, kind, resource_key)
) STRICT;
