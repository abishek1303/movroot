use super::{Result, Store, now};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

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
    source: String,
    workspace: String,
    version: Option<String>,
    result: Option<String>,
    updated: i64,
    status: &'static str,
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

    pub(crate) async fn library_files(
        &self,
        query: String,
        workspace: Option<String>,
        offset: i64,
    ) -> Result<Page<FileRow>> {
        self.read(move |db| {
            let filter = format!(
                "FROM files f JOIN workspaces w ON w.id=f.workspace_id
                 WHERE f.removed_at IS NULL AND {VISIBLE} AND (?2 IS NULL OR w.id=?2 OR EXISTS (
                     SELECT 1 FROM library_sources s WHERE s.id=?2 AND s.workspace_id=w.id
                       AND s.removed_at IS NULL AND (length(s.object_key)=0 OR s.object_key=f.object_key)))
                   AND instr(lower(f.display_name),lower(?1))>0"
            );
            let count = db.query_row(&format!("SELECT count(*) {filter}"), params![query,workspace], |r| r.get(0))?;
            let mut statement = db.prepare(&format!(
                "WITH page AS (
                    SELECT f.id,w.id AS workspace,f.display_name,w.label,f.last_seen_at
                    {filter} ORDER BY f.display_name COLLATE NOCASE,f.id LIMIT 50 OFFSET ?3
                 )
                 SELECT p.id,p.workspace,p.display_name,p.label,p.last_seen_at,v.id,
                     (SELECT a.id FROM published_file_result_refs ref
                      JOIN analysis_profiles profile ON profile.id=ref.profile_id
                      JOIN analysis_results a ON a.id=ref.analysis_result_id
                      WHERE ref.file_version_id=v.id AND profile.provider_key=?4 AND profile.model_key=?5
                        AND profile.semantic_schema=?6 AND profile.pipeline_revision=?7
                      ORDER BY a.published_at DESC,a.id DESC LIMIT 1),
                     (SELECT i.state FROM analysis_run_items i JOIN analysis_runs r ON r.id=i.run_id
                      WHERE i.file_version_id=v.id ORDER BY r.started_at DESC,i.id DESC LIMIT 1)
                 FROM page p LEFT JOIN file_versions v ON v.file_id=p.id AND v.superseded_at IS NULL
                 ORDER BY p.display_name COLLATE NOCASE,p.id"
            ))?;
            let [provider,model,schema,pipeline] = super::search::profile();
            let rows = statement.query_map(params![query,workspace,offset,provider,model,schema,pipeline], |row| {
                let result: Option<String> = row.get(6)?;
                let state: Option<String> = row.get(7)?;
                Ok(FileRow {
                    id: row.get(0)?, workspace: row.get(1)?, name: row.get(2)?, source: row.get(3)?,
                    updated: row.get(4)?, version: row.get(5)?,
                    status: if result.is_some() {"Indexed"} else { match state.as_deref() {
                        Some("claimed" | "awaitingValidation") => "Analyzing",
                        Some("failed") => "Analysis failed",
                        Some("interrupted") => "Interrupted",
                        Some("queued") => "Queued",
                        _ => "Awaiting analysis",
                    }},
                    result,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceCheckpoint {
    pub workspace: String,
    pub analysis: Option<String>,
    pub plan: Option<String>,
    pub resume_analysis: bool,
    pub proposal: Option<String>,
}

impl Store {
    pub(crate) async fn remember_workspace(&self, source: SourceRegistration) -> Result<()> {
        self.write(move |db| {
            db.execute(
                "INSERT INTO active_workspace VALUES (1,?1,?2,?3,NULL,NULL)
                 ON CONFLICT(singleton) DO UPDATE SET locator=excluded.locator,
                   opened_at=CASE WHEN workspace_id=excluded.workspace_id THEN opened_at ELSE excluded.opened_at END,
                   analysis_run=CASE WHEN workspace_id=excluded.workspace_id THEN analysis_run END,
                   previous_analysis=CASE WHEN workspace_id=excluded.workspace_id THEN previous_analysis END,
                   workspace_id=excluded.workspace_id",
                params![source.workspace, source.locator, now()],
            )?;
            Ok(())
        }).await
    }
    pub(crate) async fn forget_workspace(&self, workspace: String) -> Result<()> {
        self.write(move |db| {
            db.execute(
                "DELETE FROM active_workspace WHERE workspace_id=?1",
                [workspace],
            )?;
            Ok(())
        })
        .await
    }
    pub(crate) async fn remember_analysis(&self, workspace: String, run: String) -> Result<()> {
        self.write(move |db| {
            db.execute(
                "UPDATE active_workspace SET previous_analysis=CASE WHEN EXISTS(SELECT 1 FROM analysis_runs WHERE id=analysis_run) THEN analysis_run ELSE previous_analysis END,analysis_run=?2 WHERE workspace_id=?1",
                params![workspace, run],
            )?;
            Ok(())
        })
        .await
    }
    pub(crate) async fn current_workspace(&self) -> Result<Option<(WorkspaceCheckpoint, Reopen)>> {
        self.read(|db| {
            Ok(db.query_row(
                "SELECT c.workspace_id,c.locator,w.root_key,
                   a.id,
                   p.id,
                   CASE WHEN r.state='interrupted' AND p.id IS NULL THEN r.id END,
                   COALESCE(a.state='interrupted' AND a.stop_reason='processExit',0)
                 FROM active_workspace c JOIN workspaces w ON w.id=c.workspace_id
                 LEFT JOIN analysis_runs a ON a.id=COALESCE((SELECT id FROM analysis_runs WHERE id=c.analysis_run),c.previous_analysis)
                 LEFT JOIN organization_runs r ON r.id=(
                    SELECT o.id FROM organization_runs o WHERE o.workspace_id=w.id AND o.started_at>=c.opened_at
                    ORDER BY o.started_at DESC,o.id DESC LIMIT 1
                 )
                 LEFT JOIN organization_plans p ON p.run_id=r.id",
                [], |row| Ok((
                    WorkspaceCheckpoint { workspace: row.get(0)?, analysis: row.get(3)?, plan: row.get(4)?, proposal: row.get(5)?, resume_analysis: row.get(6)? },
                    Reopen { locator: row.get(1)?, root: row.get(2)?, object: Vec::new(), leaf: None },
                )),
            ).optional()?)
        }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::{search::tests::populated_v10, tests::Directory};

    #[test]
    fn upgrade_pages_existing_catalog_and_revocation_preserves_data() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let (workspace, other) = populated_v10(&directory.0, 120, Vec::new());
            let store = Store::start(&directory.0).unwrap();
            let files = store.library_files(String::new(), None, 0).await.unwrap();
            assert_eq!(files.count, 120);
            assert_eq!(files.rows.len(), 50);
            assert!(files.rows.iter().all(|file| file.status == "Indexed"));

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
                    .library_files(String::new(), None, 100)
                    .await
                    .unwrap()
                    .rows
                    .len(),
                19
            );
            assert_eq!(
                store
                    .library_files(String::new(), Some(other.to_string()), 0)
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
