use super::{Result, Store, now};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

#[derive(Default)]
pub(crate) struct Exclusions {
    pub files: std::collections::HashSet<Vec<u8>>,
    pub folders: std::collections::HashSet<Vec<u8>>,
    pub proposal_files: std::collections::HashSet<Vec<u8>>,
}

impl Exclusions {
    pub fn has_analysis_exclusions(&self) -> bool {
        !self.files.is_empty() || !self.folders.is_empty()
    }

    pub fn blocks_analysis(&self, source: &crate::device::CatalogResource) -> bool {
        self.files.contains(&source.object)
            || source
                .relative_parent_proofs()
                .iter()
                .any(|proof| self.folders.contains(proof))
    }
}

impl Store {
    pub(crate) async fn exclusions(&self, workspace: String) -> Result<Exclusions> {
        self.read(move |db| {
            let mut query = db.prepare(
                "SELECT kind, resource_key FROM workspace_exclusions WHERE workspace_id=?1",
            )?;
            let mut rows = query.query([workspace])?;
            let mut excluded = Exclusions::default();
            while let Some(row) = rows.next()? {
                let kind: String = row.get(0)?;
                let keys = match kind.as_str() {
                    "file" => &mut excluded.files,
                    "folder" => &mut excluded.folders,
                    "proposalFile" => &mut excluded.proposal_files,
                    _ => return Err(super::Error::Unavailable),
                };
                keys.insert(row.get(1)?);
            }
            Ok(excluded)
        })
        .await
    }

    pub(crate) async fn set_exclusion(
        &self,
        workspace: String,
        kind: &'static str,
        key: Vec<u8>,
        excluded: bool,
    ) -> Result<()> {
        self.write(move |db| {
            let sql = if excluded {
                "INSERT OR IGNORE INTO workspace_exclusions VALUES (?1,?2,?3)"
            } else {
                "DELETE FROM workspace_exclusions WHERE workspace_id=?1 AND kind=?2 AND resource_key=?3"
            };
            db.execute(sql, params![workspace, kind, key])?;
            Ok(())
        }).await
    }
}

pub(super) const VISIBLE: &str = "(
    NOT EXISTS (SELECT 1 FROM library_sources s WHERE s.workspace_id=f.workspace_id
        AND (length(s.object_key)=0 OR s.object_key=f.object_key))
    OR EXISTS (SELECT 1 FROM library_sources s WHERE s.workspace_id=f.workspace_id
        AND (length(s.object_key)=0 OR s.object_key=f.object_key) AND s.removed_at IS NULL)
)";

#[derive(Serialize)]
pub(crate) struct Page<T> {
    rows: Vec<T>,
    count: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileRow {
    id: String,
    name: String,
    parents: Vec<String>,
    extension: Option<String>,
    summary: Option<String>,
    sources: Vec<FileSource>,
    workspace: String,
    version: Option<String>,
    result: Option<String>,
    last_scan: Option<i64>,
    source_status: Option<String>,
    status: &'static str,
}

#[derive(Serialize, serde::Deserialize)]
struct FileSource {
    id: String,
    label: String,
    folder: bool,
}

pub(crate) struct FileLocator {
    pub source: Reopen,
    pub parents: Vec<String>,
    pub proofs: Vec<Vec<u8>>,
}

pub(crate) enum FileAccess {
    Unregistered,
    Registered(FileLocator),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceRow {
    id: String,
    workspace: String,
    label: String,
    kind: &'static str,
    status: String,
    updated: Option<i64>,
}

pub(crate) struct SourceRegistration {
    pub workspace: String,
    pub locator: String,
    pub items: Vec<(Vec<u8>, String, Option<String>)>,
}

pub(crate) struct Reopen {
    pub locator: String,
    pub root: Vec<u8>,
    pub object: Vec<u8>,
    pub leaf: Option<String>,
}

fn decode_json<T: serde::de::DeserializeOwned>(value: String) -> rusqlite::Result<T> {
    serde_json::from_str(&value).map_err(|_| rusqlite::Error::InvalidQuery)
}

impl Store {
    pub(crate) async fn register_library_source(&self, source: SourceRegistration) -> Result<()> {
        self.write(move |db| {
            for (object, label, native_name) in source.items {
                db.execute(
                    "INSERT INTO library_sources(id,workspace_id,locator,object_key,label,registered_at,native_name)
                     VALUES (?1,?2,?3,?4,?5,?6,?7)
                     ON CONFLICT(workspace_id,object_key) DO UPDATE SET
                        locator=excluded.locator,label=excluded.label,native_name=excluded.native_name,removed_at=NULL,sync_enabled=1",
                    params![uuid::Uuid::new_v4().to_string(),source.workspace,source.locator,object,label,now(),native_name],
                )?;
            }
            Ok(())
        }).await
    }

    pub(crate) async fn remember_library_read_scope(
        &self,
        source: SourceRegistration,
    ) -> Result<()> {
        self.write(move |db| {
            for (object, label, native_name) in source.items {
                db.execute(
                    "INSERT INTO library_sources(id,workspace_id,locator,object_key,label,registered_at,native_name,sync_enabled)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,0)
                     ON CONFLICT(workspace_id,object_key) DO UPDATE SET locator=excluded.locator,label=excluded.label
                     WHERE library_sources.removed_at IS NULL",
                    params![uuid::Uuid::new_v4().to_string(),source.workspace,source.locator,object,label,now(),native_name],
                )?;
            }
            Ok(())
        }).await
    }

    pub(crate) async fn library_locator(&self, id: String) -> Result<Option<Reopen>> {
        self.read(move |db| {
            Ok(db
                .query_row(
                    "SELECT s.locator,w.root_key,s.object_key,s.native_name FROM library_sources s
                 JOIN workspaces w ON w.id=s.workspace_id WHERE s.id=?1 AND s.removed_at IS NULL AND s.sync_enabled=1",
                    [id],
                    |row| {
                        Ok(Reopen {
                            locator: row.get(0)?,
                            root: row.get(1)?,
                            object: row.get(2)?,
                            leaf: row.get(3)?,
                        })
                    },
                )
                .optional()?)
        })
        .await
    }

    pub(crate) async fn watch_locations(&self) -> Result<Vec<Reopen>> {
        self.read(|db| {
            let mut statement = db.prepare(
                "SELECT s.locator,w.root_key,s.object_key,s.native_name FROM library_sources s
                 JOIN workspaces w ON w.id=s.workspace_id WHERE s.removed_at IS NULL AND s.sync_enabled=1 ORDER BY s.id",
            )?;
            let locations = statement
                .query_map([], |row| {
                    Ok(Reopen {
                        locator: row.get(0)?,
                        root: row.get(1)?,
                        object: row.get(2)?,
                        leaf: row.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(locations)
        })
        .await
    }

    pub(crate) async fn registered_file_path(
        &self,
        workspace: String,
        object: Vec<u8>,
    ) -> Result<Option<String>> {
        self.read(move |db| {
            Ok(db.query_row(
            "SELECT locator FROM library_sources WHERE workspace_id=?1 AND removed_at IS NULL
             AND (object_key=?2 OR length(object_key)=0) ORDER BY length(object_key),id LIMIT 1",
            params![workspace,object], |row| row.get(0),
        ).optional()?)
        })
        .await
    }

    pub(crate) async fn record_source_sync(
        &self,
        source_id: String,
        status: &'static str,
    ) -> Result<()> {
        self.write(move |db| {
            db.execute(
                "UPDATE library_sources SET sync_status=?2,
                last_sync=CASE WHEN ?2 IN ('Synced','Partial scan') THEN ?3 ELSE last_sync END
                WHERE id=?1 AND removed_at IS NULL",
                params![source_id, status, now()],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn remove_library_source(&self, id: String) -> Result<()> {
        self.write(move |db| {
            db.execute(
                "UPDATE library_sources SET removed_at=?2 WHERE id=?1 AND removed_at IS NULL",
                params![id, now()],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn library_file_locator(&self, id: String) -> Result<Option<FileAccess>> {
        self.read(move |db| {
            Ok(db.query_row(
                &format!("SELECT s.locator,w.root_key,f.object_key,f.name_key,f.parent_path_json,f.parent_proofs_json
                 FROM files f JOIN workspaces w ON w.id=f.workspace_id
                 LEFT JOIN library_sources s ON s.workspace_id=w.id AND s.removed_at IS NULL
                   AND (length(s.object_key)=0 OR s.object_key=f.object_key)
                 WHERE f.id=?1 AND f.removed_at IS NULL AND {VISIBLE}
                 ORDER BY length(s.object_key),s.id LIMIT 1"),
                [id], |row| {
                    let Some(locator) = row.get::<_, Option<String>>(0)? else {
                        return Ok(FileAccess::Unregistered);
                    };
                    let key: Vec<u8> = row.get(3)?;
                    let leaf = crate::device::search::file_leaf(&key)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?;
                    Ok(FileAccess::Registered(FileLocator {
                        source: Reopen { locator, root: row.get(1)?, object: row.get(2)?, leaf: Some(leaf) },
                        parents: decode_json(row.get(4)?)?, proofs: decode_json(row.get(5)?)?,
                    }))
                },
            ).optional()?)
        }).await
    }

    pub(crate) async fn hide_library_file(&self, id: String) -> Result<()> {
        self.write(move |db| {
            db.execute(
                "UPDATE files SET removed_at=?2 WHERE id=?1 AND removed_at IS NULL",
                params![id, now()],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn hide_library_source_files(&self, id: String) -> Result<()> {
        self.write(move |db| {
            db.execute(
                "UPDATE files SET removed_at=?2 WHERE removed_at IS NULL AND EXISTS (
                SELECT 1 FROM library_sources s WHERE s.id=?1 AND s.removed_at IS NULL
                  AND s.workspace_id=files.workspace_id
                  AND (length(s.object_key)=0 OR s.object_key=files.object_key))",
                params![id, now()],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn library_files(
        &self,
        query: String,
        workspace: Option<String>,
        offset: i64,
        size: i64,
    ) -> Result<Page<FileRow>> {
        self.read(move |db| {
            let indexed = "WITH indexed AS (
                SELECT ref.file_version_id,r.id,row_number() OVER (
                    PARTITION BY ref.file_version_id ORDER BY r.published_at DESC,r.id DESC
                ) AS rank
                FROM published_file_result_refs ref
                JOIN analysis_profiles profile ON profile.id=ref.profile_id
                JOIN analysis_results r ON r.id=ref.analysis_result_id
                WHERE profile.provider_key=?3 AND profile.model_key=?4
                  AND profile.semantic_schema=?5 AND profile.pipeline_revision=?6
            )";
            let filter = format!(
                "FROM indexed a
                 JOIN file_versions v ON v.id=a.file_version_id AND v.superseded_at IS NULL
                 JOIN files f ON f.id=v.file_id
                 JOIN workspaces w ON w.id=f.workspace_id
                 WHERE a.rank=1 AND f.removed_at IS NULL AND {VISIBLE} AND (?2 IS NULL OR w.id=?2)
                   AND instr(lower(f.display_name),lower(?1))>0"
            );
            let [provider,model,schema,pipeline] = super::search::profile();
            let count = db.query_row(&format!("{indexed} SELECT count(*) {filter}"), params![query,workspace,provider,model,schema,pipeline], |r| r.get(0))?;
            let mut statement = db.prepare(&format!(
                "{indexed}, page AS (
                    SELECT f.id,w.id AS workspace,f.display_name,w.label,f.parent_path_json,f.extension,f.object_key,
                           v.id AS version,a.id AS result
                    {filter} ORDER BY f.display_name COLLATE NOCASE,f.id LIMIT ?7 OFFSET ?8
                 )
                 SELECT p.id,p.workspace,p.display_name,p.label,p.parent_path_json,p.extension,p.version,p.result,
                     json_extract(a.semantic_json,'$.summary'),
                     (SELECT max(scan.finished_at) FROM file_versions seen
                      JOIN discovery_run_files observed ON observed.file_version_id=seen.id
                      JOIN discovery_runs scan ON scan.id=observed.scan_id WHERE seen.file_id=p.id),
                     (SELECT json_group_array(json_object('id',s.id,'label',s.label,'folder',
                         json(CASE WHEN length(s.object_key)=0 THEN 'true' ELSE 'false' END)))
                      FROM library_sources s WHERE s.workspace_id=p.workspace AND s.removed_at IS NULL
                       AND (length(s.object_key)=0 OR s.object_key=p.object_key)),
                     (SELECT CASE WHEN count(*)>0 AND count(*)=count(CASE WHEN s.sync_status='Unavailable' THEN 1 END)
                       THEN 'Source unavailable' END FROM library_sources s
                       WHERE s.workspace_id=p.workspace AND s.removed_at IS NULL
                         AND (length(s.object_key)=0 OR s.object_key=p.object_key))
                 FROM page p JOIN analysis_results a ON a.id=p.result
                 ORDER BY p.display_name COLLATE NOCASE,p.id"
            ))?;
            let rows = statement.query_map(params![query,workspace,provider,model,schema,pipeline,size,offset], |row| {
                let mut parents: Vec<String> = decode_json(row.get(4)?)?;
                parents.insert(0, row.get(3)?);
                Ok(FileRow {
                    id: row.get(0)?, workspace: row.get(1)?, name: row.get(2)?, parents,
                    extension: row.get(5)?, version: row.get(6)?, summary: row.get(8)?,
                    last_scan: row.get(9)?, sources: decode_json(row.get(10)?)?, source_status: row.get(11)?,
                    status: "Indexed",
                    result: row.get(7)?,
                })
            })?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Page { rows, count })
        }).await
    }

    pub(crate) async fn library_sources(
        &self,
        query: String,
        offset: i64,
    ) -> Result<Page<SourceRow>> {
        self.read(move |db| {
            let sources = "WITH sources AS (
                SELECT s.id,s.label,length(s.object_key)>0 AS picked,1 AS registered,
                    CASE WHEN s.sync_enabled=0 THEN 'Sync disabled' ELSE COALESCE(s.sync_status,'Ready to scan') END AS sync_status,s.last_sync,s.workspace_id FROM library_sources s
                JOIN workspaces w ON w.id=s.workspace_id WHERE s.removed_at IS NULL
                UNION ALL
                SELECT w.id,w.label,0,0,'Reconnect to sync',w.last_scan_at,w.id FROM workspaces w
                WHERE NOT EXISTS (SELECT 1 FROM library_sources s WHERE s.workspace_id=w.id)
            )";
            let count = db.query_row(
                &format!(
                    "{sources} SELECT count(*) FROM sources
                WHERE instr(lower(label),lower(?1))>0"
                ),
                [&query],
                |r| r.get(0),
            )?;
            let mut statement = db.prepare(&format!(
                "{sources}
                SELECT * FROM sources WHERE instr(lower(label),lower(?1))>0
                ORDER BY label COLLATE NOCASE,id LIMIT 50 OFFSET ?2"
            ))?;
            let rows = statement
                .query_map(params![query, offset], |row| {
                    Ok(SourceRow {
                    id: row.get(0)?, label: row.get(1)?, workspace: row.get(6)?,
                    kind: if row.get(2)? { "File" } else { "Folder" },
                    status: row.get(4)?,
                    updated: row.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Page { rows, count })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::{search::tests::populated_v10, tests::Directory};

    #[test]
    fn upgrade_hides_legacy_catalog_rows_from_library_and_search_without_erasing_history() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            populated_v10(&directory.0, 4, Vec::new());
            {
                let mut db =
                    rusqlite::Connection::open(directory.0.join("movroot.sqlite3")).unwrap();
                crate::persistence::migrate(&mut db, &crate::persistence::MIGRATIONS[..15])
                    .unwrap();
                db.execute_batch("UPDATE files SET display_name='.env' WHERE display_name='record-00000.txt';
                    UPDATE files SET parent_path_json='[\"Folder\",\".nested\"]' WHERE display_name='record-00001.txt';
                    UPDATE files SET parent_path_json='[\"node_modules\",\"lib\"]' WHERE display_name='record-00002.txt';").unwrap();
            }
            let store = Store::start(&directory.0).unwrap();
            let library = store
                .library_files(String::new(), None, 0, 50)
                .await
                .unwrap();
            assert_eq!(library.count, 1);
            assert_eq!(library.rows[0].name, "record-00003.txt");
            let candidates = store
                .search_candidates(None, "engineering checklist")
                .await
                .unwrap();
            assert_eq!(
                candidates
                    .iter()
                    .map(|item| item.name.as_str())
                    .collect::<Vec<_>>(),
                ["record-00003.txt"]
            );
            let counts = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT (SELECT count(*) FROM files),
                     (SELECT count(*) FROM file_versions), (SELECT count(*) FROM analysis_results)",
                        [],
                        |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, i64>(1)?,
                                row.get::<_, i64>(2)?,
                            ))
                        },
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(counts, (4, 4, 4));
        });
    }

    #[test]
    fn library_pages_only_files_with_a_published_analysis() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            populated_v10(&directory.0, 12, Vec::new());
            let store = Store::start(&directory.0).unwrap();
            store.write(|db| {
                db.execute(
                    "DELETE FROM analysis_results WHERE file_version_id IN (
                        SELECT v.id FROM file_versions v JOIN files f ON f.id=v.file_id
                        WHERE f.display_name='record-00000.txt'
                    )",
                    [],
                )?;
                db.execute(
                    "UPDATE analysis_results SET state='staged', published_at=NULL WHERE file_version_id IN (
                        SELECT v.id FROM file_versions v JOIN files f ON f.id=v.file_id
                        WHERE f.display_name='record-00001.txt'
                    )",
                    [],
                )?;
                Ok(())
            }).await.unwrap();
            let page = store
                .library_files(String::new(), None, 0, 2)
                .await
                .unwrap();
            assert_eq!(page.count, 10);
            assert_eq!(page.rows.len(), 2);
            assert!(
                page.rows
                    .iter()
                    .all(|file| file.result.is_some() && file.summary.is_some())
            );
            for filename in ["record-00000.txt", "record-00001.txt"] {
                let found = store
                    .library_files(filename.into(), None, 0, 10)
                    .await
                    .unwrap();
                assert_eq!(found.count, 0);
                assert!(found.rows.is_empty());
            }
        });
    }

    #[test]
    fn upgrade_pages_existing_catalog_and_revocation_preserves_data() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let (workspace, other) = populated_v10(&directory.0, 120, Vec::new());
            let store = Store::start(&directory.0).unwrap();
            let files = store
                .library_files(String::new(), None, 0, 50)
                .await
                .unwrap();
            assert_eq!(files.count, 120);
            assert_eq!(files.rows.len(), 50);
            assert!(files.rows.iter().all(|file| file.status == "Indexed"));

            let first = &files.rows[0];
            assert_eq!(first.parents, ["Workspace 0", "Folder 0"]);
            assert_eq!(
                first.summary.as_deref(),
                Some("General engineering checklist")
            );
            assert!(first.last_scan.is_none());
            let version = first.version.clone().unwrap();
            let observed_workspace = workspace.to_string();
            store.write(move |db| {
                db.execute("INSERT INTO discovery_runs(workspace_id,started_at,finished_at,status,examined,unavailable,file_count)
                            VALUES (?1,100,200,'partial',1,0,1)", [observed_workspace])?;
                db.execute("INSERT INTO discovery_run_files(scan_id,file_version_id,display_name)
                            VALUES (?1,?2,'record-00000.txt')", params![db.last_insert_rowid(), version])?;
                Ok(())
            }).await.unwrap();
            let first = store
                .library_files("record-00000".into(), None, 0, 10)
                .await
                .unwrap();
            assert_eq!(first.rows[0].last_scan, Some(200));

            let object = 0_usize.to_le_bytes().to_vec();
            let source = SourceRegistration {
                workspace: workspace.to_string(),
                locator: "/synthetic/library".into(),
                items: vec![(
                    object,
                    "record-00000.txt".into(),
                    Some("record-00000.txt".into()),
                )],
            };
            store.register_library_source(source).await.unwrap();
            let sources = store.library_sources(String::new(), 0).await.unwrap();
            assert_eq!(sources.rows.len(), 2);
            let picked = sources
                .rows
                .iter()
                .find(|source| source.kind == "File")
                .unwrap();
            assert_eq!(
                store
                    .library_locator(picked.id.clone())
                    .await
                    .unwrap()
                    .unwrap()
                    .leaf
                    .as_deref(),
                Some("record-00000.txt")
            );
            store
                .remove_library_source(picked.id.clone())
                .await
                .unwrap();
            assert!(
                store
                    .library_locator(picked.id.clone())
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                store
                    .library_files(String::new(), None, 100, 50)
                    .await
                    .unwrap()
                    .rows
                    .len(),
                19
            );
            assert_eq!(
                store
                    .library_files(String::new(), Some(other.to_string()), 0, 50)
                    .await
                    .unwrap()
                    .count,
                60
            );
            let preserved: i64 = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FROM analysis_results WHERE state='published'",
                        [],
                        |row| row.get(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(preserved, 120);
        });
    }
}
