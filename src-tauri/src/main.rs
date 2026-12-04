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

/// Layer 1 Plan B rescue: if WebView2 / native window fails to initialize, open system browser in --app kiosk mode.
fn launch_system_browser_kiosk(url: &str) {
    let app_arg = format!("--app={url}");
    #[cfg(target_os = "windows")]
    let candidates: &[(&str, &[&str])] = &[
        ("msedge", &[&app_arg]),
        ("chrome", &[&app_arg]),
        ("cmd", &["/C", "start", "", url]),
    ];
    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str])] = &[("open", &[url])];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let candidates: &[(&str, &[&str])] = &[
        ("google-chrome", &[&app_arg]),
        ("chromium", &[&app_arg]),
        ("xdg-open", &[url]),
    ];

    for (bin, args) in candidates {
        if std::process::Command::new(bin).args(*args).spawn().is_ok() {
            tracing::warn!(
                browser = bin,
                url,
                "launched Layer 1 system-browser kiosk rescue"
            );
            return;
        }
    }
    tracing::error!(url, "failed launching system-browser kiosk fallback");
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

    let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        tracing::error!("failed creating tokio runtime");
        return;
    };

    let Ok(db) = OrderixDb::open(&db_path, 12) else {
        tracing::error!(path = %db_path.display(), "failed opening orderix.db");
        return;
    };
    let Ok(state) = AppState::new(db, data_dir.clone(), role) else {
        tracing::error!("failed initializing core state");
        return;
    };

    let _mdns = register_mdns_hub("OrderiX-POS-Hub", 3001, "primary").ok();
    if let Err(err) = rt.block_on(async move { start_unified_servers(state, [0, 0, 0, 0]).await }) {
        tracing::error!(error = %err, "failed starting OrderiX Core servers");
        return;
    }

    match tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_core_ports])
        .build(tauri::generate_context!())
    {
        Ok(app) => {
            app.run(|_app_handle, _event| {});
        }
        Err(err) => {
            tracing::error!(error = %err, "Tauri WebView2 shell failed; activating Layer 1 browser kiosk rescue");
            launch_system_browser_kiosk("http://127.0.0.1:3001");
            rt.block_on(async {
                let _ = tokio::signal::ctrl_c().await;
            });
        }
    }
}
