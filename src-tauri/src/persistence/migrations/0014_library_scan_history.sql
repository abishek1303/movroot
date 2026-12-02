CREATE INDEX discovery_run_files_version ON discovery_run_files(file_version_id,scan_id);
UPDATE search_index_stamp SET dirty=1;
