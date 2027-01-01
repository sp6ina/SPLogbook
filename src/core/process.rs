// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Stan procesu po identyfikatorze PID, odczytany z API systemu (B-02).
//!
//! Na Windows: `OpenProcess`, `GetExitCodeProcess`, `WaitForSingleObject` i
//! `QueryFullProcessImageNameW` z `kernel32`. Na Linuksie: `/proc/<pid>/stat` i `/proc/<pid>/exe`.
//! Żaden wynik nie zależy od tekstu narzędzi systemowych, więc działa tak samo w każdej
//! wersji językowej systemu.

use std::path::Path;
use std::time::{Duration, Instant};

/// Stan procesu o danym PID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessState {
    /// Proces nie istnieje albo już się zakończył.
    Exited,
    /// Proces działa. `image_name` to nazwa pliku programu bez katalogu, jeśli system ją podał.
    Running { image_name: Option<String> },
}

/// Odczytuje stan procesu. Błąd oznacza, że proces istnieje, ale nie da się go zbadać
/// (np. brak uprawnień do procesu innego użytkownika).
pub fn process_state(pid: u32) -> std::io::Result<ProcessState> {
    imp::process_state(pid)
}

/// Czy nazwa programu procesu odpowiada oczekiwanej nazwie pliku (bez rozróżniania wielkości liter).
pub fn image_matches(image_name: &str, expected_image: &str) -> bool {
    let expected = Path::new(expected_image).file_name().map_or_else(
        || expected_image.to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    if image_name.eq_ignore_ascii_case(&expected) {
        return true;
    }
    // Linux skraca `comm` do 15 znaków; nazwa z `/proc/<pid>/exe` jest pełna.
    cfg!(not(windows))
        && image_name.len() == 15
        && expected
            .to_ascii_lowercase()
            .starts_with(&image_name.to_ascii_lowercase())
}

/// Czeka, aż proces o danym PID się zakończy. Zwraca `false`, gdy upłynął limit czasu.
pub fn wait_for_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if matches!(process_state(pid), Ok(ProcessState::Exited)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(windows)]
mod imp {
    use super::ProcessState;
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const STILL_ACTIVE: u32 = 259;
    const WAIT_OBJECT_0: u32 = 0;
    const ERROR_INVALID_PARAMETER: i32 = 87;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn GetExitCodeProcess(process: *mut c_void, exit_code: *mut u32) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn QueryFullProcessImageNameW(
            process: *mut c_void,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
    }

    pub fn process_state(pid: u32) -> std::io::Result<ProcessState> {
        // SAFETY: OpenProcess nie dotyka pamięci procesu; zwraca uchwyt albo NULL.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
        if raw.is_null() {
            let err = std::io::Error::last_os_error();
            // Brak procesu o takim PID: system zgłasza ERROR_INVALID_PARAMETER.
            if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
                return Ok(ProcessState::Exited);
            }
            return Err(err);
        }
        // SAFETY: `raw` to poprawny, posiadany uchwyt; OwnedHandle zamknie go przy dropie.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let h = handle.as_raw_handle();

        let mut code: u32 = 0;
        // SAFETY: `h` jest poprawnym uchwytem procesu, `code` wskazuje na zmienną lokalną.
        if unsafe { GetExitCodeProcess(h, &raw mut code) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if code != STILL_ACTIVE {
            return Ok(ProcessState::Exited);
        }
        // Kod 259 może być też prawdziwym kodem wyjścia: rozstrzyga oczekiwanie z zerowym limitem.
        // SAFETY: `h` ma prawo SYNCHRONIZE.
        if unsafe { WaitForSingleObject(h, 0) } == WAIT_OBJECT_0 {
            return Ok(ProcessState::Exited);
        }

        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        // SAFETY: bufor ma `len` elementów u16; funkcja zapisuje najwyżej tyle i zwraca długość.
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &raw mut len) };
        let image_name = if ok == 0 {
            None
        } else {
            let full = OsString::from_wide(&buf[..len as usize]);
            std::path::Path::new(&full)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        };
        Ok(ProcessState::Running { image_name })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::ProcessState;

    pub fn process_state(pid: u32) -> std::io::Result<ProcessState> {
        if pid == 0 {
            return Ok(ProcessState::Exited);
        }
        let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ProcessState::Exited),
            Err(e) => return Err(e),
        };
        // Format: `pid (comm) state ...`; `comm` może zawierać nawiasy, więc liczy się ostatni.
        let (head, rest) = stat
            .rsplit_once(')')
            .ok_or_else(|| std::io::Error::other("unexpected /proc/<pid>/stat format"))?;
        if matches!(rest.trim_start().chars().next(), Some('Z' | 'X' | 'x')) {
            return Ok(ProcessState::Exited);
        }
        let comm = head.split_once('(').map(|(_, c)| c.to_string());
        let image_name = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .or(comm);
        Ok(ProcessState::Running { image_name })
    }
}

/// Prośba o porządne zakończenie.
pub const SIGTERM: i32 = 15;

/// Każe jądru wysłać `signal` programowi z `command`, gdy skończy się wątek, który go uruchomił,
/// a więc także po awarii całego programu. Poza Linuksem nie robi nic.
#[cfg(target_os = "linux")]
pub fn end_with_this_program(command: &mut std::process::Command, signal: i32) {
    use std::os::unix::process::CommandExt;
    const PR_SET_PDEATHSIG: i32 = 1;
    const UNUSED: std::ffi::c_ulong = 0;
    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn prctl(option: i32, arg: std::ffi::c_ulong, ...) -> i32;
        fn getppid() -> i32;
    }
    let parent = i32::try_from(std::process::id()).unwrap_or(0);
    let signal = std::ffi::c_ulong::from(signal.unsigned_abs());
    // SAFETY: między `fork` a `exec` wołane są tylko dwa wywołania systemowe bez wskaźników i
    // bez przydzielania pamięci.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(move || {
            if prctl(PR_SET_PDEATHSIG, signal, UNUSED, UNUSED, UNUSED) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SPLogbook mógł skończyć się, zanim jądro poznało życzenie.
            if getppid() != parent {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
pub fn end_with_this_program(_command: &mut std::process::Command, _signal: i32) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_running_with_its_own_image_name() {
        let exe = std::env::current_exe().expect("current exe");
        let name = exe.file_name().unwrap().to_string_lossy().into_owned();
        match process_state(std::process::id()).expect("own process state") {
            ProcessState::Running {
                image_name: Some(image),
            } => assert!(image_matches(&image, &name), "{image} vs {name}"),
            other => panic!("own process must be running with a name, got {other:?}"),
        }
    }

    #[test]
    fn exited_child_is_reported_as_exited_while_its_handle_is_open() {
        let exe = std::env::current_exe().expect("current exe");
        let mut child = std::process::Command::new(exe)
            .args(["--list", "--format", "terse"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn child");
        let pid = child.id();
        // `try_wait` nie zamyka uchwytu, więc PID nie może zostać ponownie użyty w trakcie testu.
        let deadline = Instant::now() + Duration::from_secs(30);
        while child.try_wait().expect("try_wait").is_none() {
            assert!(Instant::now() < deadline, "child did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(process_state(pid).expect("state"), ProcessState::Exited);
        assert!(wait_for_exit(pid, Duration::from_secs(1)));
        let _ = child.wait();
    }

    #[test]
    fn nonexistent_pid_is_exited() {
        // Na Windows PID są wielokrotnością 4, więc 0xFFFF_FFFE nie może istnieć;
        // na Linuksie przekracza `pid_max`.
        assert_eq!(
            process_state(0xFFFF_FFFE).expect("state"),
            ProcessState::Exited
        );
    }

    #[test]
    fn image_name_comparison_ignores_case_and_directories() {
        assert!(image_matches("SPLogbook.exe", "splogbook.exe"));
        assert!(image_matches(
            "SPLogbook.exe",
            "C:/Programs/SPLogbook/SPLogbook.exe"
        ));
        assert!(!image_matches("notepad.exe", "SPLogbook.exe"));
    }

    #[test]
    fn waiting_for_a_running_process_times_out() {
        assert!(!wait_for_exit(
            std::process::id(),
            Duration::from_millis(150)
        ));
    }
}
