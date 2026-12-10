#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use orderix_iroh::OrderixIrohNode;
use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OwnerStatus {
    version: String,
    iroh_enabled: bool,
}

#[tauri::command]
fn get_owner_status() -> OwnerStatus {
    OwnerStatus {
        version: env!("CARGO_PKG_VERSION").to_string(),
        iroh_enabled: true,
    }
}

#[tauri::command]
async fn verify_iroh_ticket(ticket: String) -> Result<serde_json::Value, String> {
    let decoded = OrderixIrohNode::decode_ticket(&ticket).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "valid": true, "ticket": decoded }))
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let data_dir = std::env::var("HOME")
        .map(|h| PathBuf::from(h).join(".config").join("orderix-owner"))
        .unwrap_or_else(|_| PathBuf::from(".orderix-owner"));
    let _ = std::fs::create_dir_all(&data_dir);

    if let Err(err) = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_owner_status,
            verify_iroh_ticket
        ])
        .run(tauri::generate_context!())
    {
        tracing::error!(error = %err, "error running OrderiX Owner Desktop");
        std::process::exit(1);
    }
}
