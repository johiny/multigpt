use crate::{detect, process, Detection, Error, Result, Workspace};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseOutcome {
    AlreadyClosed,
    Closed,
    Forced,
    StillRunning,
}

impl Workspace {
    pub fn activate_profile(&mut self, id: &str, detection: Option<&Detection>) -> Result<()> {
        let profile = self.profile(id).ok_or_else(|| Error::msg("Profile not found"))?;
        let pids = process::running_pids(&profile.user_data_dir);
        if !pids.is_empty() && focus_profile(&pids, false)? {
            return self.record_switch(id);
        }
        let detected;
        let detection = match detection {
            Some(value) => value,
            None => {
                detected = detect::detect_codex_app(self.settings.app_path_override.as_deref());
                &detected
            }
        };
        if pids.is_empty() {
            self.launch_profile(id, detection)?;
            return Ok(());
        }
        // Let Electron handle second-instance activation with the same profile.
        // The forwarding process exits, so never save its PID as the main one.
        self.start_desktop(profile, detection)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let current = process::running_pids(&profile.user_data_dir);
            if focus_profile(&current, true)? {
                return self.record_switch(id);
            }
            if Instant::now() >= deadline {
                return Err(Error::msg("The desktop app did not reopen the profile window. Check its tray icon."));
            }
            std::thread::sleep(Duration::from_millis(125));
        }
    }

    /// The picker X means exit this profile, including its tray process.
    /// Keep the workspace lock so a concurrent switch cannot race the fallback.
    pub fn exit_from_picker(self, id: &str) -> Result<CloseOutcome> {
        let profile = self.profile(id).ok_or_else(|| Error::msg("Profile not found"))?;
        Ok(exit_picker_processes(&profile.user_data_dir))
    }

    pub fn close_profile(self, id: &str, force: bool) -> Result<CloseOutcome> {
        let profile = self.profile(id).ok_or_else(|| Error::msg("Profile not found"))?;
        let dir = profile.user_data_dir.clone();
        // Serialize forced sweeps with MultiGPT launches so a deliberate reopen
        // cannot get swept up as another startup process.
        if !force {
            drop(self);
        }
        let original = process::running_pids(&dir);
        Ok(verify_close(
            &original,
            force,
            |targets| wait_for_exit(&dir, targets, close_windows),
            || force_until_stopped(&dir, &original, force_remaining),
        ))
    }
}

#[cfg(windows)]
fn force_remaining(dir: &str, candidates: &[u32]) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    // Pin process identities before rechecking membership. Never kill an entire
    // process tree: descendants can include a different profile or the caller.
    let handles: Vec<_> = candidates.iter().filter_map(|&pid| unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        (!handle.is_null()).then(|| (pid, OwnedHandle::from_raw_handle(handle)))
    }).collect();
    let remaining = process::running_pids(dir);
    for (pid, handle) in handles {
        if remaining.contains(&pid) {
            unsafe { TerminateProcess(handle.as_raw_handle(), 1); }
        }
    }
}

#[cfg(not(windows))]
fn force_remaining(_: &str, _: &[u32]) {}

fn exit_picker_processes(dir: &str) -> CloseOutcome {
    let original = process::running_pids(dir);
    if original.is_empty() {
        return CloseOutcome::AlreadyClosed;
    }
    close_windows(&original);
    let start = Instant::now();
    let mut hidden_since = None;
    let mut forced = false;
    loop {
        let current = process::running_pids(dir);
        if current.is_empty() {
            return if forced { CloseOutcome::Forced } else { CloseOutcome::Closed };
        }
        if start.elapsed() >= Duration::from_secs(5) {
            return CloseOutcome::StillRunning;
        }
        // Never sweep up a newly opened instance or bypass a visible prompt.
        if !forced && current.iter().all(|pid| original.contains(pid)) && tray_only(&current) {
            if hidden_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(1500) {
                force_remaining(dir, &current);
                forced = true;
            }
        } else {
            hidden_since = None;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(not(windows))]
fn tray_only(_: &[u32]) -> bool { false }

#[cfg(windows)]
fn tray_only(pids: &[u32]) -> bool {
    collect_windows(pids, true).is_some_and(|windows| windows.is_empty())
}

fn force_until_stopped(
    dir: &str,
    original: &[u32],
    mut terminate: impl FnMut(&str, &[u32]),
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    terminate(dir, original);
    let mut empty = false;
    loop {
        let running = process::running_pids(dir);
        // A renderer can become visible just after its parent exits.
        if running.is_empty() && empty {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        empty = running.is_empty();
        if !empty {
            terminate(dir, &running);
        }
        std::thread::sleep(Duration::from_millis(125));
    }
}

fn wait_for_exit(dir: &str, original: &[u32], mut request: impl FnMut(&[u32]) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut pending = !original.is_empty();
    loop {
        let mut running = process::running_pids(dir);
        if running.is_empty() {
            return true;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        // During startup the process can exist before its first visible window.
        // Stop retrying once WM_CLOSE is queued, even if the app ignores it.
        if pending {
            running.retain(|pid| original.contains(pid));
            pending = !running.is_empty() && !request(&running);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(250)));
    }
}

fn verify_close(
    original: &[u32],
    force: bool,
    exited: impl FnOnce(&[u32]) -> bool,
    force_exit: impl FnOnce() -> bool,
) -> CloseOutcome {
    if original.is_empty() {
        return CloseOutcome::AlreadyClosed;
    }
    if force {
        if force_exit() {
            return CloseOutcome::Forced;
        }
    } else if exited(original) {
        return CloseOutcome::Closed;
    }
    CloseOutcome::StillRunning
}

#[cfg(windows)]
pub(crate) fn profile_windows(pids: &[u32]) -> Vec<windows_sys::Win32::Foundation::HWND> {
    collect_windows(pids, false).unwrap_or_default()
}

#[cfg(windows)]
fn collect_windows(pids: &[u32], include_dialogs: bool) -> Option<Vec<windows_sys::Win32::Foundation::HWND>> {
    use windows_sys::Win32::{Foundation::{BOOL, HWND, LPARAM}, UI::WindowsAndMessaging::*};

    struct Search<'a> {
        pids: &'a [u32],
        include_dialogs: bool,
        found: Vec<HWND>,
    }

    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        // EnumWindows calls synchronously while the stack-owned search is alive.
        let search = unsafe { &mut *(data as *mut Search<'_>) };
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if search.pids.contains(&pid) && IsWindowVisible(hwnd) != 0
                && (search.include_dialogs || (GetWindow(hwnd, GW_OWNER).is_null() && GetWindowTextLengthW(hwnd) > 0))
            {
                search.found.push(hwnd);
            }
        }
        1
    }

    let mut search = Search { pids, include_dialogs, found: Vec::new() };
    let ok = unsafe { EnumWindows(Some(visit), &mut search as *mut Search<'_> as LPARAM) };
    (ok != 0).then_some(search.found)
}

#[cfg(windows)]
fn close_windows(pids: &[u32]) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let mut sent = false;
    for hwnd in profile_windows(pids) {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pids.contains(&pid) && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0 {
                sent = true;
            }
        }
    }
    sent
}

#[cfg(not(windows))]
fn close_windows(_: &[u32]) -> bool { false }

#[cfg(windows)]
fn focus_profile(pids: &[u32], from_tray: bool) -> Result<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let Some(&hwnd) = profile_windows(pids).first() else {
            return Ok(false);
        };
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if !pids.contains(&pid) {
            return Ok(false);
        }
        if from_tray {
            // Electron may apply its saved window bounds after showing the frame.
            for _ in 0..5 {
                std::thread::sleep(Duration::from_millis(120));
                GetWindowThreadProcessId(hwnd, &mut pid);
                if !pids.contains(&pid) || IsWindowVisible(hwnd) == 0 {
                    return Ok(false);
                }
                if IsZoomed(hwnd) != 0 {
                    break;
                }
                PostMessageW(hwnd, WM_SYSCOMMAND, SC_MAXIMIZE as usize, 0);
            }
        } else if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_MAXIMIZE);
        }
        if SetForegroundWindow(hwnd) == 0 && GetForegroundWindow() != hwnd {
            FlashWindow(hwnd, 1);
            // A background caller cannot always take focus. The tray window
            // was still successfully reopened and can be selected by the user.
            if from_tray && IsWindowVisible(hwnd) != 0 && IsZoomed(hwnd) != 0 {
                return Ok(true);
            }
            return Err(Error::msg("Windows blocked focus. Select the flashing window in the taskbar."));
        }
    }
    Ok(true)
}

#[cfg(not(windows))]
fn focus_profile(_: &[u32], _: bool) -> Result<bool> {
    Err(Error::msg("Window switching requires Windows."))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    #[test]
    fn queued_close_is_not_exit() {
        let never = || panic!("unexpected forced stop");
        assert_eq!(verify_close(&[], true, |_| panic!(), never), CloseOutcome::AlreadyClosed);
        assert_eq!(verify_close(&[1], false, |_| false, never), CloseOutcome::StillRunning);
        assert_eq!(verify_close(&[1], false, |_| true, never), CloseOutcome::Closed);
        assert_eq!(verify_close(&[1], true, |_| panic!(), || false), CloseOutcome::StillRunning);
        assert_eq!(verify_close(&[1], true, |_| panic!(), || true), CloseOutcome::Forced);
    }

    #[test]
    #[ignore = "child fixture for verified_close_with_unresponsive_window"]
    fn unresponsive_child() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "MultiGPT unresponsive fixture\0".encode_utf16().collect();
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW,
                -10000, -10000, 80, 80, std::ptr::null_mut(), std::ptr::null_mut(),
                std::ptr::null_mut(), std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut msg = std::mem::zeroed();
            while Instant::now() < deadline {
                while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_CLOSE && std::env::var("MULTIGPT_TEST_HIDE").as_deref() == Ok("yes") {
                        ShowWindow(hwnd, SW_HIDE);
                    } else if msg.message != WM_CLOSE {
                        DispatchMessageW(&msg);
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn picker_exits_tray_profile_and_preserves_visible_profile() {
        let dir = std::env::temp_dir().join(format!("multigpt-picker-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("ChatGPT.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let spawn = |path: &str, hide: &str| std::process::Command::new(&exe)
            .args(["--ignored", "--exact", "windows::tests::unresponsive_child", "--"])
            .arg(format!("--user-data-dir={path}"))
            .env("MULTIGPT_TEST_HIDE", hide)
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        let path = dir.to_str().unwrap();
        let other = format!("{path}-other");
        let mut tray = spawn(path, "yes");
        let mut visible = spawn(&other, "no");
        let deadline = Instant::now() + Duration::from_secs(4);
        for pid in [tray.id(), visible.id()] {
            while tray_only(&[pid]) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(!tray_only(&[pid]));
        }
        assert_eq!(exit_picker_processes(path), CloseOutcome::Forced);
        tray.wait().unwrap();
        assert_eq!(exit_picker_processes(path), CloseOutcome::AlreadyClosed);
        assert_eq!(exit_picker_processes(&other), CloseOutcome::StillRunning);
        assert!(visible.try_wait().unwrap().is_none());
        visible.kill().unwrap();
        visible.wait().unwrap();
        std::fs::remove_file(exe).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn verified_close_with_unresponsive_window() {
        let dir = std::env::temp_dir().join(format!("multigpt-close-{}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("ChatGPT.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let mut child = std::process::Command::new(&exe)
            .args(["--ignored", "--exact", "windows::tests::unresponsive_child", "--"])
            .arg(format!("--user-data-dir={}",dir.display()))
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while profile_windows(&[child.id()]).is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!profile_windows(&[child.id()]).is_empty());
        let path = dir.to_str().unwrap();
        let original = process::running_pids(path);
        assert_eq!(original, vec![child.id()]);
        assert!(close_windows(&original));
        assert!(child.try_wait().unwrap().is_none());
        let mut attempts = 0;
        let normal = verify_close(&original, false,
            |targets| wait_for_exit(path, targets, |pids| {
                attempts += 1;
                // Simulate a window unavailable on the first two polls.
                attempts > 2 && close_windows(pids)
            }), || panic!("normal close must not terminate"));
        assert_eq!(attempts, 3);
        assert_eq!(normal, CloseOutcome::StillRunning);
        let result = verify_close(&original, true,
            |_| panic!("force must skip WM_CLOSE"),
            || force_until_stopped(path, &original, force_remaining));
        assert_eq!(result, CloseOutcome::Forced);
        child.wait().unwrap();
        assert!(process::running_pids(path).is_empty());
        std::fs::remove_file(exe).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn forced_close_rescans_starting_profile_and_leaves_other_profile_alive() {
        let dir = std::env::temp_dir().join(format!("multigpt-startup-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join("ChatGPT.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let spawn = |path: &str| std::process::Command::new(&exe)
            .args(["--ignored", "--exact", "windows::tests::unresponsive_child", "--"])
            .arg(format!("--user-data-dir={path}"))
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        let path = dir.to_str().unwrap();
        let mut first = spawn(path);
        let mut other = spawn(&format!("{path}-other"));
        let mut late = None;
        let stopped = force_until_stopped(path, &[first.id()], |dir, pids| {
            force_remaining(dir, pids);
            if late.is_none() {
                late = Some(spawn(path));
            }
        });
        assert!(stopped);
        assert!(first.try_wait().unwrap().is_some());
        assert!(late.unwrap().try_wait().unwrap().is_some());
        assert!(other.try_wait().unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
        std::fs::remove_file(exe).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    #[ignore = "opens the installed desktop app with an empty temporary profile"]
    fn switch_reopens_real_tray_window() {
        let root = std::env::temp_dir().join(format!("multigpt-tray-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let data = root.join("data");
        let dir = data.to_str().unwrap();
        struct Cleanup<'a>(&'a str, &'a std::path::Path);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let pids = process::running_pids(self.0);
                if !pids.is_empty() {
                    force_until_stopped(self.0, &pids, force_remaining);
                }
                // Only the empty test profile created above belongs to this test.
                if self.1.parent() == Some(std::env::temp_dir().as_path())
                    && self.1.file_name() == Some(std::ffi::OsStr::new(
                        &format!("multigpt-tray-{}", std::process::id())))
                {
                    let _ = std::fs::remove_dir_all(self.1);
                }
            }
        }
        let _cleanup = Cleanup(dir, &root);
        let mut ws = Workspace::load_from(root.join("manager")).unwrap();
        ws.data.profiles.push(serde_json::from_value(serde_json::json!({
            "id":"tray", "name":"Tray", "auth_mode":"chat_gpt_account",
            "provider":crate::ProviderConfig::default_chatgpt(),
            "codex_home":root.join("home"), "user_data_dir":data,
            "created_at":"", "updated_at":""
        })).unwrap());
        let detection = detect::detect_codex_app(None);
        let pid = ws.launch_profile("tray", &detection).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while profile_windows(&[pid]).is_empty() {
            assert!(Instant::now() < deadline, "desktop did not start");
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_secs(7));
        assert!(close_windows(&[pid]));
        std::thread::sleep(Duration::from_secs(2));
        assert!(process::running_pids(dir).contains(&pid));
        // Some builds ignore WM_CLOSE on the sign-in page. Reproduce the same
        // hidden-window state without depending on that page's close handler.
        for hwnd in profile_windows(&[pid]) {
            eprintln!("Hiding the test window because it ignored WM_CLOSE");
            unsafe { ShowWindowAsync(hwnd, SW_HIDE); }
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(profile_windows(&[pid]).is_empty(), "app did not hide to tray");
        let result = ws.activate_profile("tray", Some(&detection));
        std::thread::sleep(Duration::from_millis(750));
        let windows = profile_windows(&[pid]);
        assert_eq!(windows.len(), 1, "{result:?}");
        assert_ne!(unsafe { IsZoomed(windows[0]) }, 0, "{result:?}");
        assert_eq!(ws.profile("tray").unwrap().last_pid, Some(pid));
        result.unwrap();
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
            let ignored = focus_profile(&[], false).unwrap();
            let still_minimized = IsIconic(hwnd) != 0;
            let result = focus_profile(&[std::process::id()], false);
            let mut msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            let restored = IsIconic(hwnd) == 0 && IsZoomed(hwnd) != 0;
            assert!(!close_windows(&[]));
            assert!(close_windows(&[std::process::id()]));
            assert_ne!(PeekMessageW(&mut msg, hwnd, WM_CLOSE, WM_CLOSE, PM_REMOVE), 0);
            DestroyWindow(hwnd);
            assert!(!ignored && still_minimized);
            assert!(restored, "{result:?}");
        }
    }
}
