use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::DbResult;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusEvent {
    pub event_uuid: String,
    pub event_type: String,
    pub aggregate_type: String,
    pub aggregate_id: String,
    pub branch_id: String,
    pub terminal_id: String,
    pub payload_json: serde_json::Value,
    pub created_at_ms: i64,
}

pub fn emit_event(
    conn: &Connection,
    event_type: &str,
    aggregate_type: &str,
    aggregate_id: &str,
    branch_id: &str,
    terminal_id: &str,
    payload: &serde_json::Value,
) -> DbResult<BusEvent> {
    let event_uuid = Uuid::new_v4().to_string();
    let created_at_ms = chrono::Utc::now().timestamp_millis();
    let payload_str = serde_json::to_string(payload)?;
    conn.execute(
        "INSERT INTO event_bus_log (event_uuid, event_type, aggregate_type, aggregate_id, branch_id, terminal_id, payload_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            event_uuid,
            event_type,
            aggregate_type,
            aggregate_id,
            branch_id,
            terminal_id,
            payload_str,
            created_at_ms
        ],
    )?;
    Ok(BusEvent {
        event_uuid,
        event_type: event_type.to_string(),
        aggregate_type: aggregate_type.to_string(),
        aggregate_id: aggregate_id.to_string(),
        branch_id: branch_id.to_string(),
        terminal_id: terminal_id.to_string(),
        payload_json: payload.clone(),
        created_at_ms,
    })
}

pub fn list_recent_events(conn: &Connection, limit: usize) -> DbResult<Vec<BusEvent>> {
    let mut stmt = conn.prepare(
        "SELECT event_uuid, event_type, aggregate_type, aggregate_id, branch_id, terminal_id, payload_json, created_at_ms
         FROM event_bus_log ORDER BY event_id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |r| {
        let payload_str: String = r.get(6)?;
        let payload_json = serde_json::from_str(&payload_str).unwrap_or(serde_json::Value::Null);
        Ok(BusEvent {
            event_uuid: r.get(0)?,
            event_type: r.get(1)?,
            aggregate_type: r.get(2)?,
            aggregate_id: r.get(3)?,
            branch_id: r.get(4)?,
            terminal_id: r.get(5)?,
            payload_json,
            created_at_ms: r.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
