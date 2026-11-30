CREATE INDEX filesystem_created_directory_path ON filesystem_steps(run_id, to_path_json)
    WHERE kind = 'mkdir' AND state = 'done';
