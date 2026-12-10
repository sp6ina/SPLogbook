// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Wolne miejsce na wolumenie ścieżki — bez dodatkowych crate'ów (D-35).
//!
//! Windows: `GetDiskFreeSpaceExW` z `kernel32` (dotąd w `cloud::updater::preflight`, przeniesione
//! do `core` w `v1.5.0` #4, D-29). Linux 64-bit: `statvfs` z glibc. Inne platformy: brak pomiaru
//! (`None`) — wywołujący decyduje, co zrobić z nieznaną wartością.

use std::path::Path;

/// Bajty dostępne dla bieżącego użytkownika na wolumenie `path` (katalog musi istnieć);
/// `Ok(None)`, gdy platforma nie dostarcza pomiaru.
pub fn available_space(path: &Path) -> std::io::Result<Option<u64>> {
    imp::available_space(path)
}

#[cfg(target_os = "windows")]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }

    pub fn available_space(path: &Path) -> std::io::Result<Option<u64>> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_to_caller = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        // SAFETY: wskaźnik wskazuje na zakończony NUL-em ciąg UTF-16, a trzy wskaźniki
        // wynikowe odnoszą się do żywych zmiennych typu u64.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &raw mut free_to_caller,
                &raw mut total,
                &raw mut total_free,
            )
        };
        if ok == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(Some(free_to_caller))
        }
    }
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod imp {
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// `struct statvfs` z glibc dla 64-bitowego Linuksa (x86_64, aarch64): 11 pól
    /// `unsigned long`/`fsblkcnt_t`/`fsfilcnt_t` (8 B) i `int __f_spare[6]` — 112 B.
    #[repr(C)]
    #[derive(Default)]
    #[allow(clippy::struct_field_names)] // nazwy pól jak w `struct statvfs` glibc
    struct StatVfs {
        f_bsize: u64,
        f_frsize: u64,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: u64,
        f_flag: u64,
        f_namemax: u64,
        f_spare: [i32; 6],
    }

    const _: () = assert!(std::mem::size_of::<StatVfs>() == 112);

    unsafe extern "C" {
        fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32;
    }

    pub fn available_space(path: &Path) -> std::io::Result<Option<u64>> {
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        let mut buf = StatVfs::default();
        // SAFETY: `c_path` to zakończona NUL-em ścieżka, `buf` to żywa struktura o układzie
        // `struct statvfs` glibc dla 64-bitowego Linuksa (rozmiar sprawdzony przy kompilacji).
        let rc = unsafe { statvfs(c_path.as_ptr(), &raw mut buf) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(buf.f_bavail.saturating_mul(buf.f_frsize)))
    }
}

#[cfg(not(any(
    target_os = "windows",
    all(target_os = "linux", target_pointer_width = "64")
)))]
mod imp {
    use std::path::Path;

    pub fn available_space(_path: &Path) -> std::io::Result<Option<u64>> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v150_m12_free_space_of_a_temp_directory_is_measured_where_supported() {
        let dir = tempfile::tempdir().unwrap();
        let space = available_space(dir.path()).expect("free space");
        if cfg!(any(
            target_os = "windows",
            all(target_os = "linux", target_pointer_width = "64")
        )) {
            assert!(space.is_some_and(|bytes| bytes > 0), "{space:?}");
        }
        assert!(
            available_space(&dir.path().join("missing/dir")).is_err()
                || cfg!(not(any(
                    target_os = "windows",
                    all(target_os = "linux", target_pointer_width = "64")
                )))
        );
    }
}
