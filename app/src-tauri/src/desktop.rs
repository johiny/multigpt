use std::sync::Mutex;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

const SHORTCUT: &str = "Ctrl+Alt+G";

pub struct Desktop {
    shortcut: bool,
    error: Mutex<Option<String>>,
}

#[tauri::command]
pub fn desktop_status(state: tauri::State<'_, Desktop>) -> (bool, Option<String>) {
    (state.shortcut, state.error.lock().ok().and_then(|mut e| e.take()))
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn open(app: &AppHandle, args: Vec<String>) {
    if let Some(index) = args.iter().position(|arg| arg == "--open-profile") {
        let result = args.get(index + 1).ok_or_else(|| "Missing profile ID".to_string())
            .and_then(|id| super::activate(&app.state::<super::AppState>(), id));
        match result {
            Ok(()) => return,
            Err(message) => {
                if let Ok(mut error) = app.state::<Desktop>().error.lock() {
                    *error = Some(message);
                }
            }
        }
    }
    show(app);
}

fn profile_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(app, "show", "Open MultiGPT", true, None::<&str>)?)?;
    let state = app.state::<super::AppState>();
    let profiles: Vec<_> = state.workspace().map(|ws| {
        ws.data.profiles.iter().map(|p| (p.id.clone(), p.name.clone())).collect()
    }).unwrap_or_default();
    if !profiles.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        for (i, (id, name)) in profiles.into_iter().enumerate() {
            let label = if name.contains('@') { "••••".into() } else {
                name.replace('&', "&&").replace(['\r', '\n', '\t'], " ")
            };
            menu.append(&MenuItem::with_id(app, format!("profile:{id}"),
                format!("{}. {label}", i + 1), true, None::<&str>)?)?;
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "quit", "Quit MultiGPT", true, None::<&str>)?)?;
    Ok(menu)
}

pub fn refresh_menu(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id("main") {
        if let Err(err) = profile_menu(app).and_then(|menu| tray.set_menu(Some(menu))) {
            eprintln!("Could not refresh the tray menu: {err}");
        }
    }
}

pub fn setup(app: &tauri::App) -> tauri::Result<()> {
    let shortcut = app.global_shortcut().on_shortcut(SHORTCUT, |app, _, event| {
        if event.state == ShortcutState::Pressed {
            show(app);
        }
    }).is_ok();
    app.manage(Desktop { shortcut, error: Mutex::new(None) });

    let menu = profile_menu(app.handle())?;
    let icon = app.default_window_icon().expect("bundled application icon").clone();
    TrayIconBuilder::with_id("main")
        .icon(icon.clone())
        .tooltip(if shortcut { "MultiGPT · Ctrl+Alt+G" } else { "MultiGPT" })
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show(app),
            "quit" => app.exit(0),
            item if item.starts_with("profile:") => {
                open(app, vec!["--open-profile".into(), item[8..].to_owned()]);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(event, TrayIconEvent::Click {
                button: MouseButton::Left, button_state: MouseButtonState::Up, ..
            }) {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    if let Some(window) = app.get_webview_window("main") {
        window.set_icon(icon)?;
        #[cfg(windows)]
        round_window(&window);
        let handle = window.clone();
        window.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if handle.hide().is_ok() {
                    api.prevent_close();
                }
            }
        });
    }
    Ok(())
}

#[cfg(windows)]
fn round_window(window: &tauri::WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };

    let Ok(handle) = window.hwnd() else { return };
    // Let DWM compose the frame and shadow together. A separate GDI region
    // can leave a rectangular shadow outside the visible corners.
    let preference = DWMWCP_ROUND;
    unsafe {
        // The window owns this HWND and DWM copies the preference during the call.
        // Older Windows versions keep their default frame if unsupported.
        DwmSetWindowAttribute(
            handle.0,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            std::ptr::addr_of!(preference).cast(),
            std::mem::size_of_val(&preference) as u32,
        );
    }
}

#[cfg(windows)]
pub fn focus_profile(pids: &[u32]) -> Result<(), String> {
    use windows_sys::Win32::{Foundation::{BOOL, HWND, LPARAM}, UI::WindowsAndMessaging::*};

    struct Search<'a> {
        pids: &'a [u32],
        found: HWND,
    }

    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // EnumWindows calls synchronously while the stack-owned search is alive.
        let search = unsafe { &mut *(data as *mut Search<'_>) };
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if search.pids.contains(&pid) && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null() && GetWindowTextLengthW(hwnd) > 0
            {
                search.found = hwnd;
                return 0;
            }
        }
        1
    }

    let mut search = Search { pids, found: std::ptr::null_mut() };
    unsafe {
        EnumWindows(Some(visit), &mut search as *mut Search<'_> as LPARAM);
        let hwnd = search.found;
        if hwnd.is_null() {
            return Err("Profile is running without a visible window. Try again after startup.".into());
        }
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd) == 0 && GetForegroundWindow() != hwnd {
            FlashWindow(hwnd, 1);
            return Err("Windows blocked focus. Select the flashing window in the taskbar.".into());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn focus_profile(_: &[u32]) -> Result<(), String> {
    Err("Window switching requires Windows.".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn ignores_unrelated_windows_and_restores_matching_window() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "MultiGPT switch test\0".encode_utf16().collect();
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW,
                0, 0, 180, 80, std::ptr::null_mut(), std::ptr::null_mut(),
                std::ptr::null_mut(), std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            let ignored = focus_profile(&[]);
            let still_minimized = IsIconic(hwnd) != 0;
            let result = focus_profile(&[std::process::id()]);
            let mut msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            let restored = IsIconic(hwnd) == 0;
            DestroyWindow(hwnd);
            assert!(ignored.is_err() && still_minimized);
            assert!(restored, "{result:?}");
        }
    }
}
