use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use mai_core::ports::PortError;
use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::catalog_lock::CatalogLock;
use crate::schema::{configure_connection, open_and_init, open_locked_connection, InitMode};

const MAX_BUSY_RETRIES: usize = 5;
const RETRY_BUDGET: Duration = Duration::from_secs(5);

pub struct DbPool {
    db_path: PathBuf,
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
    reader_cv: Condvar,
    // AC-9: declared LAST, so it is dropped after every connection above (Rust drops fields in
    // declaration order): closing the locked descriptor while SQLite still has the file open in
    // this process would drop SQLite's POSIX locks.
    lock: Arc<CatalogLock>,
}

impl DbPool {
    /// Only with the proof of lock of `mai_runtime::catalog` (spec §A0, item 2; AC-8).
    pub fn open(lock: Arc<CatalogLock>, reader_count: usize, mode: InitMode) -> Result<Self, PortError> {
        let writer_conn = open_and_init(&lock, mode)?;
        let n_readers = reader_count.max(1);
        let mut reader_conns = Vec::with_capacity(n_readers);
        for _ in 0..n_readers {
            let conn = open_locked_connection(&lock, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            configure_connection(&conn)?;
            reader_conns.push(conn);
        }
        Ok(Self {
            db_path: lock.path().to_path_buf(),
            writer: Mutex::new(writer_conn),
            readers: Mutex::new(reader_conns),
            reader_cv: Condvar::new(),
            lock,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn catalog_lock(&self) -> &Arc<CatalogLock> {
        &self.lock
    }

    /// Executes a read-only closure on a pooled `SQLITE_OPEN_READ_ONLY` connection.
    pub fn read<F, T>(&self, mut f: F) -> Result<T, PortError>
    where
        F: FnMut(&Connection) -> Result<T, PortError>,
    {
        struct ReaderGuard<'a> {
            pool: &'a DbPool,
            conn: Option<Connection>,
        }

        impl Drop for ReaderGuard<'_> {
            fn drop(&mut self) {
                if let Some(conn) = self.conn.take() {
                    let mut guard = self.pool.readers.lock().unwrap_or_else(|e| e.into_inner());
                    guard.push(conn);
                    self.pool.reader_cv.notify_one();
                }
            }
        }

        let mut guard = self.readers.lock().unwrap_or_else(|e| e.into_inner());
        let conn = loop {
            if let Some(c) = guard.pop() {
                break c;
            }
            guard = self.reader_cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        };
        drop(guard);

        let reader = ReaderGuard {
            pool: self,
            conn: Some(conn),
        };
        f(reader.conn.as_ref().expect("reader connection present"))
    }

    /// Executes a write closure inside a serialized `BEGIN IMMEDIATE` transaction
    /// with bounded retry (up to 5 attempts within 5s) on `SQLITE_BUSY`/`SQLITE_LOCKED`.
    pub fn write_immediate<F, T>(&self, mut f: F) -> Result<T, PortError>
    where
        F: FnMut(&Connection) -> Result<T, PortError>,
    {
        let conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if !conn.is_autocommit() {
            let _ = conn.execute_batch("ROLLBACK;");
        }

        let start = Instant::now();
        let mut backoff = Duration::from_millis(50);

        for attempt in 0..MAX_BUSY_RETRIES {
            match conn.execute_batch("BEGIN IMMEDIATE;") {
                Ok(()) => break,
                Err(e) if is_busy_or_locked(&e) && attempt + 1 < MAX_BUSY_RETRIES && start.elapsed() < RETRY_BUDGET => {
                    let sleep_for = backoff.min(RETRY_BUDGET.saturating_sub(start.elapsed()));
                    if !sleep_for.is_zero() {
                        thread::sleep(sleep_for);
                    }
                    backoff = (backoff * 2).min(Duration::from_millis(800));
                    continue;
                }
                Err(e) => {
                    return Err(PortError::Storage(format!("BEGIN IMMEDIATE failed: {e}")));
                }
            }
        }

        struct TxGuard<'a> {
            conn: &'a Connection,
            committed: bool,
        }

        impl Drop for TxGuard<'_> {
            fn drop(&mut self) {
                if !self.committed && !self.conn.is_autocommit() {
                    let _ = self.conn.execute_batch("ROLLBACK;");
                }
            }
        }

        let mut guard = TxGuard {
            conn: &conn,
            committed: false,
        };

        let val = f(&conn)?;
        conn.execute_batch("COMMIT;")
            .map_err(|e| PortError::Storage(format!("COMMIT failed: {e}")))?;
        guard.committed = true;
        Ok(val)
    }
}

fn is_busy_or_locked(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}
