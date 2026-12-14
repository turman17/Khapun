//! Best-effort lookup of the application owning the foreground window.

#[cfg(target_os = "macos")]
fn platform_frontmost_app_name() -> Option<String> {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSWorkspace;

    autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .frontmostApplication()?
            .localizedName()
            .map(|name| name.to_string())
    })
}

#[cfg(target_os = "windows")]
fn platform_frontmost_app_name() -> Option<String> {
    use std::path::Path;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    unsafe {
        let window = GetForegroundWindow();
        if window.0.is_null() {
            return None;
        }
        let mut process_id = 0;
        if GetWindowThreadProcessId(window, Some(&mut process_id)) == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?;
        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        let image_name = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
        .ok()
        .and_then(|()| String::from_utf16(&buffer[..length as usize]).ok());
        let _ = CloseHandle(process);
        image_name.and_then(|path| Path::new(&path).file_stem()?.to_str().map(str::to_owned))
    }
}

/// The focused X11 window's process name (`/proc/<pid>/comm`, e.g.
/// "keepassxc"). Under Wayland only apps running through XWayland are seen.
#[cfg(target_os = "linux")]
fn platform_frontmost_app_name() -> Option<String> {
    let pid = crate::x11::active_window_pid()?;
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned()).filter(|name| !name.is_empty())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn platform_frontmost_app_name() -> Option<String> {
    None
}

/// Return the foreground application's display name when the platform provides it.
/// Khapun's own windows are excluded so its UI does not appear as a source app.
pub fn frontmost_app_name() -> Option<String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(platform_frontmost_app_name))
        .ok()
        .flatten()
        .filter(|name| !name.eq_ignore_ascii_case("Khapun"))
}
