// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Hamlib od użytkownika (D-26, STAGE-V141 #5): wykrywanie demonów `rigctld`/`rotctld`
//! i piaskownicy Flatpak oraz wskazówka, skąd wziąć brakujący demon.
//!
//! Paczki Linux nie zawierają już Hamliba: program łączy się z `rigctld`/`rotctld` po TCP,
//! a demony instaluje użytkownik z repozytorium dystrybucji. Wykrywanie dotyka systemu
//! plików (`PATH`, katalogi instalacyjne, `/.flatpak-info`), więc nigdy nie jest wołane
//! z pętli renderowania: [`DaemonProbe`] uruchamia je w osobnym wątku i przechowuje wynik,
//! a interfejs w każdej klatce tylko go odczytuje.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// Demon Hamlib, z którym program łączy się po TCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HamlibDaemon {
    /// Sterowanie radiem.
    Rigctld,
    /// Sterowanie rotorem.
    Rotctld,
}

impl HamlibDaemon {
    /// Nazwa programu bez rozszerzenia.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rigctld => "rigctld",
            Self::Rotctld => "rotctld",
        }
    }

    /// Nazwa pliku wykonywalnego (`.exe` w Windows).
    pub fn binary_name(self, windows: bool) -> String {
        if windows {
            format!("{}.exe", self.name())
        } else {
            self.name().to_string()
        }
    }

    /// Domyślny port TCP demona.
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Rigctld => 4532,
            Self::Rotctld => 4533,
        }
    }

    /// Typowe miejsca instalacji poza `PATH`.
    fn install_candidates(self, windows: bool) -> Vec<PathBuf> {
        let binary = self.binary_name(windows);
        let dirs: &[&str] = if windows {
            &[
                "C:/Program Files/hamlib/bin",
                "C:/Program Files (x86)/hamlib/bin",
                "C:/hamlib/bin",
            ]
        } else {
            &[
                "/usr/bin",
                "/usr/local/bin",
                "/opt/hamlib/bin",
                "/opt/local/bin",
                "/opt/homebrew/bin",
            ]
        };
        dirs.iter()
            .map(|dir| Path::new(dir).join(&binary))
            .collect()
    }
}

/// Czy program działa w piaskownicy Flatpak: plik `/.flatpak-info` albo niepusta zmienna
/// `FLATPAK_ID`. Funkcja czysta — wejście podaje [`running_in_flatpak`] (albo test).
pub fn is_flatpak(flatpak_id: Option<&OsStr>, info_file_exists: bool) -> bool {
    info_file_exists || flatpak_id.is_some_and(|id| !id.is_empty())
}

/// Sprawdza bieżące środowisko (I/O — nie w pętli renderowania).
pub fn running_in_flatpak() -> bool {
    is_flatpak(
        std::env::var_os("FLATPAK_ID").as_deref(),
        Path::new("/.flatpak-info").is_file(),
    )
}

/// Pierwszy plik `binary` w katalogach listy `path_var` (format zmiennej `PATH` danego
/// systemu). Puste wpisy są pomijane, a nie traktowane jako katalog bieżący.
pub fn find_in_search_path(path_var: Option<&OsStr>, binary: &str) -> Option<PathBuf> {
    std::env::split_paths(path_var?)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(binary))
        .find(|candidate| candidate.is_file())
}

/// Ustawienia, od których zależy wynik wykrywania `rigctld` (źródło i własna ścieżka).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct DaemonLookupKey {
    pub source: String,
    pub custom_rigctld_path: String,
}

impl DaemonLookupKey {
    pub fn new(source: &str, custom_rigctld_path: &str) -> Self {
        Self {
            source: source.to_string(),
            custom_rigctld_path: custom_rigctld_path.trim().to_string(),
        }
    }
}

/// Wynik wykrywania demonów Hamlib.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DaemonLookup {
    pub rigctld: Option<PathBuf>,
    pub rotctld: Option<PathBuf>,
    /// Program działa w piaskownicy Flatpak (nie uruchamia programów gospodarza).
    pub flatpak: bool,
}

impl DaemonLookup {
    pub fn path(&self, daemon: HamlibDaemon) -> Option<&Path> {
        match daemon {
            HamlibDaemon::Rigctld => self.rigctld.as_deref(),
            HamlibDaemon::Rotctld => self.rotctld.as_deref(),
        }
    }
}

/// Pełne wykrywanie (I/O). Wołane tylko w wątku [`DaemonProbe`].
pub fn lookup(key: &DaemonLookupKey) -> DaemonLookup {
    let custom = (!key.custom_rigctld_path.is_empty()).then_some(key.custom_rigctld_path.as_str());
    DaemonLookup {
        rigctld: crate::cat::supervisor::RigctldSupervisor::find_rigctld_binary(
            &key.source,
            custom,
        ),
        rotctld: find_daemon(HamlibDaemon::Rotctld),
        flatpak: running_in_flatpak(),
    }
}

/// `PATH`, katalog programu (`hamlib/bin` z paczki Windows) i typowe miejsca instalacji.
fn find_daemon(daemon: HamlibDaemon) -> Option<PathBuf> {
    let windows = cfg!(target_os = "windows");
    let binary = daemon.binary_name(windows);
    find_in_search_path(std::env::var_os("PATH").as_deref(), &binary)
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            let candidate = exe.parent()?.join("hamlib").join("bin").join(&binary);
            candidate.is_file().then_some(candidate)
        })
        .or_else(|| {
            daemon
                .install_candidates(windows)
                .into_iter()
                .find(|candidate| candidate.is_file())
        })
}

/// Co powiedzieć operatorowi o demonie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonHint {
    /// Demon jest zainstalowany lokalnie.
    Found(PathBuf),
    /// Piaskownica Flatpak: demon trzeba uruchomić w systemie gospodarza i połączyć się po
    /// TCP z `127.0.0.1:port`.
    FlatpakHost { port: u16 },
    /// Demona brak: instalacja z repozytorium dystrybucji (`linux`) albo z projektu Hamlib.
    Install { linux: bool },
}

/// Wskazówka dla demona na podstawie wyniku wykrywania. W Flatpaku lokalne pliki nie mają
/// znaczenia — piaskownica i tak nie uruchamia programów gospodarza.
pub fn hint(daemon: HamlibDaemon, lookup: &DaemonLookup, linux: bool) -> DaemonHint {
    if lookup.flatpak {
        return DaemonHint::FlatpakHost {
            port: daemon.default_port(),
        };
    }
    match lookup.path(daemon) {
        Some(path) => DaemonHint::Found(path.to_path_buf()),
        None => DaemonHint::Install { linux },
    }
}

/// Funkcja wykrywania uruchamiana w tle (w produkcji [`lookup`]).
pub type LookupFn = fn(&DaemonLookupKey) -> DaemonLookup;

/// Wykrywanie w tle z pamięcią wyniku. [`Self::poll`] nie robi I/O: zwraca zapamiętany
/// wynik dla bieżących ustawień, a gdy go nie ma (albo operator poprosił o ponowne
/// sprawdzenie) — uruchamia wykrywanie w osobnym wątku i zwraca `None` do czasu wyniku.
#[derive(Debug, Default)]
pub struct DaemonProbe {
    current: Option<(DaemonLookupKey, DaemonLookup)>,
    pending: Option<(DaemonLookupKey, mpsc::Receiver<DaemonLookup>)>,
    refresh_requested: bool,
}

impl DaemonProbe {
    /// Wynik wykrywania dla `key` ([`lookup`] w tle). `wake` jest wołane z wątku
    /// wykrywania po zapisaniu wyniku (np. `request_repaint`).
    pub fn poll<W>(&mut self, key: &DaemonLookupKey, wake: W) -> Option<&DaemonLookup>
    where
        W: FnOnce() + Send + 'static,
    {
        self.poll_with(key, lookup, wake)
    }

    /// Jak [`Self::poll`], z podaną funkcją wykrywania (testy).
    pub fn poll_with<W>(
        &mut self,
        key: &DaemonLookupKey,
        run: LookupFn,
        wake: W,
    ) -> Option<&DaemonLookup>
    where
        W: FnOnce() + Send + 'static,
    {
        self.collect();
        let fresh = !self.refresh_requested
            && self
                .current
                .as_ref()
                .is_some_and(|(current, _)| current == key);
        if !fresh && self.pending.is_none() {
            self.refresh_requested = false;
            self.start(key.clone(), run, wake);
        }
        self.current
            .as_ref()
            .filter(|(current, _)| current == key)
            .map(|(_, result)| result)
    }

    /// Sonda z gotowym wynikiem dla `key` (testy interfejsu, bez wątku wykrywania).
    #[cfg(test)]
    pub fn with_result(key: DaemonLookupKey, result: DaemonLookup) -> Self {
        Self {
            current: Some((key, result)),
            pending: None,
            refresh_requested: false,
        }
    }

    /// Ponowne sprawdzenie przy następnym [`Self::poll`] (np. po instalacji Hamliba).
    pub fn refresh(&mut self) {
        self.refresh_requested = true;
    }

    /// Wykrywanie trwa.
    pub fn is_checking(&self) -> bool {
        self.pending.is_some()
    }

    /// Odbiera zakończone wykrywanie (bez czekania).
    fn collect(&mut self) {
        let Some((_, receiver)) = self.pending.as_ref() else {
            return;
        };
        match receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {}
            Ok(result) => {
                if let Some((key, _)) = self.pending.take() {
                    self.current = Some((key, result));
                }
            }
            // Wątek zakończył się bez wyniku: „nie znaleziono” zamiast ponawiania co klatkę.
            Err(mpsc::TryRecvError::Disconnected) => {
                if let Some((key, _)) = self.pending.take() {
                    self.current = Some((key, DaemonLookup::default()));
                }
            }
        }
    }

    fn start<W>(&mut self, key: DaemonLookupKey, run: LookupFn, wake: W)
    where
        W: FnOnce() + Send + 'static,
    {
        let (sender, receiver) = mpsc::channel();
        let thread_key = key.clone();
        let spawned = std::thread::Builder::new()
            .name("splog-hamlib-probe".to_string())
            .spawn(move || {
                let result = run(&thread_key);
                if sender.send(result).is_ok() {
                    wake();
                }
            });
        match spawned {
            Ok(_) => self.pending = Some((key, receiver)),
            Err(error) => {
                log::warn!("Hamlib daemon detection could not start: {error}");
                self.current = Some((key, DaemonLookup::default()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn found_everything(key: &DaemonLookupKey) -> DaemonLookup {
        DaemonLookup {
            rigctld: Some(PathBuf::from(format!("/opt/{}/rigctld", key.source))),
            rotctld: Some(PathBuf::from("/usr/bin/rotctld")),
            flatpak: false,
        }
    }

    /// Czeka (z limitem), aż wykrywanie w tle da wynik dla `key`.
    fn wait_for(probe: &mut DaemonProbe, key: &DaemonLookupKey, run: LookupFn) -> DaemonLookup {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = probe.poll_with(key, run, || {}) {
                return result.clone();
            }
            assert!(Instant::now() < deadline, "detection did not finish");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn v141_daemon_names_ports_and_windows_suffix() {
        assert_eq!(HamlibDaemon::Rigctld.binary_name(false), "rigctld");
        assert_eq!(HamlibDaemon::Rigctld.binary_name(true), "rigctld.exe");
        assert_eq!(HamlibDaemon::Rotctld.binary_name(false), "rotctld");
        assert_eq!(HamlibDaemon::Rotctld.binary_name(true), "rotctld.exe");
        assert_eq!(HamlibDaemon::Rigctld.default_port(), 4532);
        assert_eq!(HamlibDaemon::Rotctld.default_port(), 4533);
    }

    #[test]
    fn v141_flatpak_is_detected_by_the_info_file_or_the_app_id() {
        assert!(!is_flatpak(None, false));
        assert!(!is_flatpak(Some(OsStr::new("")), false), "empty FLATPAK_ID");
        assert!(is_flatpak(
            Some(OsStr::new("io.github.sp6ina.SPLogbook")),
            false
        ));
        assert!(is_flatpak(None, true), "/.flatpak-info alone is enough");
        assert!(is_flatpak(Some(OsStr::new("x")), true));
    }

    /// Wyszukiwanie w `PATH` na prawdziwych (tymczasowych) katalogach, niezależnie od tego,
    /// czy Hamlib jest zainstalowany na komputerze testowym.
    #[test]
    fn v141_search_path_finds_the_first_matching_file_only() {
        let root = tempfile::tempdir().unwrap();
        let empty = root.path().join("empty");
        let first = root.path().join("first");
        let second = root.path().join("second");
        let decoy = root.path().join("decoy");
        for dir in [&empty, &first, &second, &decoy] {
            std::fs::create_dir(dir).unwrap();
        }
        let binary = HamlibDaemon::Rotctld.binary_name(cfg!(target_os = "windows"));
        std::fs::write(first.join(&binary), b"daemon").unwrap();
        std::fs::write(second.join(&binary), b"daemon").unwrap();
        // Katalog o nazwie programu nie jest programem.
        std::fs::create_dir(decoy.join(&binary)).unwrap();

        let path_var = std::env::join_paths([
            decoy.as_path(),
            empty.as_path(),
            first.as_path(),
            second.as_path(),
        ])
        .unwrap();
        assert_eq!(
            find_in_search_path(Some(&path_var), &binary),
            Some(first.join(&binary))
        );
        let without = std::env::join_paths([empty.as_path(), decoy.as_path()]).unwrap();
        assert_eq!(find_in_search_path(Some(&without), &binary), None);
        assert_eq!(find_in_search_path(None, &binary), None);
        assert_eq!(find_in_search_path(Some(OsStr::new("")), &binary), None);
    }

    #[test]
    fn v141_hint_prefers_the_flatpak_host_then_the_local_file() {
        let found = found_everything(&DaemonLookupKey::new("system", ""));
        assert_eq!(
            hint(HamlibDaemon::Rotctld, &found, true),
            DaemonHint::Found(PathBuf::from("/usr/bin/rotctld"))
        );
        let missing = DaemonLookup::default();
        assert_eq!(
            hint(HamlibDaemon::Rigctld, &missing, true),
            DaemonHint::Install { linux: true }
        );
        assert_eq!(
            hint(HamlibDaemon::Rigctld, &missing, false),
            DaemonHint::Install { linux: false }
        );
        let sandboxed = DaemonLookup {
            flatpak: true,
            ..found
        };
        assert_eq!(
            hint(HamlibDaemon::Rigctld, &sandboxed, true),
            DaemonHint::FlatpakHost { port: 4532 }
        );
        assert_eq!(
            hint(HamlibDaemon::Rotctld, &sandboxed, true),
            DaemonHint::FlatpakHost { port: 4533 }
        );
    }

    /// Wykrywanie w tle: `poll` nie czeka na wolne I/O, wynik jest pamiętany (jedno
    /// wykrywanie na ustawienia), zmiana ustawień i „sprawdź ponownie” uruchamiają je znowu.
    #[test]
    fn v141_probe_never_blocks_and_caches_the_result_per_settings() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn slow(key: &DaemonLookupKey) -> DaemonLookup {
            CALLS.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(150));
            found_everything(key)
        }

        let mut probe = DaemonProbe::default();
        let system = DaemonLookupKey::new("system", "");
        let started = Instant::now();
        assert!(probe.poll_with(&system, slow, || {}).is_none());
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "poll must not wait for the detection"
        );
        assert!(probe.is_checking());

        let result = wait_for(&mut probe, &system, slow);
        assert_eq!(result.rigctld, Some(PathBuf::from("/opt/system/rigctld")));
        for _ in 0..100 {
            assert!(probe.poll_with(&system, slow, || {}).is_some());
        }
        assert_eq!(
            CALLS.load(Ordering::SeqCst),
            1,
            "one detection per settings"
        );

        let bundled = DaemonLookupKey::new("bundled", "");
        assert!(
            probe.poll_with(&bundled, slow, || {}).is_none(),
            "a result for other settings is never shown"
        );
        let result = wait_for(&mut probe, &bundled, slow);
        assert_eq!(result.rigctld, Some(PathBuf::from("/opt/bundled/rigctld")));
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);

        probe.refresh();
        assert!(
            probe.poll_with(&bundled, slow, || {}).is_some(),
            "the previous result stays visible while re-checking"
        );
        assert!(probe.is_checking());
        wait_for(&mut probe, &bundled, slow);
        while probe.is_checking() {
            probe.poll_with(&bundled, slow, || {});
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(CALLS.load(Ordering::SeqCst), 3);
    }

    /// Wątek wykrywania budzi interfejs (repaint) dopiero po zapisaniu wyniku, a wątek, który
    /// padł bez wyniku, daje „nie znaleziono” zamiast ponawiania w każdej klatce.
    #[test]
    fn v141_probe_wakes_the_interface_and_survives_a_failed_detection() {
        static WOKEN: AtomicUsize = AtomicUsize::new(0);
        static PANICS: AtomicUsize = AtomicUsize::new(0);
        fn panicking(_: &DaemonLookupKey) -> DaemonLookup {
            PANICS.fetch_add(1, Ordering::SeqCst);
            panic!("detection failed");
        }

        let mut probe = DaemonProbe::default();
        let key = DaemonLookupKey::new("system", "/custom/rigctld");
        let _ = probe.poll_with(&key, found_everything, || {
            WOKEN.fetch_add(1, Ordering::SeqCst);
        });
        wait_for(&mut probe, &key, found_everything);
        assert_eq!(WOKEN.load(Ordering::SeqCst), 1);

        let mut failing = DaemonProbe::default();
        let result = wait_for(&mut failing, &key, panicking);
        assert_eq!(result, DaemonLookup::default());
        for _ in 0..20 {
            assert!(failing.poll_with(&key, panicking, || {}).is_some());
        }
        assert_eq!(
            PANICS.load(Ordering::SeqCst),
            1,
            "no retry loop after a failure"
        );
    }

    #[test]
    fn v141_lookup_key_ignores_surrounding_whitespace_in_the_custom_path() {
        assert_eq!(
            DaemonLookupKey::new("system", "  /opt/x/rigctld \n"),
            DaemonLookupKey::new("system", "/opt/x/rigctld")
        );
    }
}
