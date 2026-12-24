#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod proxy;
mod tray;

fn main() {
    let log = kicooper::runtime_log::RuntimeLog::default();
    tauri::Builder::default()
        .manage(proxy::DesktopProxy::new(log.clone()))
        .manage(log)
        .setup(tray::setup)
        .invoke_handler(tauri::generate_handler![
            tray::hide_proxy,
            tray::quit_proxy,
            proxy::proxy_action,
            proxy::login::browser_login,
            proxy::save_kiro_extension,
            proxy::proxy_app_identity,
            proxy::proxy_account_usage,
            proxy::proxy_logs,
            proxy::proxy_secret,
            proxy::import_cc_switch,
            proxy::proxy_text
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
