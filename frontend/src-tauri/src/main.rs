#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cc_switch;
mod cli_account;
mod gateway;
mod proxy;
mod tray;
use gateway::{read_gateway, start_gateway, DesktopGateway};
use tauri::{PhysicalPosition, PhysicalSize, WebviewWindow};

#[tauri::command]
async fn current_cli_account() -> Result<serde_json::Value, String> {
    cli_account::current().await
}

#[tauri::command]
fn drag_dock(window: WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|error| error.to_string())
}

/// Keep the dock at the same screen coordinate as the space above it opens.
#[tauri::command]
fn fit_dock(window: WebviewWindow, expanded: bool) -> Result<(), String> {
    if !tray::legacy(&window) {
        return Ok(());
    }
    position_dock(&window, expanded, false).map_err(|error| error.to_string())
}

fn position_dock(window: &WebviewWindow, expanded: bool, initial: bool) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()?.or(window.primary_monitor()?) else {
        return Ok(());
    };
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let (width, height) = if expanded { (732., 642.) } else { (504., 108.) };
    let size = PhysicalSize::new(
        ((width * scale).round() as u32).min(area.size.width),
        ((height * scale).round() as u32).min(area.size.height),
    );
    let max_x = area.position.x + (area.size.width - size.width) as i32;
    let max_y = area.position.y + (area.size.height - size.height) as i32;
    let (x, y) = if initial {
        (area.position.x + ((area.size.width - size.width) / 2) as i32, max_y)
    } else {
        let old_size = window.outer_size()?;
        if old_size == size { return Ok(()); }
        let old = window.outer_position()?;
        let x = old.x + (old_size.width as i32 - size.width as i32) / 2;
        let y = old.y + old_size.height as i32 - size.height as i32;
        (x.clamp(area.position.x, max_x), y.clamp(area.position.y, max_y))
    };
    window.set_size(size)?;
    window.set_position(PhysicalPosition::new(x, y))
}

fn main() {
    tauri::Builder::default()
        .manage(DesktopGateway::default())
        .manage(proxy::DesktopProxy::default())
        .setup(tray::setup)
        .invoke_handler(tauri::generate_handler![
            tray::set_proxy_view,
            tray::hide_proxy,
            tray::quit_proxy,
            proxy::proxy_action,
            proxy::proxy_secret,
            proxy::proxy_text,
            fit_dock,
            drag_dock,
            read_gateway,
            gateway::manage_gateway,
            gateway::discover_models,
            gateway::diagnose_gateway,
            start_gateway,
            gateway::stop_gateway,
            gateway::save_model_mapping,
            gateway::import_cc_switch,
            current_cli_account
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Kicooper desktop")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                tray::reopen(_app);
            }
        });
}
