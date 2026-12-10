use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::schema::{configure_connection_pragmas, init_schema};

type WriteFn = Box<dyn FnOnce(&mut Connection) -> Result<serde_json::Value> + Send + 'static>;

struct WriteJob {
    f: WriteFn,
    tx: oneshot::Sender<Result<serde_json::Value>>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeltaEvent {
    pub kind: String,
    pub payload: serde_json::Value,
    pub timestamp_ms: i64,
}

#[derive(Clone)]
pub struct OrderixDb {
    db_path: PathBuf,
    readers: Arc<Vec<Mutex<Connection>>>,
    next_reader: Arc<AtomicUsize>,
    write_tx: mpsc::Sender<WriteJob>,
    delta_tx: broadcast::Sender<DeltaEvent>,
}

impl OrderixDb {
    pub fn open(db_path: impl AsRef<Path>, reader_count: usize) -> Result<Self> {
        let db_path = db_path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let had_existing_db = db_path.exists()
            && std::fs::metadata(&db_path)
                .map(|m| m.len() > 0)
                .unwrap_or(false);

        // Primary writer connection initializes WAL + schema + v6 migrations once
        let mut writer_conn = Connection::open(&db_path)
            .with_context(|| format!("failed opening {}", db_path.display()))?;
        let tier = orderix_db::detect_ram_tier();
        orderix_db::configure_connection_pragmas(&writer_conn, false, tier)?;
        let existing_ver: i64 =
            writer_conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if existing_ver > orderix_db::LATEST_SCHEMA_VERSION {
            anyhow::bail!(
                "Database schema version {} is newer than supported {}",
                existing_ver,
                orderix_db::LATEST_SCHEMA_VERSION
            );
        }
        // Snapshot pre-existing databases before schema initialization or migrations mutate tables.
        if had_existing_db
            && existing_ver < orderix_db::LATEST_SCHEMA_VERSION
            && let Some(backup_dir) = db_path.parent().map(|p| p.join("backups"))
        {
            orderix_db::create_pre_upgrade_snapshot(&writer_conn, &backup_dir)?;
        }
        init_schema(&writer_conn)?;
        orderix_db::migrate_to_v6(&mut writer_conn, None)?;

        let count = reader_count.max(4);
        let mut readers = Vec::with_capacity(count);
        for _ in 0..count {
            let r = Connection::open_with_flags(
                &db_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            configure_connection_pragmas(&r, true)?;
            readers.push(Mutex::new(r));
        }

        let (write_tx, mut write_rx) = mpsc::channel::<WriteJob>(4096);
        let (delta_tx, _) = broadcast::channel::<DeltaEvent>(1024);

        // Single serialized write-actor thread: eliminates SQLITE_BUSY across 10+ terminals
        std::thread::Builder::new()
            .name("orderix-sqlite-writer".to_string())
            .spawn(move || {
                while let Some(job) = write_rx.blocking_recv() {
                    let res = (job.f)(&mut writer_conn);
                    let _ = job.tx.send(res);
                }
            })?;

        Ok(Self {
            db_path,
            readers: Arc::new(readers),
            next_reader: Arc::new(AtomicUsize::new(0)),
            write_tx,
            delta_tx,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn subscribe_deltas(&self) -> broadcast::Receiver<DeltaEvent> {
        self.delta_tx.subscribe()
    }

    pub fn emit_delta(&self, kind: impl Into<String>, payload: serde_json::Value) {
        let ts = chrono::Utc::now().timestamp_millis();
        let _ = self.delta_tx.send(DeltaEvent {
            kind: kind.into(),
            payload,
            timestamp_ms: ts,
        });
    }

    pub fn read<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        let idx = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        let guard = self.readers[idx]
            .lock()
            .map_err(|_| anyhow::anyhow!("reader mutex poisoned"))?;
        f(&guard)
    }

    pub async fn write<F>(&self, f: F) -> Result<serde_json::Value>
    where
        F: FnOnce(&mut Connection) -> Result<serde_json::Value> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        self.write_tx
            .send(WriteJob { f: Box::new(f), tx })
            .await
            .map_err(|_| anyhow::anyhow!("sqlite write actor shut down"))?;
        rx.await
            .map_err(|_| anyhow::anyhow!("sqlite write actor dropped reply"))?
    }

    pub async fn checkpoint_and_verify(&self) -> Result<String> {
        self.write(|conn| {
            conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
            let status: String = conn.query_row("PRAGMA integrity_check;", [], |r| r.get(0))?;
            Ok(serde_json::json!({ "integrity": status }))
        })
        .await
        .map(|v| v["integrity"].as_str().unwrap_or("unknown").to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::unwrap_used, clippy::expect_used)]
    #[test]
    fn open_backs_up_existing_db_before_running_migrations() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("orderix.db");
        {
            let conn = Connection::open(&db_path).expect("seed pre-upgrade db");
            conn.execute_batch(
                "CREATE TABLE products (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    price REAL NOT NULL DEFAULT 10.0
                );
                INSERT INTO products (id, name, price) VALUES ('p-pre', 'Turkish Coffee', 25.0);
                PRAGMA user_version = 500;",
            )
            .expect("seed rows");
        }

        let db = OrderixDb::open(&db_path, 4).expect("OrderixDb::open upgrades cleanly");
        let uv: i64 = db
            .read(|c| Ok(c.pragma_query_value(None, "user_version", |r| r.get(0))?))
            .expect("read user_version");
        assert_eq!(uv, orderix_db::LATEST_SCHEMA_VERSION);

        let backups_dir = tmp.path().join("backups");
        let snaps: Vec<PathBuf> = std::fs::read_dir(&backups_dir)
            .expect("backups dir created")
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("db"))
            .collect();
        assert_eq!(snaps.len(), 1, "expected 1 pre-migration snapshot");

        let snap_conn = Connection::open(&snaps[0]).expect("open snapshot");
        let snap_uv: i64 = snap_conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("snapshot user_version");
        assert_eq!(snap_uv, 500, "snapshot must reflect pre-migration state");
        let prod_name: String = snap_conn
            .query_row("SELECT name FROM products WHERE id = 'p-pre'", [], |r| {
                r.get(0)
            })
            .expect("snapshot preserves row data");
        assert_eq!(prod_name, "Turkish Coffee");
    }
}
