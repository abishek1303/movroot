CREATE VIEW published_file_result_refs AS
SELECT file_version_id, id AS analysis_result_id, profile_id, representation
FROM analysis_results WHERE state = 'published'
UNION ALL
SELECT link.file_version_id, a.id, a.profile_id, a.representation
FROM relocated_analysis_results link
JOIN analysis_results a ON a.id = link.analysis_result_id AND a.state = 'published'
JOIN file_versions original ON original.id = a.file_version_id
JOIN file_versions current ON current.id = link.file_version_id
WHERE original.file_id = current.file_id AND original.source_sha256 = current.source_sha256
  AND original.preparation_suffix = current.preparation_suffix
  AND NOT EXISTS (SELECT 1 FROM analysis_results direct
    WHERE direct.file_version_id = current.id AND direct.state = 'published'
      AND direct.profile_id = a.profile_id AND direct.representation = a.representation);
