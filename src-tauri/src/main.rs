#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use orderix_core::db::OrderixDb;
use orderix_core::discovery::register_mdns_hub;
use orderix_core::replication::NodeTopologyRole;
use orderix_core::server::{AppState, start_unified_servers};
use tracing_subscriber::EnvFilter;

fn resolve_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ORDERIX_DATA_DIR") {
        return PathBuf::from(custom);
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("OrderiX");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("orderix");
    }
    PathBuf::from(".orderix-data")
}

#[tauri::command]
fn get_core_ports() -> serde_json::Value {
    serde_json::json!({
        "api": 3001,
        "kds": 3002,
        "pwa": 3003,
        "sentinel": 3009
    })
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let data_dir = resolve_data_dir();
    let db_path = data_dir.join("orderix.db");
    let role = match std::env::var("ORDERIX_TOPOLOGY_ROLE").as_deref() {
        Ok("thin_client") => NodeTopologyRole::ThinClient,
        Ok("warm_standby") => NodeTopologyRole::WarmStandby,
        _ => NodeTopologyRole::PrimaryHub,
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed creating tokio runtime");

    let db = OrderixDb::open(&db_path, 12).expect("failed opening orderix.db");
    let state = AppState::new(db, data_dir.clone(), role).expect("failed initializing core state");

    let _mdns = register_mdns_hub("OrderiX-POS-Hub", 3001, "primary").ok();
    let db_path_for_worker = db_path.clone();
    rt.block_on(async move {
        orderix_core::security::start_api_worker_supervisor(&db_path_for_worker);
        start_unified_servers(state, [0, 0, 0, 0])
            .await
            .expect("failed starting OrderiX Core servers (:3001, :3002, :3003, :3009)");
    });

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_core_ports])
        .build(tauri::generate_context!())
        .expect("error building OrderiX desktop shell")
        .run(|_app_handle, event| {
            if matches!(event, tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }) {
                orderix_core::security::stop_api_worker();
            }
        });
}
