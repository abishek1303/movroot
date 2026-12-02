mod attempts;
pub(crate) mod catalog;
pub(crate) mod history;
pub(crate) mod library;
pub(crate) mod results;

pub(crate) mod runs;

use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, oneshot};

const APPLICATION_ID: i32 = 0x4d565254;
#[cfg(test)]
const VERSION: i32 = MIGRATIONS.len() as i32;
const MIGRATIONS: &[&str] = &[
    include_str!("migrations/0001_initial.sql"),
    include_str!("migrations/0002_history.sql"),
    include_str!("migrations/0003_scalable_inference.sql"),
    include_str!("migrations/0004_semantic_organization.sql"),
    include_str!("migrations/0005_filesystem_execution.sql"),
    include_str!("migrations/0006_relocated_result_refs.sql"),
    include_str!("migrations/0007_execution_dependencies.sql"),
    include_str!("migrations/0008_organization_taxonomy_stage.sql"),
    include_str!("migrations/0009_filesystem_heads_apply_step.sql"),
    include_str!("migrations/0010_explicit_organization_intent.sql"),
    include_str!("migrations/0011_search.sql"),
    include_str!("migrations/0012_production_policy.sql"),
    include_str!("migrations/0013_library.sql"),
    include_str!("migrations/0014_library_scan_history.sql"),
    include_str!("migrations/0015_workspace_exclusions.sql"),
    include_str!("migrations/0016_hidden_catalog.sql"),
    include_str!("migrations/0017_analysis_refresh.sql"),
    include_str!("migrations/0018_metadata_summaries.sql"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Busy,
    Location,
    Incompatible,
    Unavailable,
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone)]
pub(crate) struct Store {
    jobs: mpsc::Sender<Job>,
    pub(crate) process: uuid::Uuid,
    pub(crate) write_failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Store {
    pub(crate) fn start(directory: &Path) -> Result<Self> {
        let directory = directory.to_owned();
        let (jobs, mut incoming) = mpsc::channel::<Job>(32);
        let (ready, initialized) = std::sync::mpsc::sync_channel(0);
        std::thread::Builder::new()
            .name("movroot-sqlite".into())
            .spawn(move || match open(&directory) {
                Ok((_lock, mut connection)) => {
                    if ready.send(Ok(())).is_ok() {
                        while let Some(job) = incoming.blocking_recv() {
                            job(&mut connection);
                        }
                    }
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                }
            })
            .map_err(|_| Error::Unavailable)?;
        initialized.recv().map_err(|_| Error::Unavailable)??;
        Ok(Self {
            jobs,
            process: uuid::Uuid::new_v4(),
            write_failed: Default::default(),
        })
    }

    pub(crate) async fn read<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, received) = oneshot::channel();
        self.jobs
            .try_send(Box::new(move |connection| {
                let _ = reply.send(operation(connection));
            }))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => Error::Busy,
                mpsc::error::TrySendError::Closed(_) => Error::Unavailable,
            })?;
        received.await.map_err(|_| Error::Unavailable)?
    }

    pub(crate) async fn write<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (reply, received) = oneshot::channel();
        let write_failed = self.write_failed.clone();
        self.jobs
            .send(Box::new(move |connection| {
                let outcome = (|| {
                    let transaction =
                        connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    let result = operation(&transaction)?;
                    if let Err(error) = transaction.commit() {
                        write_failed.store(true, std::sync::atomic::Ordering::Release);
                        return Err(error.into());
                    }
                    Ok(result)
                })();
                let _ = reply.send(outcome);
            }))
            .await
            .map_err(|_| Error::Unavailable)?;
        received.await.map_err(|_| Error::Unavailable)?
    }
}

fn open(directory: &Path) -> Result<(File, Connection)> {
    std::fs::create_dir_all(directory).map_err(|_| Error::Location)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("movroot.lock"))
        .map_err(|_| Error::Location)?;
    lock.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => Error::Busy,
        std::fs::TryLockError::Error(_) => Error::Location,
    })?;
    let mut connection = Connection::open(directory.join("movroot.sqlite3"))?;
    connection.busy_timeout(Duration::from_secs(2))?;
    connection.pragma_update(None, "synchronous", "EXTRA")?;
    #[cfg(target_os = "macos")]
    connection.pragma_update(None, "fullfsync", true)?;
    connection.pragma_update(None, "foreign_keys", true)?;
    migrate(&mut connection, MIGRATIONS)?;
    connection.pragma_update(None, "journal_mode", "DELETE")?;
    recover(&mut connection)?;
    connection.execute_batch(
        "CREATE TEMP TABLE admission_outstanding (
             amount INTEGER NOT NULL CHECK (amount >= 0)
         ) STRICT;
         INSERT INTO admission_outstanding
         SELECT COALESCE(sum(reserve_nanos), 0) FROM inference_attempts
         WHERE accounting_state = 'outstanding';
         CREATE TEMP TABLE admission_estimates (
             process_id TEXT PRIMARY KEY, amount INTEGER NOT NULL CHECK (amount >= 0)
         ) STRICT;
         INSERT INTO admission_estimates
         SELECT owner.process_id, sum(a.estimated_nanos)
         FROM inference_attempts a JOIN inference_attempt_context owner ON owner.attempt_id = a.id
         WHERE a.accounting_state = 'reconciled' GROUP BY owner.process_id;
         CREATE TEMP TRIGGER admission_estimate_settle
         AFTER UPDATE OF accounting_state ON main.inference_attempts
         WHEN OLD.accounting_state = 'outstanding' AND NEW.accounting_state = 'reconciled' BEGIN
             INSERT INTO admission_estimates(process_id, amount)
             SELECT owner.process_id, NEW.estimated_nanos
             FROM inference_attempt_context owner WHERE owner.attempt_id = NEW.id
             ON CONFLICT(process_id) DO UPDATE SET amount = amount + excluded.amount;
         END;
         CREATE TEMP TRIGGER admission_outstanding_insert AFTER INSERT ON main.inference_attempts
         WHEN NEW.accounting_state = 'outstanding' BEGIN
             UPDATE admission_outstanding SET amount = amount + NEW.reserve_nanos;
         END;
         CREATE TEMP TRIGGER admission_outstanding_settle
         AFTER UPDATE OF accounting_state ON main.inference_attempts
         WHEN OLD.accounting_state = 'outstanding' AND NEW.accounting_state <> 'outstanding' BEGIN
             UPDATE admission_outstanding SET amount = amount - OLD.reserve_nanos;
         END;",
    )?;
    Ok((lock, connection))
}

fn migrate(connection: &mut Connection, migrations: &[&str]) -> Result<()> {
    loop {
        let version: i32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if matches!(version, 2 | 3 | 7 | 10 | 11 | 16 | 17) && migrations.len() > version as usize {
            let application: i32 =
                connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
            if application != APPLICATION_ID {
                return Err(Error::Incompatible);
            }
            connection.pragma_update(None, "foreign_keys", false)?;
            let result =
                migrate_referenced_table(connection, version, migrations[version as usize]);
            connection.pragma_update(None, "foreign_keys", true)?;
            if !connection.pragma_query_value(None, "foreign_keys", |row| row.get::<_, bool>(0))? {
                return Err(Error::Incompatible);
            }
            result?;
            continue;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let application: i32 =
            transaction.pragma_query_value(None, "application_id", |row| row.get(0))?;
        let version: i32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let version = usize::try_from(version).map_err(|_| Error::Incompatible)?;
        if version > migrations.len()
            || (application != APPLICATION_ID && (application, version) != (0, 0))
        {
            return Err(Error::Incompatible);
        }
        if application == 0 {
            let objects: i64 = transaction.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )?;
            if objects != 0 {
                return Err(Error::Incompatible);
            }
        }
        let Some(migration) = migrations.get(version) else {
            return Ok(());
        };
        transaction.execute_batch(migration)?;
        transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
        transaction.pragma_update(None, "user_version", version as i32 + 1)?;
        transaction.commit()?;
    }
}

fn migrate_referenced_table(
    connection: &mut Connection,
    previous_version: i32,
    migration: &str,
) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let application: i32 =
        transaction.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version: i32 = transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if application != APPLICATION_ID || version != previous_version {
        return Err(Error::Incompatible);
    }
    transaction.execute_batch(migration)?;
    let invalid: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
        [],
        |row| row.get(0),
    )?;
    if invalid {
        return Err(Error::Incompatible);
    }
    transaction.pragma_update(None, "user_version", previous_version + 1)?;
    transaction.commit()?;
    Ok(())
}

fn recover(connection: &mut Connection) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let recovered_at = now();
    transaction.execute(
        "UPDATE inference_attempts SET transport_state = 'notSent', accounting_state = 'released',
             settled_at = ?1, failure_code = 'processExit'
         WHERE transport_state = 'reserved'",
        [recovered_at],
    )?;
    transaction.execute(
        "UPDATE inference_attempts SET transport_state = 'interrupted', settled_at = ?1,
             failure_code = 'processExit'
         WHERE transport_state = 'possibleSend'",
        [recovered_at],
    )?;
    transaction.execute(
        "UPDATE analysis_run_items SET state = 'interrupted'
         WHERE state IN ('queued', 'claimed', 'awaitingValidation')
           AND run_id IN (SELECT id FROM analysis_runs WHERE state = 'running')",
        [],
    )?;
    transaction.execute(
        "UPDATE analysis_runs SET state = 'interrupted', finished_at = ?1, stop_reason = 'processExit'
         WHERE state = 'running'",
        [recovered_at],
    )?;
    transaction.execute(
        "UPDATE organization_steps SET state = 'interrupted'
         WHERE state IN ('queued', 'claimed', 'awaitingValidation')
           AND run_id IN (SELECT id FROM organization_runs WHERE state = 'running')",
        [],
    )?;
    transaction.execute(
        "UPDATE organization_runs SET state = 'interrupted', finished_at = ?1, stop_reason = 'processExit'
         WHERE state = 'running'",
        [recovered_at],
    )?;
    transaction.execute(
        "UPDATE filesystem_steps SET state = 'skipped', error_code = 'processExit',
             settled_at = ?1
         WHERE state = 'queued'
           AND run_id IN (SELECT id FROM filesystem_runs WHERE state = 'running')",
        [recovered_at],
    )?;
    transaction.execute(
        "UPDATE filesystem_runs SET state = 'interrupted', finished_at = ?1,
             stop_reason = 'processExit' WHERE state = 'running'",
        [recovered_at],
    )?;
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Directory(pub(crate) std::path::PathBuf);

    impl Directory {
        pub(crate) fn new() -> Self {
            Self(std::env::temp_dir().join(format!("movroot-db-{}", uuid::Uuid::new_v4())))
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn migration_configures_connection_and_refuses_newer_version() {
        let directory = Directory::new();
        {
            let (lock, connection) = open(&directory.0).unwrap();
            for (pragma, expected) in [
                ("user_version", VERSION),
                ("foreign_keys", 1),
                ("synchronous", 3),
            ] {
                let actual: i32 = connection
                    .pragma_query_value(None, pragma, |row| row.get(0))
                    .unwrap();
                assert_eq!(actual, expected, "{pragma}");
            }
            #[cfg(target_os = "macos")]
            assert_eq!(
                connection
                    .pragma_query_value(None, "fullfsync", |row| row.get::<_, i32>(0))
                    .unwrap(),
                1
            );
            assert!(matches!(open(&directory.0), Err(Error::Busy)));
            drop(connection);
            lock.unlock().unwrap();
        }
        {
            let (_lock, connection) = open(&directory.0).unwrap();
            connection
                .pragma_update(None, "user_version", VERSION + 1)
                .unwrap();
        }
        assert!(matches!(open(&directory.0), Err(Error::Incompatible)));
        let connection = Connection::open(directory.0.join("movroot.sqlite3")).unwrap();
        let version: i32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, VERSION + 1);
    }

    #[test]
    fn taxonomy_upgrade_preserves_populated_stage_links_and_ledger() {
        let directory = Directory::new();
        std::fs::create_dir_all(&directory.0).unwrap();
        let mut db = Connection::open(directory.0.join("movroot.sqlite3")).unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        migrate(&mut db, &MIGRATIONS[..7]).unwrap();
        db.execute_batch(
            "INSERT INTO workspaces(id,root_key,label,created_at,last_opened_at) VALUES ('w',X'01','Fixture',1,1);
             INSERT INTO discovery_runs(id,workspace_id,started_at,finished_at,status,examined,unavailable,file_count)
                VALUES (1,'w',1,2,'complete',0,0,0);
             INSERT INTO organization_runs(id,workspace_id,scan_id,process_id,state,budget_nanos,manifest_json,started_at)
                VALUES ('r','w',1,'process','running',100,'{}',1);
             INSERT INTO organization_steps(rowid,id,run_id,kind,ordinal,state,receipt,output_json)
                VALUES (8,'legacy','r','census',0,'validated','receipt','{}'),
                       (9,'child','r','consolidate',0,'awaitingValidation','child-receipt','{}');
             UPDATE organization_steps SET reused_step_id='legacy' WHERE id='child';
             INSERT INTO inference_attempts(id,organization_step_id,attempt_no,transport_state,accounting_state,reserve_nanos,pricing_revision,reserved_at)
                VALUES ('sent','child',1,'possibleSend','outstanding',25,'test',1);"
        ).unwrap();
        let insert = "INSERT INTO organization_steps(id,run_id,kind,ordinal,state)
                      VALUES ('new','r','taxonomy',0,'queued')";
        assert!(db.execute(insert, []).is_err());
        let invalid = format!(
            "{} UPDATE organization_steps SET reused_step_id='missing' WHERE id='child';",
            MIGRATIONS[7]
        );
        let mut faulty = MIGRATIONS[..7].to_vec();
        faulty.push(&invalid);
        assert!(migrate(&mut db, &faulty).is_err());
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))
                .unwrap(),
            7
        );
        assert!(db.execute(insert, []).is_err());
        assert_eq!(
            db.query_row(
                "SELECT owner_state FROM inference_attempt_context WHERE attempt_id='sent'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "awaitingValidation"
        );
        drop(db);
        let (_lock, mut db) = open(&directory.0).unwrap();
        assert_eq!(
            db.query_row("SELECT amount FROM admission_outstanding", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            25
        );
        db.execute(insert, []).unwrap();
        assert!(db.execute(insert, []).is_err());
        assert!(
            db.execute(
                "UPDATE organization_steps SET kind='unknown' WHERE id='new'",
                []
            )
            .is_err()
        );
        assert!(
            db.execute(
                "UPDATE organization_steps SET reused_step_id='missing' WHERE id='new'",
                []
            )
            .is_err()
        );
        recover(&mut db).unwrap();
        recover(&mut db).unwrap();
        assert_eq!(db.query_row(
            "SELECT s.rowid,s.reused_step_id,s.receipt,s.output_json,a.reserve_nanos,a.accounting_state,s.state
             FROM organization_steps s JOIN inference_attempts a ON a.organization_step_id=s.id",
            [], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,
                        r.get::<_,i64>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?))
        ).unwrap(), (9,"legacy".into(),"child-receipt".into(),"{}".into(),25,"outstanding".into(),"interrupted".into()));
        assert_eq!(
            db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
                .get::<_, i64>(
                0
            ))
            .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM pragma_index_list('organization_steps') WHERE [unique]=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            3
        );
    }

    #[test]
    fn filesystem_migration_preserves_approvals_and_recovers_only_unissued_rows() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .pragma_update(None, "foreign_keys", true)
            .unwrap();
        migrate(&mut connection, &MIGRATIONS[..4]).unwrap();
        connection.execute_batch(
            "INSERT INTO workspaces(id,root_key,label,created_at,last_opened_at)
                 VALUES ('w',X'01','Fixture',1,1);
             INSERT INTO discovery_runs(id,workspace_id,started_at,finished_at,status,examined,unavailable,file_count)
                 VALUES (1,'w',1,1,'complete',0,0,0);
             INSERT INTO organization_runs(id,workspace_id,scan_id,process_id,state,budget_nanos,manifest_json,started_at,finished_at)
                 VALUES ('m4','w',1,'process','completed',1,'{}',1,1);
             INSERT INTO organization_plans(id,run_id,completeness,created_at)
                 VALUES ('p','m4','complete',1);
             INSERT INTO organization_validations VALUES ('v','p',0,1,1,zeroblob(32),'clear','{}');
             UPDATE organization_plans
                 SET approved_at=1,approval_sha256=zeroblob(32),approval_json='{}',validation_id='v';"
        ).unwrap();
        migrate(&mut connection, MIGRATIONS).unwrap();
        connection.execute_batch(
            "INSERT INTO filesystem_runs(
                id,request_id,workspace_id,plan_id,approval_sha256,edit_revision,validation_id,
                kind,state,process_id,policy_version,authorization_sha256,origin_scope_id,
                origin_listing_generation,authorized_at)
             VALUES ('r','request','w','p',zeroblob(32),0,'v','apply','running','process',
                     1,zeroblob(32),'scope','generation',1);
             INSERT INTO filesystem_steps(run_id,ordinal,kind,folder_id,to_path_json,state,attempted_at)
                 VALUES ('r',0,'mkdir','f1','[\"A\"]','intent',1),
                        ('r',1,'mkdir','f2','[\"B\"]','queued',NULL);"
        ).unwrap();
        recover(&mut connection).unwrap();
        recover(&mut connection).unwrap();
        let result: (String, String, String, String) = connection
            .query_row(
                "SELECT r.state,a.state,b.state,p.approval_json
             FROM filesystem_runs r JOIN filesystem_steps a ON a.run_id=r.id AND a.ordinal=0
             JOIN filesystem_steps b ON b.run_id=r.id AND b.ordinal=1
             JOIN organization_plans p ON p.id=r.plan_id",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            result,
            (
                "interrupted".into(),
                "intent".into(),
                "skipped".into(),
                "{}".into()
            )
        );
    }

    const LOCK_PATH: &str = "MOVROOT_TEST_LOCK_DIRECTORY";

    #[test]
    fn lock_probe_child() {
        if let Some(path) = std::env::var_os(LOCK_PATH) {
            assert!(matches!(
                open(std::path::Path::new(&path)),
                Err(Error::Busy)
            ));
        }
    }

    #[test]
    fn lock_excludes_another_process() {
        let directory = Directory::new();
        let (_lock, _connection) = open(&directory.0).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "persistence::tests::lock_probe_child"])
            .env(LOCK_PATH, &directory.0)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
    }

    #[test]
    fn sqlite_full_rolls_back_uncommitted_workspace() {
        tauri::async_runtime::block_on(async {
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let result = store
                .write(|db| {
                    let pages: i64 = db.pragma_query_value(None, "page_count", |row| row.get(0))?;
                    db.pragma_update(None, "max_page_count", pages)?;
                    db.execute(
                        "INSERT INTO workspaces(id, root_key, label, created_at, last_opened_at)
                     VALUES ('never-committed', randomblob(8388608), 'fixture', 1, 1)",
                        [],
                    )?;
                    Ok(())
                })
                .await;
            assert_eq!(result, Err(Error::Unavailable));
            let count = store
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FROM workspaces WHERE id = 'never-committed'",
                        [],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap();
            assert_eq!(count, 0);
        });
    }

    #[test]
    fn migration_failure_rolls_back_ddl_and_database_version() {
        let directory = Directory::new();
        std::fs::create_dir_all(&directory.0).unwrap();
        let path = directory.0.join("movroot.sqlite3");
        let mut connection = Connection::open(path).unwrap();
        assert!(
            migrate(
                &mut connection,
                &["CREATE TABLE undo_me(id INTEGER); invalid;"]
            )
            .is_err()
        );
        let count: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name = 'undo_me'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        let version: i32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 0);
        migrate(&mut connection, MIGRATIONS).unwrap();
    }

    #[test]
    fn recovery_releases_new_unsent_reserves_and_preserves_legacy_reserves() {
        for (version, transport, accounting) in [
            (2, "interrupted", "outstanding"),
            (3, "notSent", "released"),
        ] {
            check_recovery(version, transport, accounting);
        }
    }

    #[test]
    fn organization_budget_waits_for_active_holds_and_counts_parent_exposure() {
        tauri::async_runtime::block_on(async {
            use crate::{organization::model::Stage, persistence::runs::Reservation};
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let parent = uuid::Uuid::new_v4();
            let child = uuid::Uuid::new_v4();
            store.write(move |db| {
                db.execute_batch("INSERT INTO workspaces(id,root_key,label,created_at,last_opened_at)
                    VALUES ('w',X'01','Example',1,1);
                    INSERT INTO discovery_runs VALUES (1,'w',1,1,'complete',0,0,0);")?;
                for (id, previous) in [(parent, None), (child, Some(parent.to_string()))] {
                    db.execute("INSERT INTO organization_runs
                        (id,workspace_id,scan_id,process_id,state,budget_nanos,manifest_json,started_at,parent_run_id)
                        VALUES (?1,'w',1,'p','running',100,?2,1,?3)",
                        rusqlite::params![id.to_string(), r#"{"stages":{"assign":2}}"#, previous])?;
                }
                Ok(())
            }).await.unwrap();
            let Reservation::Reserved(attempt) = store
                .reserve_organization(parent, Stage::Assign, 0, 60, [0; 32], None)
                .await
                .unwrap()
            else {
                panic!("expected first reservation")
            };
            assert!(matches!(
                store
                    .reserve_organization(parent, Stage::Assign, 1, 60, [0; 32], None)
                    .await
                    .unwrap(),
                Reservation::WaitForSettlement
            ));
            assert!(store.mark_possible_send(attempt).await.unwrap());
            store
                .settle_organization(attempt, true, Some("timeout"), None, None)
                .await
                .unwrap();
            assert!(matches!(
                store
                    .reserve_organization(child, Stage::Assign, 1, 60, [0; 32], None)
                    .await
                    .unwrap(),
                Reservation::BudgetExceeded
            ));
        });
    }

    #[test]
    fn direct_correction_requires_known_usage_and_remaining_budget() {
        tauri::async_runtime::block_on(async {
            use crate::{
                organization::model::Stage,
                persistence::runs::{Reservation, Usage},
            };
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            store
                .write(|db| {
                    db.execute_batch(
                        "INSERT INTO workspaces(id,root_key,label,created_at,last_opened_at)
                    VALUES ('w',X'01','Example',1,1);
                    INSERT INTO discovery_runs VALUES (1,'w',1,1,'complete',0,0,0);",
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            for cost in [None, Some(50), Some(30)] {
                let run = uuid::Uuid::new_v4();
                store
                    .begin_organization(
                        run,
                        "w".into(),
                        1,
                        Vec::new(),
                        serde_json::json!({"stages":{"direct":1}}),
                        100,
                        None,
                        None,
                    )
                    .await
                    .unwrap();
                let Reservation::Reserved(first) = store
                    .reserve_organization(run, Stage::Direct, 0, 60, [0; 32], None)
                    .await
                    .unwrap()
                else {
                    panic!("expected the original reservation")
                };
                let usage = || {
                    cost.map(|cost| Usage {
                        input: 1,
                        output: 1,
                        cached: None,
                        reasoning: None,
                        cost,
                        upper_estimate: false,
                    })
                };
                assert!(store.mark_possible_send(first).await.unwrap());
                store
                    .settle_organization(first, true, Some("proposalFolderEvidence"), usage(), None)
                    .await
                    .unwrap();
                let correction = store
                    .reserve_organization(
                        run,
                        Stage::Direct,
                        0,
                        60,
                        [1; 32],
                        Some("proposalFolderEvidence"),
                    )
                    .await
                    .unwrap();
                if cost == Some(30) {
                    let Reservation::Reserved(second) = correction else {
                        panic!("expected correction")
                    };
                    assert!(store.mark_possible_send(second).await.unwrap());
                    store
                        .settle_organization(
                            second,
                            true,
                            Some("proposalFolderEvidence"),
                            usage(),
                            None,
                        )
                        .await
                        .unwrap();
                    assert!(matches!(
                        store
                            .reserve_organization(
                                run,
                                Stage::Direct,
                                0,
                                1,
                                [1; 32],
                                Some("proposalFolderEvidence")
                            )
                            .await
                            .unwrap(),
                        Reservation::Unavailable
                    ));
                } else {
                    assert!(matches!(correction, Reservation::BudgetExceeded));
                    if cost.is_none() {
                        assert!(matches!(
                            store
                                .reserve_organization(
                                    run,
                                    Stage::Direct,
                                    0,
                                    1,
                                    [1; 32],
                                    Some("proposalFolderEvidence")
                                )
                                .await
                                .unwrap(),
                            Reservation::Unavailable
                        ));
                    }
                }
            }
        });
    }

    #[test]
    fn organization_attempts_use_shared_marker_settlement_and_restart_accounting() {
        tauri::async_runtime::block_on(async {
            use crate::persistence::{attempts::settle_attempt, runs::Usage};
            let directory = Directory::new();
            let store = Store::start(&directory.0).unwrap();
            let attempt = uuid::Uuid::new_v4();
            let pending = uuid::Uuid::new_v4();
            let process = store.process.to_string();
            store.write(move |transaction| {
                transaction.execute_batch(
                    "INSERT INTO workspaces(id, root_key, label, created_at, last_opened_at)
                     VALUES ('workspace', X'01', 'Example', 1, 1);
                     INSERT INTO discovery_runs(id, workspace_id, started_at, finished_at, status, examined, unavailable, file_count)
                     VALUES (1, 'workspace', 1, 1, 'complete', 0, 0, 0);"
                )?;
                transaction.execute(
                    "INSERT INTO organization_runs(id, workspace_id, scan_id, process_id, state, budget_nanos, manifest_json, started_at)
                     VALUES ('org', 'workspace', 1, ?1, 'running', 50000000, '{}', 1)", [&process],
                )?;
                for (ordinal, id) in [attempt, pending].into_iter().enumerate() {
                    let step = format!("step-{ordinal}");
                    transaction.execute(
                        "INSERT INTO organization_steps(id, run_id, kind, ordinal, state)
                         VALUES (?1, 'org', 'assign', ?2, 'claimed')", rusqlite::params![step, ordinal as i64],
                    )?;
                    transaction.execute(
                        "INSERT INTO inference_attempts(id, organization_step_id, attempt_no, transport_state, accounting_state, reserve_nanos, pricing_revision, reserved_at)
                         VALUES (?1, ?2, 1, 'reserved', 'outstanding', 5000000, 'test', 1)",
                        rusqlite::params![id.to_string(), step],
                    )?;
                }
                Ok(())
            }).await.unwrap();
            assert!(store.mark_possible_send(attempt).await.unwrap());
            assert!(!store.mark_possible_send(attempt).await.unwrap());
            assert!(store.mark_possible_send(pending).await.unwrap());
            store
                .write(move |transaction| {
                    let usage = Usage {
                        input: 300,
                        output: 20,
                        cached: Some(0),
                        reasoning: Some(0),
                        cost: 40_000,
                        upper_estimate: false,
                    };
                    assert!(settle_attempt(
                        transaction,
                        &attempt.to_string(),
                        4,
                        true,
                        Some("invalidJson"),
                        Some(&usage)
                    )?);
                    assert!(!settle_attempt(
                        transaction,
                        &attempt.to_string(),
                        5,
                        true,
                        None,
                        Some(&usage)
                    )?);
                    transaction.execute(
                        "UPDATE organization_steps SET state = 'failed' WHERE id = 'step-0'",
                        [],
                    )?;
                    let estimate: i64 = transaction.query_row(
                        "SELECT amount FROM admission_estimates",
                        [],
                        |row| row.get(0),
                    )?;
                    assert_eq!(estimate, 40_000);
                    Ok(())
                })
                .await
                .unwrap();
            // The Store owns the process lock until its writer exits.
            drop(store);
            let database = directory.0.join("movroot.sqlite3");
            let mut connection = Connection::open(database).unwrap();
            recover(&mut connection).unwrap();
            let states: (String, String, String, i64) = connection.query_row(
                "SELECT r.state, s.state, a.transport_state, a.reserve_nanos
                 FROM inference_attempts a JOIN organization_steps s ON s.id = a.organization_step_id
                 JOIN organization_runs r ON r.id = s.run_id
                 WHERE a.id = ?1 AND a.accounting_state = 'outstanding'",
                [pending.to_string()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            ).unwrap();
            assert_eq!(
                states,
                (
                    "interrupted".into(),
                    "interrupted".into(),
                    "interrupted".into(),
                    5_000_000
                )
            );
        });
    }

    fn check_recovery(version: usize, transport: &str, accounting: &str) {
        let directory = Directory::new();
        std::fs::create_dir_all(&directory.0).unwrap();
        {
            let mut connection = Connection::open(directory.0.join("movroot.sqlite3")).unwrap();
            migrate(&mut connection, &MIGRATIONS[..version]).unwrap();
            connection.execute_batch(
                "INSERT INTO workspaces(id, root_key, label, created_at, last_opened_at)
                   VALUES ('workspace', X'01', 'Example', 1, 1);
                 INSERT INTO files(id, workspace_id, object_key, name_key, display_name, last_seen_at)
                   VALUES ('file', 'workspace', X'01', X'02', 'example.txt', 1);
                 INSERT INTO file_versions(id, file_id, revision, stat_stamp, preparation_suffix, observed_at)
                   VALUES ('version', 'file', 1, X'01', 'txt', 1);
                 INSERT INTO analysis_profiles VALUES ('profile', 'meta', 'ember', 'file_semantic_v1', 1);
                 INSERT INTO analysis_runs(id, workspace_id, profile_id, process_id, state, budget_nanos, requested_image_mode, started_at)
                   VALUES ('run', 'workspace', 'profile', 'old-process', 'running', 10000000, 'prepared', 1);
                 UPDATE analysis_runs SET rowid = 42 WHERE id = 'run';
                 INSERT INTO analysis_run_items(id, run_id, file_version_id, ordinal, representation, state)
                   VALUES ('item', 'run', 'version', 0, 'standard', 'claimed');
                 INSERT INTO inference_attempts(rowid, id, run_item_id, attempt_no, transport_state, accounting_state, reserve_nanos, pricing_revision, reserved_at)
                   VALUES (58, 'attempt', 'item', 1, 'reserved', 'outstanding', 2912000, 'v1', 1);
                 INSERT INTO inference_attempts(rowid, id, run_item_id, attempt_no, transport_state, accounting_state, reserve_nanos,
                     input_tokens, output_tokens, estimated_nanos, pricing_revision, reserved_at, dispatched_at, settled_at)
                   VALUES (59, 'reply', 'item', 2, 'reply', 'reconciled', 2912000, 200, 30, 35000, 'v1', 2, 3, 4);
                 INSERT INTO analysis_results VALUES ('result', 'version', 'profile', 'standard', 'reply',
                     'published', 'text', '{}', '{}', 4, 5);"
            ).unwrap();
        }
        let (_lock, connection) = open(&directory.0).unwrap();
        let states: (String, String, String, String, i64) = connection
            .query_row(
                "SELECT r.state, i.state, a.transport_state, a.accounting_state, a.reserve_nanos
               FROM analysis_runs r JOIN analysis_run_items i ON i.run_id = r.id
               JOIN inference_attempts a ON a.run_item_id = i.id WHERE a.id = 'attempt'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            states,
            (
                "interrupted".into(),
                "interrupted".into(),
                transport.into(),
                accounting.into(),
                2_912_000
            )
        );
        let rowid: i64 = connection
            .query_row("SELECT rowid FROM analysis_runs", [], |row| row.get(0))
            .unwrap();
        let attempt_rowid: i64 = connection.query_row(
            "SELECT rowid FROM inference_attempts WHERE id = 'attempt' AND organization_step_id IS NULL",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(attempt_rowid, 58);
        let historical_cost: (i64, i64, i64, i64) = connection.query_row(
            "SELECT a.rowid, a.input_tokens, a.output_tokens, e.amount
             FROM analysis_results r JOIN inference_attempts a ON a.id = r.source_attempt_id
             JOIN admission_estimates e ON e.process_id = 'old-process'
             WHERE r.id = 'result' AND a.organization_step_id IS NULL AND a.estimated_nanos = 35000",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        ).unwrap();
        assert_eq!(historical_cost, (59, 200, 30, 35_000));
        assert_eq!(rowid, 42);
    }
}

pub(crate) mod execution;
pub(crate) mod organization;

pub(crate) mod search;
