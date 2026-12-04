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

        // Primary writer connection initializes WAL + schema + v6 migrations once
        let mut writer_conn = Connection::open(&db_path)
            .with_context(|| format!("failed opening {}", db_path.display()))?;
        init_schema(&writer_conn)?;
        let tier = orderix_db::detect_ram_tier();
        orderix_db::configure_connection_pragmas(&writer_conn, false, tier)?;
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
