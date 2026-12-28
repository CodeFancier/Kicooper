use std::{
    sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    time::Duration,
};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    App, AppHandle, Manager, PhysicalPosition, PhysicalRect, PhysicalSize, Rect, WebviewWindow,
    WindowEvent,
};

const TRAY_ID: &str = "kicooper";

#[derive(Default)]
struct Popup {
    has_tray: bool,
    revision: AtomicU64,
    visible_at_press: AtomicBool,
}

impl Popup {
    // A blur can close the popup before button-up, especially on a long press.
    fn toggle_on_release(&self, button: MouseButtonState, visible: bool) -> Option<bool> {
        self.revision.fetch_add(1, SeqCst);
        match button {
            MouseButtonState::Down => {
                self.visible_at_press.store(visible, SeqCst);
                None
            }
            MouseButtonState::Up => Some(!self.visible_at_press.swap(false, SeqCst) && !visible),
        }
    }
}

// Mirror the two curved inlets around the center of the 44 px template.
fn logo_contains(x: f32, y: f32) -> bool {
    let y = (y - 22.).abs();
    let bend = |start: f32| {
        let t = ((x - start) / 15.).clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let inner = 6. - 8. * bend(4.);
    let outer = 14. - 8. * bend(6.);
    let pipe = (4.0..=40.0).contains(&x) && (inner..=outer).contains(&y);

    // A raised collar with a transparent curved inset replaces the metal shading.
    let dx = (x - 23.5 - y * y / 48.).abs();
    let collar = (dx - 1.25).max(0.).hypot((y - 4.75).max(0.));
    (pipe || collar <= 3.25) && collar >= 0.75
}

// AppKit tints the alpha mask. Supersample the curves and the narrow collar.
fn template() -> Image<'static> {
    let mut rgba = Vec::with_capacity(44 * 44 * 4);
    for row in 0..44 {
        for column in 0..44 {
            let mut covered = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = column as f32 + (sx as f32 + 0.5) / 4.;
                    let y = row as f32 + (sy as f32 + 0.5) / 4.;
                    covered += u16::from(logo_contains(x, y));
                }
            }
            let alpha = ((covered * 255 + 8) / 16) as u8;
            rgba.extend_from_slice(&[0, 0, 0, alpha]);
        }
    }
    Image::new_owned(rgba, 44, 44)
}

type Frame = PhysicalRect<i32, u32>;
type Point = PhysicalPosition<i32>;

fn anchor(rect: Rect) -> Option<Point> {
    // Tauri's native tray event and rect() both report physical pixels.
    let pos = rect.position.to_physical::<i32>(1.);
    let size = rect.size.to_physical::<u32>(1.);
    (size.width > 0 && size.height > 0).then(|| {
        Point::new(
            pos.x + (size.width / 2) as i32,
            pos.y + (size.height / 2) as i32,
        )
    })
}

fn tray_anchor(app: &AppHandle) -> Option<Point> {
    anchor(app.tray_by_id(TRAY_ID)?.rect().ok()??)
}

fn popup_frame(area: &Frame, scale: f64, anchor: Option<Point>) -> Frame {
    let size = PhysicalSize::new(
        ((440. * scale).round() as u32).min(area.size.width),
        ((600. * scale).round() as u32).min(area.size.height),
    );
    let free_x = (area.size.width - size.width) as i32;
    let free_y = (area.size.height - size.height) as i32;
    let Point { x, y } = area.position;
    let position = match anchor {
        Some(point) => {
            let gap = (6. * scale).round() as i32;
            let dx = gap.min(free_x / 2);
            let dy = gap.min(free_y / 2);
            let top = point.y < y + area.size.height as i32 / 2;
            Point::new(
                (point.x - size.width as i32 / 2).clamp(x + dx, x + free_x - dx),
                if top { y + dy } else { y + free_y - dy },
            )
        }
        None => Point::new(x + free_x / 2, y + free_y / 2),
    };
    Frame { position, size }
}

fn position_popup(window: &WebviewWindow, anchor: Option<Point>) -> tauri::Result<()> {
    let screen = anchor.and_then(|point| {
        window.available_monitors().ok()?.into_iter().find(|m| {
            let pos = m.position();
            (pos.x..pos.x + m.size().width as i32).contains(&point.x)
                && (pos.y..pos.y + m.size().height as i32).contains(&point.y)
        })
    });
    let Some(screen) = screen
        .or(window.current_monitor()?)
        .or(window.primary_monitor()?)
    else {
        return window.center();
    };
    let scale = screen.scale_factor();
    let frame = popup_frame(screen.work_area(), scale, anchor);
    if cfg!(target_os = "macos") {
        // NSWindow accepts points, including when moving between displays with different scales.
        window.set_size(frame.size.to_logical::<f64>(scale))?;
        window.set_position(frame.position.to_logical::<f64>(scale))
    } else {
        window.set_size(frame.size)?;
        window.set_position(frame.position)
    }
}

fn show(window: &WebviewWindow, anchor: Option<Point>) -> tauri::Result<()> {
    window.state::<Popup>().revision.fetch_add(1, SeqCst);
    if window.is_minimized().unwrap_or(false) {
        window.unminimize()?;
    }
    if position_popup(window, anchor).is_err() {
        // Some compositors do not allow clients to position their own windows.
        let _ = window.center();
    }
    window.show()?;
    window.set_focus()
}

fn hide(window: &WebviewWindow) -> tauri::Result<()> {
    let popup = window.state::<Popup>();
    popup.revision.fetch_add(1, SeqCst);
    #[cfg(target_os = "macos")]
    if !popup.has_tray {
        // Without a status item the user can still reopen the app from the Dock.
        return window.app_handle().hide();
    }
    // Linux panels can silently omit AppIndicator icons. Keep a taskbar restore path.
    if !popup.has_tray || cfg!(target_os = "linux") {
        window.minimize()
    } else {
        window.hide()
    }
}

fn on_window_event(window: &WebviewWindow, event: &WindowEvent) {
    let popup = window.state::<Popup>();
    if !popup.has_tray {
        return;
    }
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            let _ = hide(window);
        }
        WindowEvent::Focused(true) => {
            popup.revision.fetch_add(1, SeqCst);
        }
        WindowEvent::Focused(false) => {
            // Defer transient focus loss from native controls and status-item presses.
            // Hide the existing webview instead of discarding an unfinished form.
            let ticket = popup.revision.fetch_add(1, SeqCst) + 1;
            let window = window.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(180)).await;
                let app = window.app_handle().clone();
                let _ = app.run_on_main_thread(move || {
                    if window.state::<Popup>().revision.load(SeqCst) == ticket
                        && window.is_visible().unwrap_or(false)
                        && !window.is_focused().unwrap_or(true)
                        && !window.is_minimized().unwrap_or(true)
                    {
                        let _ = hide(&window);
                    }
                });
            });
        }
        _ => {}
    }
}

fn tray_click(tray: &TrayIcon, event: TrayIconEvent) {
    let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state,
        rect,
        ..
    } = event
    else {
        return;
    };
    let Some(window) = tray.app_handle().get_webview_window("main") else {
        return;
    };
    let visible = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    match window
        .state::<Popup>()
        .toggle_on_release(button_state, visible)
    {
        None => {}
        Some(true) => {
            let _ = show(&window, anchor(rect));
        }
        Some(false) => {
            let _ = hide(&window);
        }
    }
}

pub(crate) fn reopen(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = show(&window, tray_anchor(app));
    }
}

fn install(app: &App) -> tauri::Result<TrayIcon> {
    let open = MenuItem::with_id(app, "proxy.show", "显示窗口", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "proxy.quit", "退出 Kicooper", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &separator, &quit])?;
    let icon = if cfg!(target_os = "macos") {
        template()
    } else {
        app.default_window_icon()
            .cloned()
            .map(Image::to_owned)
            .unwrap_or_else(template)
    };
    TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Kicooper")
        .icon_templated(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .show_menu_on_right_click(true)
        .on_tray_icon_event(tray_click)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "proxy.show" => reopen(app),
            "proxy.quit" => app.exit(0),
            _ => {}
        })
        .build(app)
}

pub(crate) fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    let window = app.get_webview_window("main").ok_or("主窗口不存在")?;
    #[cfg(target_os = "linux")]
    // AppIndicator is loaded dynamically and can panic on desktops without its shared library.
    let has_tray = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| install(app)))
        .is_ok_and(|result| result.is_ok());
    #[cfg(not(target_os = "linux"))]
    let has_tray = install(app).is_ok();
    app.manage(Popup {
        has_tray,
        ..Default::default()
    });
    if has_tray {
        #[cfg(target_os = "macos")]
        {
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let _ = window.set_visible_on_all_workspaces(true);
        }
        #[cfg(target_os = "windows")]
        let _ = window.set_skip_taskbar(true);
    }
    let main = window.clone();
    window.on_window_event(move |event| on_window_event(&main, event));
    show(&window, tray_anchor(app.handle()))?;
    Ok(())
}

#[tauri::command]
pub(crate) fn hide_proxy(window: WebviewWindow) -> Result<(), String> {
    hide(&window).map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn quit_proxy(app: AppHandle) {
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_joins_two_inlets_under_a_hollow_collar() {
        let icon = template();
        let alpha = |x: usize, y: usize| icon.rgba()[(44 * y + x) * 4 + 3];
        for y in 0..44 {
            let inlet = (8..16).contains(&y) || (28..36).contains(&y);
            let outlet = (16..28).contains(&y);
            assert_eq!(alpha(4, y), if inlet { 255 } else { 0 });
            assert_eq!(alpha(39, y), if outlet { 255 } else { 0 });
            for x in 0..44 {
                if !(4..40).contains(&x) || !(8..36).contains(&y) {
                    assert_eq!(alpha(x, y), 0);
                }
            }
        }
        assert_eq!(alpha(17, 22), 255);
        assert_eq!([alpha(24, 15), alpha(24, 22), alpha(24, 28)], [255, 0, 255]);
    }

    #[test]
    fn tray_click_toggles_once_even_when_blur_precedes_release() {
        use MouseButtonState::{Down, Up};
        let popup = Popup::default();
        assert_eq!(popup.toggle_on_release(Down, true), None);
        assert_eq!(popup.toggle_on_release(Up, false), Some(false));
        assert_eq!(popup.toggle_on_release(Down, false), None);
        assert_eq!(popup.toggle_on_release(Up, false), Some(true));
        assert_eq!(popup.toggle_on_release(Up, true), Some(false));
    }

    #[test]
    fn menu_bar_placement_clamps_to_scaled_monitor_work_area() {
        let area = Frame {
            position: Point::new(-2560, 48),
            size: PhysicalSize::new(2560, 1440),
        };
        let frame = popup_frame(&area, 2., Some(Point::new(-30, 24)));
        assert_eq!(frame.size, PhysicalSize::new(880, 1200));
        assert_eq!(frame.position, Point::new(-892, 60));
        let centered = popup_frame(&area, 2., None);
        assert_eq!(centered.position, Point::new(-1720, 168));
    }

    #[test]
    fn bottom_tray_and_small_displays_stay_on_screen() {
        let area = Frame {
            position: Point::new(0, 0),
            size: PhysicalSize::new(1200, 800),
        };
        let frame = popup_frame(&area, 1., Some(Point::new(750, 816)));
        assert_eq!(frame.position, Point::new(530, 194));
        let small = Frame {
            size: PhysicalSize::new(400, 497),
            ..area
        };
        let fit = popup_frame(&small, 1., Some(Point::new(50, 21)));
        assert_eq!(fit.position, small.position);
        assert_eq!(fit.size, small.size);
    }
}
