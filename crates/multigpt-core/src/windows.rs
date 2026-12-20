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
        if !pids.is_empty() {
            focus_profile(&pids)?;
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
        self.launch_profile(id, detection)?;
        Ok(())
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
fn profile_windows(pids: &[u32]) -> Vec<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::{Foundation::{BOOL, HWND, LPARAM}, UI::WindowsAndMessaging::*};

    struct Search<'a> {
        pids: &'a [u32],
        found: Vec<HWND>,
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
                search.found.push(hwnd);
            }
        }
        1
    }

    let mut search = Search { pids, found: Vec::new() };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search<'_> as LPARAM); }
    search.found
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
fn focus_profile(pids: &[u32]) -> Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let Some(&hwnd) = profile_windows(pids).first() else {
            return Err(Error::msg("Profile is running without a visible window. Try again after startup."));
        };
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd) == 0 && GetForegroundWindow() != hwnd {
            FlashWindow(hwnd, 1);
            return Err(Error::msg("Windows blocked focus. Select the flashing window in the taskbar."));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn focus_profile(_: &[u32]) -> Result<()> {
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
                    if msg.message != WM_CLOSE {
                        DispatchMessageW(&msg);
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            DestroyWindow(hwnd);
        }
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
            assert!(!close_windows(&[]));
            assert!(close_windows(&[std::process::id()]));
            assert_ne!(PeekMessageW(&mut msg, hwnd, WM_CLOSE, WM_CLOSE, PM_REMOVE), 0);
            DestroyWindow(hwnd);
            assert!(ignored.is_err() && still_minimized);
            assert!(restored, "{result:?}");
        }
    }
}
