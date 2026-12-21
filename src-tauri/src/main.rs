#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;

use std::path::PathBuf;

use orderix_core::db::OrderixDb;
use orderix_core::discovery::register_mdns_hub;
use orderix_core::replication::NodeTopologyRole;
use orderix_core::server::{AppState, start_unified_servers};
use tauri::{Emitter, Manager, WindowEvent};
use tracing_subscriber::EnvFilter;

use crate::ipc::{
    DesktopState, format_startup_error_message, show_app_error_dialog,
    show_native_startup_error_dialog,
};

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
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("orderix");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("orderix");
    }
    PathBuf::from(".orderix-data")
}

/// Apply WebKitGTK rendering guards before Tauri/GTK initializes so Wayland
/// compositors (Hyprland, KDE Plasma, GNOME) and NVIDIA/mixed GPUs do not show
/// blank or frozen DMA-BUF frames.
fn apply_linux_graphics_guards() {
    #[cfg(target_os = "linux")]
    {
        let safe_gl = std::env::args().any(|a| a == "--safe-gl");
        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE")
                .map(|v| v.eq_ignore_ascii_case("wayland"))
                .unwrap_or(false);
        if (is_wayland || safe_gl) && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            // SAFETY: called at the very start of main() before any threads are spawned.
            unsafe {
                std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
            }
        }
        if safe_gl && std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
            // SAFETY: called at the very start of main() before any threads are spawned.
            unsafe {
                std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
            }
        }
    }
}

fn resolve_bind_addr() -> [u8; 4] {
    if std::env::var("ORDERIX_LOCAL_ONLY").as_deref() == Ok("1") {
        return [127, 0, 0, 1];
    }
    if let Ok(raw) = std::env::var("ORDERIX_BIND_HOST") {
        if let Ok(ip) = raw.trim().parse::<std::net::Ipv4Addr>() {
            return ip.octets();
        }
    }
    [0, 0, 0, 0]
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

fn fatal_startup_error(stage: &str, detail: &str, data_dir: &std::path::Path) -> ! {
    let msg = format_startup_error_message(stage, detail, data_dir);
    show_native_startup_error_dialog("OrderiX Startup Error", &msg);
    std::process::exit(1);
}

fn main() {
    apply_linux_graphics_guards();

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

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => fatal_startup_error("tokio_runtime", &err.to_string(), &data_dir),
    };

    let db = match OrderixDb::open(&db_path, 12) {
        Ok(db) => db,
        Err(err) => fatal_startup_error("database_open", &err.to_string(), &data_dir),
    };

    let state = match AppState::new(db.clone(), data_dir.clone(), role) {
        Ok(state) => state,
        Err(err) => fatal_startup_error("core_state", &err.to_string(), &data_dir),
    };

    let bind_addr = resolve_bind_addr();
    let _mdns = if bind_addr == [127, 0, 0, 1] {
        None
    } else {
        register_mdns_hub("OrderiX-POS-Hub", 3001, "primary").ok()
    };
    if let Err(err) = rt.block_on(async move { start_unified_servers(state, bind_addr).await }) {
        fatal_startup_error("server_bind", &err.to_string(), &data_dir);
    }

    let desktop_state = DesktopState::new(db, data_dir.clone());

    match tauri::Builder::default()
        .manage(desktop_state)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .on_menu_event(|app, event| {
            let id = event.id().as_ref().to_string();
            let _ = app.emit("menu-action", id);
        })
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Resized(_)) && window.label() == "main" {
                let is_maximized = window.is_maximized().unwrap_or(false);
                let is_full_screen = window.is_fullscreen().unwrap_or(false);
                let _ = window.app_handle().emit(
                    "window-state-changed",
                    serde_json::json!({
                        "isMaximized": is_maximized,
                        "isFullScreen": is_full_screen
                    }),
                );
            }
        })
        .invoke_handler(tauri::generate_handler![
            ipc::get_core_ports,
            ipc::desktop_get_app_info,
            ipc::desktop_get_status,
            ipc::desktop_window_action,
            ipc::desktop_get_window_state,
            ipc::desktop_window_ready,
            ipc::desktop_get_application_menu,
            ipc::desktop_set_application_menu_locale,
            ipc::desktop_open_application_menu,
            ipc::desktop_rasterize_print_document,
            ipc::desktop_rasterize_kot_document,
            ipc::desktop_backup_database,
            ipc::desktop_restore_backup,
            ipc::desktop_get_master_pin_status,
            ipc::desktop_get_settings,
            ipc::desktop_set_setting,
            ipc::desktop_set_theme_effective,
            ipc::desktop_get_log_tail,
            ipc::desktop_report_renderer_error,
            ipc::desktop_open_whatsapp_share,
            ipc::desktop_get_update_status,
            ipc::desktop_check_for_updates,
            ipc::desktop_restart_and_install,
            ipc::desktop_get_beta_channel,
            ipc::desktop_set_beta_channel,
            ipc::desktop_get_kds_info,
            ipc::desktop_open_kds_window,
            ipc::desktop_get_printers,
            ipc::desktop_save_printer,
            ipc::desktop_get_daily_summary,
            ipc::desktop_db_health_check,
            ipc::desktop_db_apply_safe_fixes,
            ipc::desktop_db_initialize,
        ])
        .build(tauri::generate_context!())
    {
        Ok(app) => {
            app.run(|_app_handle, _event| {});
        }
        Err(err) => {
            let err_str = err.to_string();
            tracing::error!(error = %err_str, "Tauri WebView2 shell failed; activating Layer 1 browser kiosk rescue");
            let msg = format_startup_error_message("webview_shell", &err_str, &data_dir);
            if let Ok(dialog_app) = tauri::Builder::default()
                .plugin(tauri_plugin_dialog::init())
                .build(tauri::generate_context!())
            {
                show_app_error_dialog(
                    &dialog_app.handle().clone(),
                    "OrderiX Desktop Shell Warning",
                    &msg,
                );
            } else {
                show_native_startup_error_dialog("OrderiX Desktop Shell Warning", &msg);
            }
            launch_system_browser_kiosk("http://127.0.0.1:3001");
            rt.block_on(async {
                let _ = tokio::signal::ctrl_c().await;
            });
        }
    }
}
