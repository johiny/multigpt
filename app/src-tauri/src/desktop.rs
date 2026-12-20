use std::sync::Mutex;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

const SHORTCUT: &str = "Ctrl+Alt+G";

pub struct Desktop {
    shortcut: Mutex<(String, bool)>,
    error: Mutex<Option<String>>,
}

#[tauri::command]
pub fn desktop_status(state: tauri::State<'_, Desktop>) -> (bool, Option<String>, String) {
    let (keys, active) = state.shortcut.lock().map(|value| value.clone()).unwrap_or_default();
    (active, state.error.lock().ok().and_then(|mut error| error.take()), keys)
}

fn valid_shortcut(keys: &str) -> bool {
    keys.strip_prefix("Ctrl+Alt+").is_some_and(|key| key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase())
}

fn register(app: &AppHandle, keys: &str) -> bool {
    app.global_shortcut().on_shortcut(keys, |app, _, event| {
        if event.state == ShortcutState::Pressed { show(app); }
    }).is_ok()
}

#[tauri::command]
pub fn set_shortcut(app: AppHandle, state: tauri::State<'_, Desktop>, keys: String) -> Result<(), String> {
    if !valid_shortcut(&keys) { return Err("invalid".into()); }
    let mut current = state.shortcut.lock().map_err(|_| "busy")?;
    if current.1 && keys == current.0 { return Ok(()); }
    let dir = multigpt_core::paths::data_dir();
    std::fs::create_dir_all(&dir).map_err(|_| "save")?;
    if !register(&app, &keys) { return Err("taken".into()); }
    let path = dir.join("shortcut.txt");
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &keys).and_then(|_| std::fs::rename(tmp, &path)).is_err() {
        let _ = app.global_shortcut().unregister(keys.as_str());
        return Err("save".into());
    }
    if current.1 && app.global_shortcut().unregister(current.0.as_str()).is_err() {
        let _ = app.global_shortcut().unregister(keys.as_str());
        let _ = std::fs::write(path, &current.0);
        return Err("shortcut".into());
    }
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(format!("MultiGPT · {keys}")));
    }
    *current = (keys, true);
    Ok(())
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
    let keys = std::fs::read_to_string(multigpt_core::paths::data_dir().join("shortcut.txt"))
        .ok().filter(|keys| valid_shortcut(keys)).unwrap_or_else(|| SHORTCUT.into());
    let active = register(app.handle(), &keys);
    let tooltip = if active { format!("MultiGPT · {keys}") } else { "MultiGPT".into() };
    app.manage(Desktop { shortcut: Mutex::new((keys, active)), error: Mutex::new(None) });

    let menu = profile_menu(app.handle())?;
    let icon = app.default_window_icon().expect("bundled application icon").clone();
    TrayIconBuilder::with_id("main")
        .icon(icon.clone())
        .tooltip(tooltip)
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
    fn only_accepts_supported_hotkeys() {
        assert!(valid_shortcut(SHORTCUT));
        assert!(valid_shortcut("Ctrl+Alt+Z"));
        for other in ["Ctrl+Alt+", "Ctrl+Alt+GG", "Ctrl+Alt+1", "Alt+G", "Ctrl+Alt+ñ"] {
            assert!(!valid_shortcut(other));
        }
    }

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
