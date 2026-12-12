use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, GetExitCodeProcess, OpenEventW, OpenProcess, SetEvent,
    WaitForSingleObject, BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, EVENT_MODIFY_STATE,
    INFINITE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
};

pub struct WatchdogGuard {
    clean_event: HANDLE,
}

impl WatchdogGuard {
    pub fn spawn(orig_taskbar_state: isize) -> Option<Self> {
        let pid = unsafe { GetCurrentProcessId() };
        let event_name = crate::shell::wide(&format!("Local\\MacDock.CleanExit.{pid}"));
        let clean_event =
            unsafe { CreateEventW(None, true, false, PCWSTR(event_name.as_ptr())).ok()? };

        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(_) => {
                unsafe {
                    let _ = CloseHandle(clean_event);
                }
                return None;
            }
        };
        let mut cmd = Command::new(exe);
        cmd.args([
            "--watchdog",
            &pid.to_string(),
            &orig_taskbar_state.to_string(),
        ])
        .creation_flags((CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS).0);

        if cmd.spawn().is_err() {
            unsafe {
                let _ = CloseHandle(clean_event);
            }
            return None;
        }
        Some(Self { clean_event })
    }

    pub fn mark_clean_exit(&self) {
        unsafe {
            let _ = SetEvent(self.clean_event);
        }
    }
}

impl Drop for WatchdogGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.clean_event);
        }
    }
}

pub fn run(parent_pid: u32, orig_taskbar_state: isize) {
    unsafe {
        let Ok(parent) = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            parent_pid,
        ) else {
            return;
        };

        let event_name = crate::shell::wide(&format!("Local\\MacDock.CleanExit.{parent_pid}"));
        let clean_event = OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE | EVENT_MODIFY_STATE,
            false,
            PCWSTR(event_name.as_ptr()),
        )
        .ok();

        let _ = WaitForSingleObject(parent, INFINITE);

        let clean = clean_event
            .map(|ev| WaitForSingleObject(ev, 0) == WAIT_OBJECT_0)
            .unwrap_or(false);

        if !clean {
            let mut exit_code = 0u32;
            let _ = GetExitCodeProcess(parent, &mut exit_code);
            crate::taskbar::restore_exact(orig_taskbar_state);
            crate::genie::restore_system_animation();

            let dir = crate::config::dir();
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(
                format!("{dir}\\watchdog.log"),
                format!("parent pid={parent_pid} exited abnormally: 0x{exit_code:08X}\n"),
            );
        }

        if let Some(ev) = clean_event {
            let _ = CloseHandle(ev);
        }
        let _ = CloseHandle(parent);
    }
}
