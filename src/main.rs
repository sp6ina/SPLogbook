#![cfg_attr(windows, windows_subsystem = "windows")]
#![allow(clippy::too_many_lines)]
// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use splogbook::core::database::LogDatabase;
use splogbook::core::i18n::{Language, Msg, key, tr};
use splogbook::core::scp::ScpEngine;
use splogbook::core::station::AppConfig;
use splogbook::gui::app::SpLogApp;
use splogbook::gui::startup_window::StartupWindow;
use std::sync::{Arc, Mutex};

/// Domyślny filtr logu (gdy brak `RUST_LOG`). `zbus`/`tracing` (adapter AccessKit na Linuksie,
/// `v1.5.0` #8) logują handshake D-Bus na poziomie info — domyślnie tylko ostrzeżenia.
const DEFAULT_LOG_FILTER: &str = "info,zbus=warn,tracing=warn";

#[cfg(windows)]
mod win32_instance_mutex {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const MUTEX_NAMES: [&str; 2] = [
        "SPLogbook_Instance_Mutex_{C8E28541-7B21-4A9B-8F5C-4EF298F613C1}",
        "SPLogbook",
    ];

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *const c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    pub struct InstanceMutexGuard {
        handles: Vec<*mut c_void>,
    }

    /// Wynik próby objęcia muteksu instancji.
    pub enum InstanceMutexOutcome {
        Acquired(InstanceMutexGuard),
        AlreadyRunning,
    }

    const ERROR_ALREADY_EXISTS: u32 = 183;

    // SAFETY: uchwyty muteksów jądra należą do całego procesu; zamknięcie ich z innego
    // wątku (zwolnienie dla instalatora, H-01) jest poprawne.
    unsafe impl Send for InstanceMutexGuard {}

    impl InstanceMutexGuard {
        pub fn acquire() -> InstanceMutexOutcome {
            Self::acquire_named(&MUTEX_NAMES)
        }

        pub(crate) fn acquire_named(names: &[&str]) -> InstanceMutexOutcome {
            let mut handles = Vec::with_capacity(names.len());
            for name in names {
                let wide: Vec<u16> = std::ffi::OsStr::new(name)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
                if handle.is_null() {
                    let err = unsafe { GetLastError() };
                    log::warn!("CreateMutexW({name}) failed with Win32 error {err}");
                    continue;
                }
                let err = unsafe { GetLastError() };
                if err == ERROR_ALREADY_EXISTS {
                    unsafe {
                        CloseHandle(handle);
                    }
                    for handle in handles.drain(..) {
                        unsafe {
                            CloseHandle(handle);
                        }
                    }
                    return InstanceMutexOutcome::AlreadyRunning;
                }
                handles.push(handle);
            }
            InstanceMutexOutcome::Acquired(Self { handles })
        }
    }

    impl Drop for InstanceMutexGuard {
        fn drop(&mut self) {
            for handle in self.handles.drain(..) {
                if !handle.is_null() {
                    unsafe {
                        CloseHandle(handle);
                    }
                }
            }
        }
    }
}

#[cfg(all(test, windows))]
mod instance_mutex_tests {
    use super::win32_instance_mutex::{InstanceMutexGuard, InstanceMutexOutcome};

    #[test]
    fn second_instance_is_detected_and_release_allows_restart() {
        let name = format!("SPLogbook_Test_Mutex_{}", std::process::id());
        let first = InstanceMutexGuard::acquire_named(&[name.as_str()]);
        assert!(
            matches!(first, InstanceMutexOutcome::Acquired(_)),
            "first acquire must succeed"
        );

        let second = InstanceMutexGuard::acquire_named(&[name.as_str()]);
        assert!(
            matches!(second, InstanceMutexOutcome::AlreadyRunning),
            "a second instance must be refused"
        );

        drop(first);
        let third = InstanceMutexGuard::acquire_named(&[name.as_str()]);
        assert!(
            matches!(third, InstanceMutexOutcome::Acquired(_)),
            "after release the mutex is reusable"
        );
    }
}

/// Katalog danych programu w Windows.
#[cfg(windows)]
fn windows_app_dir() -> Option<std::path::PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .map(|p| std::path::PathBuf::from(p).join("SPLogbook"))
}

/// Plik ustawień: obok baz, a w starszych instalacjach bezpośrednio w katalogu programu.
fn config_file_path(config_dir: Option<&std::path::Path>) -> std::path::PathBuf {
    let Some(dir) = config_dir else {
        return std::path::PathBuf::from(splogbook::core::database::DATABASES_SUBDIR)
            .join("station_config.json");
    };
    let nested = dir
        .join(splogbook::core::database::DATABASES_SUBDIR)
        .join("station_config.json");
    let flat = dir.join("station_config.json");
    if !nested.exists() && flat.exists() {
        flat
    } else {
        nested
    }
}

/// Argumenty programu. Argument spoza Unicode (np. nazwa pliku) nie kończy programu, tylko
/// dostaje znaki zastępcze, więc nie pasuje do żadnego polecenia (`D-14-LOW-11`).
fn arguments() -> impl Iterator<Item = String> {
    std::env::args_os().map(|arg| arg.to_string_lossy().into_owned())
}

/// Wartość `--wait-for-pid <pid>` z wiersza poleceń (ponowne uruchomienie po aktualizacji).
fn wait_for_pid_argument() -> Option<u32> {
    let mut args = arguments().skip(1);
    while let Some(arg) = args.next() {
        if arg == splogbook::cloud::updater::WAIT_FOR_PID_ARG {
            return args.next().and_then(|v| v.parse().ok());
        }
    }
    None
}

/// Zastępuje ten proces programem przywróconym z kopii; wraca tylko przy błędzie.
#[cfg(unix)]
fn restart_restored_program(exe_dir: &std::path::Path) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let name = std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()));
    // Po podmianie pliku system dopisuje do nazwy „ (deleted)”.
    let name = name.as_deref().unwrap_or("SPLogbook");
    let program = exe_dir.join(name.trim_end_matches(" (deleted)"));
    std::process::Command::new(program)
        .args(std::env::args_os().skip(1))
        .exec()
}

fn main() -> Result<(), eframe::Error> {
    // Wczesna obsługa CLI diagnostyki tożsamości wersji (przed Tokio, bazą danych, audio, CAT i GUI)
    for arg in arguments().skip(1) {
        match arg.as_str() {
            "--version" | "-V" => {
                println!(
                    "SPLogbook {}",
                    splogbook::core::build_info::BuildIdentity::current().display_version()
                );
                std::process::exit(0);
            }
            "--build-info" => {
                println!(
                    "{}",
                    splogbook::core::build_info::BuildIdentity::current().format_diagnostic()
                );
                std::process::exit(0);
            }
            _ => {}
        }
    }
    // Inicjalizacja loggera diagnostycznego (RUST_LOG lub domyślnie info)
    // Nagłówek jak domyślny w env_logger: `[czas-UTC POZIOM cel] treść`, czas z jiff
    // (funkcja `humantime` w env_logger jest wyłączona, by nie dublować jiff w grafie).
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(DEFAULT_LOG_FILTER))
        .format(|buf, record| {
            use std::io::Write as _;
            let level_style = buf.default_level_style(record.level());
            writeln!(
                buf,
                "[{} {level_style}{:<5}{level_style:#} {}] {}",
                jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ"),
                record.level(),
                record.target(),
                record.args()
            )
        })
        .init();
    log::info!("SPLogbook v{} inicjalizacja...", env!("CARGO_PKG_VERSION"));

    // D-36: hook paniki z raportem w katalogu danych użytkownika jest instalowany, gdy katalog
    // danych jest znany (niżej); do tego czasu działa domyślny hook (stderr).

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Nie udało się zainicjalizować środowiska asynchronicznego Tokio");
    let _tokio_guard = rt.enter();

    // Ścieżki bazy danych i konfiguracji (XDG na Linux, APPDATA na Windows)
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    // Zdrowie po aktualizacji (health check dla updatera) - bez otwierania produkcyjnych baz danych
    if arguments().any(|arg| arg == "--check-health-startup") {
        let mut attempt_id: Option<splogbook::cloud::updater::UpdateAttemptId> = None;
        let mut proof_path: Option<std::path::PathBuf> = None;
        let mut expected_commit: Option<String> = None;
        let mut expected_version: Option<String> = None;

        let mut iter = arguments();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--update-attempt-id" => {
                    if let Some(val) = iter.next() {
                        attempt_id =
                            splogbook::cloud::updater::UpdateAttemptId::parse_str(&val).ok();
                    }
                }
                "--health-proof-path" => {
                    if let Some(val) = iter.next() {
                        proof_path = Some(std::path::PathBuf::from(val));
                    }
                }
                "--expected-commit" => {
                    if let Some(val) = iter.next() {
                        expected_commit = Some(val);
                    }
                }
                "--expected-version" => {
                    if let Some(val) = iter.next() {
                        expected_version = Some(val);
                    }
                }
                _ => {}
            }
        }

        let target_proof_path = proof_path
            .unwrap_or_else(|| exe_dir.join(splogbook::cloud::updater::HEALTH_PROOF_FILENAME));

        if let Some(aid) = attempt_id {
            let ctx = splogbook::cloud::updater::InstallationDetectionContext::default();
            let raw_inst =
                splogbook::cloud::updater::detect_installation_with_context(&exe_dir, &ctx)
                    .unwrap_or(splogbook::cloud::updater::InstallationType::UnknownInstallation);
            let inst_type = match raw_inst {
                splogbook::cloud::updater::InstallationType::UnknownInstallation => {
                    if cfg!(windows) {
                        splogbook::cloud::updater::InstallationType::WindowsPortableZip
                    } else {
                        splogbook::cloud::updater::InstallationType::LinuxPortableTarGz
                    }
                }
                other => other,
            };
            // B-03: dowód zawiera wyłącznie tożsamość tej binarki. `--expected-*` służą do
            // porównania; przy rozbieżności dowód nie powstaje i proces kończy się błędem.
            let identity = splogbook::core::build_info::BuildIdentity::current();
            let proof = match splogbook::cloud::updater::HealthProof::for_startup_check(
                aid,
                identity,
                expected_version.as_deref(),
                expected_commit.as_deref(),
                inst_type,
            ) {
                Ok(proof) => proof,
                Err(e) => {
                    eprintln!("--check-health-startup: {e}");
                    std::process::exit(3);
                }
            };
            let written = serde_json::to_vec_pretty(&proof)
                .map_err(|e| e.to_string())
                .and_then(|json| {
                    splogbook::cloud::updater::write_file_atomic_sync(&target_proof_path, &json)
                        .map_err(|e| e.to_string())
                });
            if let Err(e) = written {
                eprintln!(
                    "--check-health-startup: cannot write {}: {e}",
                    target_proof_path.display()
                );
                std::process::exit(4);
            }
        } else {
            let _ = std::fs::write(&target_proof_path, "OK");
        }

        std::process::exit(0);
    }

    // Program uruchomiony ponownie po aktualizacji czeka, aż poprzednia instancja zamknie
    // dziennik i zwolni blokadę sesji (B-01).
    if let Some(pid) = wait_for_pid_argument()
        && !splogbook::cloud::updater::process::wait_for_exit(
            pid,
            std::time::Duration::from_secs(60),
        )
    {
        log::warn!("previous SPLogbook process {pid} is still running after 60 s");
    }

    // Muteks instancji trwa do końca procesu. Aktualizacja przez Inno Setup zwalnia go
    // wcześniej, aby odłączony instalator nie czekał na `AppMutex` (H-01).
    #[cfg(windows)]
    {
        let instance_mutex_guard = match win32_instance_mutex::InstanceMutexGuard::acquire() {
            win32_instance_mutex::InstanceMutexOutcome::Acquired(guard) => guard,
            win32_instance_mutex::InstanceMutexOutcome::AlreadyRunning => {
                // Program okienkowy nie ma konsoli, więc sam `eprintln!` nikomu nic nie powie.
                let config = config_file_path(windows_app_dir().as_deref());
                let lang = AppConfig::startup_language(&config, Language::of_system);
                splogbook::gui::startup_window::tell_already_running(lang, |title, text| {
                    eprintln!("{text}");
                    rfd::MessageDialog::new()
                        .set_title(title)
                        .set_description(text)
                        .set_level(rfd::MessageLevel::Info)
                        .show();
                });
                std::process::exit(1);
            }
        };
        splogbook::cloud::updater::register_instance_mutex_release(Box::new(move || {
            drop(instance_mutex_guard);
        }));
    }

    // Wynik ostatniej aktualizacji i naprawa przerwanej, zanim otworzy się okno i dziennik.
    let update_result = splogbook::cloud::updater::consume_update_result_on_startup(&exe_dir);
    #[cfg(unix)]
    if let Ok(Some(outcome)) = &update_result
        && outcome.restart_needed
    {
        // Wróciła stara wersja, a ten proces to jeszcze nowa: dalej działa już tylko stara.
        let err = restart_restored_program(&exe_dir);
        log::error!("cannot start the restored version: {err}");
        eprintln!("Nie udało się uruchomić przywróconej wersji: {err}");
        std::process::exit(1);
    }
    if let Err(e) = &update_result {
        eprintln!("Nie udało się odczytać wyniku aktualizacji: {e}");
    }
    if let Ok(Some(outcome)) = &update_result {
        if outcome.was_success {
            eprintln!(
                "Aktualizacja zakończona sukcesem (próba {}, zachowany backup {} bajtów)",
                outcome.attempt_id, outcome.backup_retained_bytes
            );
        } else {
            eprintln!(
                "Ostatnia próba aktualizacji nie powiodła się: kategoria {:?}, kod {}",
                outcome.result_category, outcome.exit_code
            );
        }
    }

    #[cfg(windows)]
    let (app_data_dir, app_config_dir): (
        Option<std::path::PathBuf>,
        Option<std::path::PathBuf>,
    ) = {
        let base = windows_app_dir();
        (base.clone(), base)
    };

    #[cfg(not(windows))]
    let (app_data_dir, app_config_dir): (
        Option<std::path::PathBuf>,
        Option<std::path::PathBuf>,
    ) = {
        // Wykrywanie danych legacy w katalogu portable (informacja dla użytkownika, bez cichej migracji)
        let legacy = splogbook::core::xdg::detect_legacy_portable_user_data(&exe_dir);
        if !legacy.is_empty() {
            eprintln!(
                "INFO [M3-F]: Wykryto {} plików danych użytkownika w katalogu portable ({}). Dane są chronione i nie podlegają modyfikacji.",
                legacy.len(),
                exe_dir.display()
            );
        }

        match splogbook::core::xdg::XdgPaths::resolve() {
            Ok(xdg) => (Some(xdg.data_home), Some(xdg.config_home)),
            Err(e) => {
                log::warn!("Nie można rozwiązać ścieżek XDG ({e}); używam katalogu roboczego.");
                (None, None)
            }
        }
    };

    // D-36: raporty awarii w katalogu danych użytkownika (nigdy obok pliku wykonywalnego —
    // Program Files, /opt, AppImage i Flatpak są tylko do odczytu). Bez katalogu danych:
    // katalog tymczasowy systemu.
    let crash_dir = app_data_dir
        .as_ref()
        .map_or_else(
            || std::env::temp_dir().join("SPLogbook"),
            std::path::PathBuf::clone,
        )
        .join(splogbook::core::crash_report::CRASHES_SUBDIR);
    splogbook::core::crash_report::install_panic_hook(crash_dir.clone());

    // Dziennik główny (SQLite WAL) — kanoniczny katalog danych użytkownika (z fallbackiem
    // do katalogu roboczego wyłącznie gdy nie można rozwiązać app_data_dir).
    let log_db_path = app_data_dir.as_ref().map_or_else(
        || {
            std::path::PathBuf::from(splogbook::core::database::DATABASES_SUBDIR)
                .join(splogbook::core::database::DEFAULT_LOG_DB_FILE)
        },
        |dir| splogbook::core::database::default_log_db_path(dir),
    );

    // Czysty profil: katalog `databases` nie istnieje. Błąd tworzenia nie jest już połykany —
    // `LogDatabase::open` powtórzy próbę i zwróci czytelny komunikat z przyczyną.
    if let Err(e) = splogbook::core::database::ensure_parent_dir(&log_db_path) {
        log::error!(
            "Nie można utworzyć katalogu bazy danych dla {}: {e}",
            log_db_path.display()
        );
        eprintln!(
            "Nie można utworzyć katalogu bazy danych dla {}: {e}",
            log_db_path.display()
        );
    }

    // Dane referencyjne: pliki krajów, reguły regionalne i nadpisania użytkownika
    // z katalogu danych. Brak danych daje pusty, poprawny stan — bez pobierania i bez paniki.
    let reference_context = splogbook::core::reference::loader::ReferenceContext {
        root: splogbook::core::reference::loader::reference_root_for(&log_db_path),
    };
    let (prefix_matcher, reference_status) =
        splogbook::core::reference::loader::build_prefix_matcher(&reference_context.root);
    prefix_matcher.publish_wae_calls();
    log::info!("reference data: {reference_status:?}");
    let table_status =
        splogbook::core::reference::loader::reload_user_tables(&reference_context.root);
    log::info!("user reference tables: {table_status:?}");
    splogbook::core::reference::loader::set_context(reference_context);

    let config_file_path = config_file_path(app_config_dir.as_deref());

    // Okna błędów przy starcie mówią językiem zapisanym w konfiguracji.
    let first_run = matches!(config_file_path.try_exists(), Ok(false));
    let startup_lang = AppConfig::startup_language(&config_file_path, Language::of_system);

    // `3.2`: baza, która czeka na migrację, przechodzi ją w oknie programu z podglądem. Każda
    // inna otwiera się tu, jak dotąd.
    let pending_migration = LogDatabase::pending_migration(&log_db_path);
    let opened = pending_migration
        .is_none()
        .then(|| LogDatabase::open(&log_db_path))
        .transpose();
    let log_db = match opened {
        Ok(db) => db,
        Err(e) => {
            let err_msg = Msg::new(key::STARTUP_DB_ERROR_BODY)
                .arg("path", log_db_path.display())
                .arg("err", &e)
                .text(startup_lang);
            eprintln!("{err_msg}");
            let should_continue = rfd::MessageDialog::new()
                .set_title(tr(key::STARTUP_DB_ERROR_TITLE, startup_lang))
                .set_description(&err_msg)
                .set_level(rfd::MessageLevel::Error)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if !matches!(should_continue, rfd::MessageDialogResult::Yes) {
                std::process::exit(1);
            }
            let memory = LogDatabase::open_in_memory()
                .expect("Nie udało się utworzyć nawet tymczasowej bazy danych w pamięci");
            Some(memory)
        }
    };

    // `v1.5.0` #5 (O10, „okno najpierw”): podpowiedzi SCP (MASTER.SCP + znaki aktywnego
    // dziennika), `LogIndex` i dyplomy ładuje worker `log-load` po pierwszej klatce; przed nią
    // otwierane są tylko dane referencyjne i baza.
    let scp = ScpEngine::new();

    if let Err(e) = splogbook::core::database::ensure_parent_dir(&config_file_path) {
        log::warn!(
            "Nie można utworzyć katalogu konfiguracji dla {}: {e}",
            config_file_path.display()
        );
    }

    // H-07: błąd magazynu poświadczeń i nieczytelny plik konfiguracji to różne komunikaty.
    // Po zgodzie operatora program startuje w trybie awaryjnym: plik na dysku nie jest
    // zapisywany automatycznie, dopóki operator jawnie nie zapisze ustawień.
    let (app_config, config_auto_save_disabled) = match AppConfig::load_from_file(&config_file_path)
    {
        Ok(mut config) => {
            if first_run {
                config.current_language = startup_lang.code().to_string();
            }
            // Bez kopii uszkodzonego pliku program sam go nie nadpisuje.
            let no_copy = (config.repair.as_ref()).is_some_and(|repair| repair.copy.is_none());
            (config, no_copy)
        }
        Err(error) => {
            let credentials = error.is_credentials();
            let (title, body) = if credentials {
                (
                    key::STARTUP_CREDENTIALS_TITLE,
                    key::STARTUP_CREDENTIALS_BODY,
                )
            } else {
                (
                    key::STARTUP_CONFIG_INVALID_TITLE,
                    key::STARTUP_CONFIG_INVALID_BODY,
                )
            };
            let message = Msg::new(body)
                .arg("path", config_file_path.display())
                .arg("err", &error)
                .text(startup_lang);
            log::error!("{message}");
            let should_continue = rfd::MessageDialog::new()
                .set_title(tr(title, startup_lang))
                .set_description(&message)
                .set_level(rfd::MessageLevel::Warning)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if !matches!(should_continue, rfd::MessageDialogResult::Yes) {
                std::process::exit(1);
            }
            if !credentials
                && let Err(e) = splogbook::core::config_repair::keep_copy(&config_file_path)
            {
                log::warn!("no copy of the damaged settings: {e}");
            }
            let config = if credentials {
                AppConfig::load_without_secrets(&config_file_path).unwrap_or_default()
            } else {
                AppConfig::default()
            };
            (config, true)
        }
    };

    let prefix_matcher_arc = Arc::new(prefix_matcher);
    let scp_arc = Arc::new(Mutex::new(scp));

    // Ikona aplikacji
    let icon_data = eframe::egui::IconData {
        rgba: include_bytes!("../assets/icon.rgba").to_vec(),
        width: 256,
        height: 256,
    };

    // Przywracanie geometrii okna głównego (pozycja na dowolnym monitorze,
    // rozmiar oraz stan maksymalizacji) zapisanej przy poprzednim zamknięciu.
    let mut viewport_builder = eframe::egui::ViewportBuilder::default()
        .with_title("SPLogbook")
        .with_inner_size(app_config.main_window_size.unwrap_or([1400.0, 900.0]))
        .with_min_inner_size([960.0, 600.0])
        .with_icon(std::sync::Arc::new(icon_data))
        .with_active(true);
    if let Some([x, y]) = app_config.main_window_pos {
        viewport_builder = viewport_builder.with_position(eframe::egui::pos2(x, y));
    }
    if app_config.main_window_maximized {
        viewport_builder = viewport_builder.with_maximized(true);
    }

    let options = eframe::NativeOptions {
        viewport: viewport_builder,
        ..Default::default()
    };

    // D-36: znacznik sesji — pozostawiony przez awarię spoza hooka (OOM, zabicie procesu)
    // daje raport nieczystego zamknięcia przy następnym starcie.
    let session = splogbook::core::crash_report::begin_session(
        &crash_dir,
        splogbook::core::build_info::BuildIdentity::current(),
    );
    let gui_crash_dir = crash_dir.clone();
    let update_dir = exe_dir.clone();
    let result = eframe::run_native(
        "SPLogbook",
        options,
        Box::new(move |cc| {
            let (window_config, window_path) = (app_config.clone(), log_db_path.clone());
            let build = move |ctx: &eframe::egui::Context, db, session| {
                let mut app = SpLogApp::new(
                    ctx,
                    Arc::new(Mutex::new(db)),
                    prefix_matcher_arc,
                    scp_arc,
                    app_config,
                    config_file_path,
                    log_db_path,
                    config_auto_save_disabled,
                    session,
                );
                app.load_crash_reports(gui_crash_dir);
                app.report_update_result(&update_result, &update_dir);
                app
            };
            let ctx = &cc.egui_ctx;
            if let Some(db) = log_db {
                return Ok(Box::new(build(ctx, db, None)));
            }
            let pending = pending_migration.ok_or("the log database is not open")?;
            let build = Box::new(build);
            let window = StartupWindow::new(ctx, window_path, pending, &window_config, build);
            Ok(Box::new(window))
        }),
    );
    // Czyste zamknięcie (także gdy okno nie wystartowało): znacznik sesji usunięty.
    session.end_clean();
    result
}
