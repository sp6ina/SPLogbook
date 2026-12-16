// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Stan procesu po identyfikatorze PID, odczytany z API systemu (B-02).
//!
//! Na Windows: `OpenProcess`, `GetExitCodeProcess`, `WaitForSingleObject` i
//! `QueryFullProcessImageNameW` z `kernel32`. Na Linuksie: `/proc/<pid>/stat` i `/proc/<pid>/exe`.
//! Na macOS (bez `/proc`): `proc_pidinfo` i `proc_pidpath` z biblioteki systemowej.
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
    // Linux i macOS skracają `comm` do 15 znaków; nazwa odczytana ze ścieżki programu jest pełna.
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

#[cfg(target_os = "macos")]
mod imp {
    use super::ProcessState;
    use std::ffi::{OsStr, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;

    const PROC_PIDT_SHORTBSDINFO: c_int = 13;
    const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;
    /// Proces zakończony, czeka na odebranie statusu przez rodzica.
    const SZOMB: u32 = 5;
    /// Brak procesu o podanym PID.
    const ESRCH: i32 = 3;

    /// `struct proc_bsdshortinfo` z `<sys/proc_info.h>`.
    #[repr(C)]
    #[derive(Default)]
    struct ProcBsdShortInfo {
        pid: u32,
        ppid: u32,
        pgid: u32,
        status: u32,
        comm: [u8; 16],
        flags: u32,
        uid: u32,
        gid: u32,
        ruid: u32,
        rgid: u32,
        svuid: u32,
        svgid: u32,
        rfu: u32,
    }

    // Symbole należą do libSystem, z którą linkuje się każdy program macOS.
    unsafe extern "C" {
        fn proc_pidinfo(
            pid: c_int,
            flavor: c_int,
            arg: u64,
            buffer: *mut c_void,
            buffersize: c_int,
        ) -> c_int;
        fn proc_pidpath(pid: c_int, buffer: *mut c_void, buffersize: u32) -> c_int;
    }

    pub fn process_state(pid: u32) -> std::io::Result<ProcessState> {
        // PID w macOS jest dodatnią liczbą ze znakiem; inne wartości nie oznaczają procesu.
        let Some(raw_pid) = c_int::try_from(pid).ok().filter(|p| *p > 0) else {
            return Ok(ProcessState::Exited);
        };
        let mut info = ProcBsdShortInfo::default();
        let size = std::mem::size_of::<ProcBsdShortInfo>() as c_int;
        // SAFETY: bufor to żywa struktura `repr(C)` o układzie z nagłówka systemowego;
        // funkcja zapisuje najwyżej `size` bajtów i zwraca ich liczbę.
        let written = unsafe {
            proc_pidinfo(
                raw_pid,
                PROC_PIDT_SHORTBSDINFO,
                0,
                (&raw mut info).cast::<c_void>(),
                size,
            )
        };
        if written != size {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ESRCH) {
                return Ok(ProcessState::Exited);
            }
            return Err(err);
        }
        if info.status == SZOMB {
            return Ok(ProcessState::Exited);
        }

        let mut path = vec![0u8; PROC_PIDPATHINFO_MAXSIZE];
        // SAFETY: bufor ma podaną długość; funkcja zwraca liczbę zapisanych bajtów albo <= 0.
        let len = unsafe {
            proc_pidpath(
                raw_pid,
                path.as_mut_ptr().cast::<c_void>(),
                PROC_PIDPATHINFO_MAXSIZE as u32,
            )
        };
        let from_path = usize::try_from(len)
            .ok()
            .and_then(|len| path.get(..len))
            .filter(|bytes| !bytes.is_empty())
            .and_then(|bytes| std::path::Path::new(OsStr::from_bytes(bytes)).file_name())
            .map(|name| name.to_string_lossy().into_owned());
        let image_name = from_path.or_else(|| {
            let end = info.comm.iter().position(|b| *b == 0).unwrap_or(16);
            (end > 0).then(|| String::from_utf8_lossy(&info.comm[..end]).into_owned())
        });
        Ok(ProcessState::Running { image_name })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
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
