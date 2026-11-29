pub(crate) mod catalog;
pub(crate) mod history;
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
    connection.pragma_update(None, "foreign_keys", true)?;
    migrate(&mut connection, MIGRATIONS)?;
    connection.pragma_update(None, "journal_mode", "DELETE")?;
    recover(&mut connection)?;
    Ok((lock, connection))
}

fn migrate(connection: &mut Connection, migrations: &[&str]) -> Result<()> {
    loop {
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

fn recover(connection: &mut Connection) -> Result<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let recovered_at = now();
    transaction.execute(
        "UPDATE inference_attempts SET transport_state = 'interrupted', settled_at = ?1
         WHERE transport_state IN ('reserved', 'possibleSend')",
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
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) struct Directory(pub(super) std::path::PathBuf);

    impl Directory {
        pub(super) fn new() -> Self {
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
            let (_lock, connection) = open(&directory.0).unwrap();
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
            assert!(matches!(open(&directory.0), Err(Error::Busy)));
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
    fn recovery_retains_attempt_reserve_and_marks_work_interrupted() {
        let directory = Directory::new();
        {
            let (_lock, connection) = open(&directory.0).unwrap();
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
                 INSERT INTO analysis_run_items(id, run_id, file_version_id, ordinal, representation, state)
                   VALUES ('item', 'run', 'version', 0, 'standard', 'claimed');
                 INSERT INTO inference_attempts(id, run_item_id, attempt_no, transport_state, accounting_state, reserve_nanos, pricing_revision, reserved_at)
                   VALUES ('attempt', 'item', 1, 'reserved', 'outstanding', 2912000, 'v1', 1);"
            ).unwrap();
        }
        let (_lock, connection) = open(&directory.0).unwrap();
        let states: (String, String, String, String, i64) = connection
            .query_row(
                "SELECT r.state, i.state, a.transport_state, a.accounting_state, a.reserve_nanos
               FROM analysis_runs r JOIN analysis_run_items i ON i.run_id = r.id
               JOIN inference_attempts a ON a.run_item_id = i.id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(
            states,
            (
                "interrupted".into(),
                "interrupted".into(),
                "interrupted".into(),
                "outstanding".into(),
                2_912_000
            )
        );
    }
}
