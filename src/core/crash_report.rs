// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Lokalne raporty awarii (D-36, STAGE-V141 #8).
//!
//! * **Hook paniki** zapisuje `crash_*.log` w katalogu danych użytkownika (`<dane>/crashes`),
//!   nie obok pliku wykonywalnego (Program Files, `/opt`, AppImage i Flatpak są tylko do
//!   odczytu). Hook nie bierze żadnej blokady aplikacji: najpierw bezpośredni zapis pliku,
//!   potem stderr i log; ponowna panika w hooku (ten sam wątek) kończy się samym stderr.
//! * **Raport** zawiera `BuildIdentity`, czas UTC, nazwę wątku, komunikat, miejsce z
//!   `PanicHookInfo::location()` (działa mimo `strip = true`) i stos `{:#}` z adresami ramek
//!   oraz adres kotwicy [`crash_anchor`] — razem z plikiem symboli z CI pozwala to
//!   zsymbolizować stos offline (`scripts/symbolize_crash_report.py`). Ścieżka katalogu
//!   domowego i nazwa użytkownika są zamazane, sekrety i dane lokalizacji usunięte.
//! * **Znacznik sesji** (`session_active`) wykrywa zamknięcie bez hooka (OOM, zabicie
//!   procesu, awaria natywna): przy następnym starcie powstaje raport `unclean_*.log`,
//!   chyba że sesję wyjaśnia już świeży `crash_*.log`.
//! * **Retencja:** najwyżej [`MAX_KEPT_REPORTS`] raportów. **Zero wysyłki sieciowej.**

use crate::core::build_info::BuildIdentity;
use crate::core::redact::{
    AUTHORIZATION_KEYS, LOCATION_KEYS, QTH_KEYS, SPACED_SECRET_KEYS, ValueEnd, redact_home,
    redact_keys, redact_keys_until, redact_sensitive_info,
};
use std::cell::Cell;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// Podkatalog raportów w katalogu danych użytkownika.
pub const CRASHES_SUBDIR: &str = "crashes";
/// Znacznik trwającej sesji (usuwany przy czystym zamknięciu).
pub const SESSION_MARKER_FILE: &str = "session_active";
/// Najwięcej zachowanych raportów (najstarsze są usuwane przy starcie).
pub const MAX_KEPT_REPORTS: usize = 20;
/// Pełna nazwa symbolu kotwicy (dla skryptu symbolizacji).
pub const ANCHOR_SYMBOL: &str = "splogbook::core::crash_report::crash_anchor";

const PANIC_PREFIX: &str = "crash_";
const UNCLEAN_PREFIX: &str = "unclean_";
const REPORT_SUFFIX: &str = ".log";
/// Raport obejrzany/odrzucony przez użytkownika (nie jest już proponowany przy starcie).
const SEEN_SUFFIX: &str = ".seen.log";

/// Funkcja-kotwica: jej adres w chwili awarii, porównany z adresem w pliku symboli, daje
/// przesunięcie ładowania modułu (ASLR) potrzebne do symbolizacji adresów stosu.
#[inline(never)]
pub fn crash_anchor() -> u32 {
    std::hint::black_box(0x5350_4C47)
}

/// Adres kotwicy w bieżącym procesie.
pub fn anchor_address() -> usize {
    crash_anchor as fn() -> u32 as usize
}

/// Zamazywanie danych osobistych w treści raportu.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    homes: Vec<String>,
    user: Option<String>,
}

impl Redactor {
    pub fn new(homes: Vec<String>, user: Option<String>) -> Self {
        Self { homes, user }
    }

    /// Katalog domowy i nazwa użytkownika z bieżącego środowiska (odczyt przy instalacji
    /// hooka, nie w czasie paniki).
    pub fn from_environment() -> Self {
        let mut homes = Vec::new();
        for var in ["HOME", "USERPROFILE"] {
            if let Some(value) = std::env::var_os(var)
                && let Some(value) = value.to_str()
                && !value.trim().is_empty()
            {
                homes.push(value.trim().to_string());
            }
        }
        // Katalogi danych bywają poza katalogiem domowym.
        for var in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "APPDATA",
            "LOCALAPPDATA",
        ] {
            if let Ok(value) = std::env::var(var)
                && value.trim().len() > 3
                && !homes.iter().any(|home| value.trim().starts_with(home))
            {
                homes.push(value.trim().to_string());
            }
        }
        let user = ["USERNAME", "USER", "LOGNAME"]
            .iter()
            .find_map(|var| std::env::var(var).ok())
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        Self { homes, user }
    }

    /// Kolejność ma znaczenie (audyt CRIT-01): najpierw sekrety (w tym `Bearer <token>`), potem
    /// cały nagłówek `Authorization` ze schematem (`Basic <base64>`) do końca linii, klucze JSON,
    /// a na końcu lokalizacja (tokeny) i wielowyrazowe QTH.
    pub fn redact(&self, text: &str) -> String {
        let text = redact_home(text, &self.homes, self.user.as_deref());
        let text = redact_sensitive_info(&text);
        let text = redact_keys_until(&text, AUTHORIZATION_KEYS, ValueEnd::Line);
        let text = redact_keys(&text, SPACED_SECRET_KEYS);
        let text = redact_keys(&text, LOCATION_KEYS);
        redact_keys_until(&text, QTH_KEYS, ValueEnd::Phrase)
    }
}

/// Dane z chwili paniki potrzebne do raportu.
#[derive(Debug, Clone)]
pub struct PanicDetails {
    pub thread: String,
    pub message: String,
    pub location: Option<String>,
    pub backtrace: String,
    pub anchor_address: usize,
}

impl PanicDetails {
    /// Zbiera szczegóły z informacji hooka (stos przechwytywany zawsze, niezależnie od
    /// `RUST_BACKTRACE`).
    pub fn capture(info: &std::panic::PanicHookInfo<'_>) -> Self {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<non-string panic payload>".to_string());
        Self {
            thread: std::thread::current()
                .name()
                .unwrap_or("<unnamed>")
                .to_string(),
            message,
            location: info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())),
            backtrace: format!("{:#}", std::backtrace::Backtrace::force_capture()),
            anchor_address: anchor_address(),
        }
    }
}

/// Treść raportu paniki (już zredagowana).
pub fn panic_report(
    identity: &BuildIdentity,
    details: &PanicDetails,
    time_utc: &str,
    redactor: &Redactor,
) -> String {
    let mut report = String::new();
    let _ = writeln!(report, "SPLogbook crash report");
    let _ = writeln!(report, "kind: panic");
    write_identity(&mut report, identity, time_utc);
    let _ = writeln!(report, "thread: {}", redactor.redact(&details.thread));
    let _ = writeln!(report, "message: {}", redactor.redact(&details.message));
    let _ = writeln!(
        report,
        "location: {}",
        details
            .location
            .as_deref()
            .map_or_else(|| "<unknown>".to_string(), |l| redactor.redact(l))
    );
    let _ = writeln!(report, "anchor_symbol: {ANCHOR_SYMBOL}");
    let _ = writeln!(report, "anchor_address: {:#x}", details.anchor_address);
    let _ = writeln!(report, "backtrace:");
    let _ = writeln!(report, "{}", redactor.redact(&details.backtrace));
    report
}

fn write_identity(report: &mut String, identity: &BuildIdentity, time_utc: &str) {
    let _ = writeln!(report, "format: 1");
    let _ = writeln!(report, "time_utc: {time_utc}");
    let _ = writeln!(report, "version: {}", identity.package_version);
    let _ = writeln!(
        report,
        "commit: {}{}",
        identity.git_commit_hash,
        if identity.git_dirty { " (dirty)" } else { "" }
    );
    let _ = writeln!(report, "profile: {}", identity.profile.as_str());
    let _ = writeln!(report, "target: {}", identity.target_platform());
}

/// Bieżący czas UTC w formacie raportu i nazwy pliku.
fn now_utc() -> (String, String) {
    let now = jiff::Timestamp::now();
    (
        now.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        now.strftime("%Y%m%dT%H%M%S%.3f")
            .to_string()
            .replace('.', "_"),
    )
}

static REPORT_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Zapisuje raport jako nowy plik `<prefix><czas>_<pid>_<n>.log` (nigdy nie nadpisuje).
fn write_report(dir: &Path, prefix: &str, stamp: &str, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let n = REPORT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(
        "{prefix}{stamp}_{}_{n}{REPORT_SUFFIX}",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(path)
}

/// Konfiguracja hooka ustalona przy starcie (bez odczytów środowiska w czasie paniki).
struct HookConfig {
    dir: PathBuf,
    redactor: Redactor,
}

static HOOK_CONFIG: OnceLock<HookConfig> = OnceLock::new();

thread_local! {
    /// Wątek jest w trakcie obsługi paniki (ochrona przed paniką w hooku).
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
}

/// Instaluje hook paniki zapisujący raporty w `crash_dir`. Wołane raz przy starcie.
pub fn install_panic_hook(crash_dir: PathBuf) {
    // Inicjalizacja przed paniką: w hooku tylko odczyt gotowych wartości.
    let _ = BuildIdentity::current();
    let _ = anchor_address();
    let _ = HOOK_CONFIG.set(HookConfig {
        dir: crash_dir,
        redactor: Redactor::from_environment(),
    });
    std::panic::set_hook(Box::new(panic_hook));
}

fn panic_hook(info: &std::panic::PanicHookInfo<'_>) {
    let reentered = IN_HOOK.try_with(|flag| flag.replace(true)).unwrap_or(true);
    if reentered {
        let _ = writeln!(std::io::stderr(), "SPLogbook: panic while handling a panic");
        return;
    }
    let mut written: Option<PathBuf> = None;
    if let Some(config) = HOOK_CONFIG.get() {
        let details = PanicDetails::capture(info);
        let (time, stamp) = now_utc();
        let report = panic_report(BuildIdentity::current(), &details, &time, &config.redactor);
        // 1. Plik na dysk — zanim cokolwiek, co może trzymać blokadę (stderr, logger).
        written = write_report(&config.dir, PANIC_PREFIX, &stamp, &report).ok();
    }
    // 2. Dopiero teraz stderr i log.
    let where_ = written
        .as_deref()
        .map_or_else(|| "<not written>".to_string(), |p| p.display().to_string());
    // Strumień błędów bywa zapisywany w dzienniku systemu, więc obowiązuje go ta sama redakcja
    // co plik (`D-10-MED-01`).
    let redactor = HOOK_CONFIG.get().map(|config| config.redactor.clone());
    let text = diagnostic_line(&redactor.unwrap_or_default(), &info.to_string(), &where_);
    let _ = writeln!(std::io::stderr(), "SPLogbook: {text}");
    log::error!("{text}");
    let _ = IN_HOOK.try_with(|flag| flag.set(false));
}

/// Zdanie o awarii dla strumienia błędów i dziennika programu, bez danych osobistych.
fn diagnostic_line(redactor: &Redactor, message: &str, report: &str) -> String {
    let message = redactor.redact(message);
    let report = redactor.redact(report);
    format!("unexpected error: {message} (crash report: {report})")
}

/// Raport czekający na decyzję użytkownika.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReport {
    pub path: PathBuf,
    pub file_name: String,
    /// `true` dla raportu nieczystego zamknięcia (bez paniki).
    pub unclean: bool,
}

fn is_report_name(name: &str) -> bool {
    (name.starts_with(PANIC_PREFIX) || name.starts_with(UNCLEAN_PREFIX))
        && name.ends_with(REPORT_SUFFIX)
}

/// Część nazwy służąca do sortowania chronologicznego (czas po prefiksie).
fn chronological_key(name: &str) -> &str {
    name.strip_prefix(PANIC_PREFIX)
        .or_else(|| name.strip_prefix(UNCLEAN_PREFIX))
        .unwrap_or(name)
}

/// Raporty w katalogu (także obejrzane), od najstarszego.
fn all_reports(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut reports: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            is_report_name(&name).then(|| (name, e.path()))
        })
        .collect();
    reports.sort_by(|a, b| chronological_key(&a.0).cmp(chronological_key(&b.0)));
    reports
}

/// Usuwa najstarsze raporty ponad `keep`. Zwraca liczbę usuniętych.
pub fn enforce_retention(dir: &Path, keep: usize) -> usize {
    let reports = all_reports(dir);
    let excess = reports.len().saturating_sub(keep);
    reports
        .iter()
        .take(excess)
        .filter(|(_, path)| std::fs::remove_file(path).is_ok())
        .count()
}

/// Raporty jeszcze nieobejrzane, od najnowszego.
pub fn pending_reports(dir: &Path) -> Vec<PendingReport> {
    let mut pending: Vec<PendingReport> = all_reports(dir)
        .into_iter()
        .filter(|(name, _)| !name.ends_with(SEEN_SUFFIX))
        .map(|(file_name, path)| PendingReport {
            unclean: file_name.starts_with(UNCLEAN_PREFIX),
            path,
            file_name,
        })
        .collect();
    pending.reverse();
    pending
}

/// Oznacza raport jako obejrzany (`x.log` → `x.seen.log`); nie wraca przy kolejnym starcie.
pub fn acknowledge(report: &PendingReport) -> std::io::Result<PathBuf> {
    let stem = report
        .file_name
        .strip_suffix(REPORT_SUFFIX)
        .unwrap_or(&report.file_name);
    let target = report.path.with_file_name(format!("{stem}{SEEN_SUFFIX}"));
    std::fs::rename(&report.path, &target)?;
    Ok(target)
}

/// Najwięcej prób zablokowania znacznika, którego plik jest w tym czasie podmieniany.
const MARKER_LOCK_ATTEMPTS: usize = 8;

/// Przerwa przed ponownym otwarciem znacznika, którego plik jest właśnie usuwany (Windows).
const MARKER_BUSY_DELAY: std::time::Duration = std::time::Duration::from_millis(10);
/// Windows: plik otwarty bez zgodnego trybu współdzielenia.
const ERROR_SHARING_VIOLATION: i32 = 32;
/// Windows: brak dostępu, także do pliku czekającego na usunięcie (`DELETE_PENDING`).
const ERROR_ACCESS_DENIED: i32 = 5;

#[cfg(windows)]
const FILE_SHARE_READ: u32 = 0x0000_0001;
#[cfg(windows)]
const FILE_SHARE_WRITE: u32 = 0x0000_0002;

/// Opcje otwarcia pliku znacznika sesji (bez obcinania przed zdobyciem blokady). Windows:
/// bez `FILE_SHARE_DELETE` (`10B.1a`, `A-MED-02`) — nazwy pliku trzymanego przez instancję nie
/// da się usunąć (`DELETE_PENDING`), a otwarcie przez drugą instancję się udaje.
fn marker_open_options() -> std::fs::OpenOptions {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    options
}

/// Czy zablokowany uchwyt wskazuje plik, który nadal leży pod `path` (`A-MED-02`). Unix:
/// `flock` blokuje i-węzeł, nie ścieżkę — uchwyt otwarty tuż przed czystym wyjściem
/// poprzedniego właściciela (opróżnienie, `unlink`, zwolnienie) blokuje odpięty i-węzeł.
#[cfg(unix)]
pub(crate) fn locked_file_is_at(file: &std::fs::File, path: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let held = file.metadata()?;
    match std::fs::metadata(path) {
        Ok(on_disk) => Ok(held.dev() == on_disk.dev() && held.ino() == on_disk.ino()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Windows: bez `FILE_SHARE_DELETE` nazwy otwartego pliku nie da się usunąć ani podmienić.
#[cfg(not(unix))]
pub(crate) fn locked_file_is_at(_: &std::fs::File, _: &Path) -> std::io::Result<bool> {
    Ok(true)
}

/// Czy błąd otwarcia znacznika mija sam, gdy inna instancja kończy usuwanie pliku (`10B.1g`,
/// `R1-MED-01`). Dotyczy tylko Windows; na Uniksie te numery znaczą co innego.
fn marker_open_is_transient(error: &std::io::Error, windows: bool) -> bool {
    windows
        && matches!(
            error.raw_os_error(),
            Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED)
        )
}

/// Otwiera znacznik sesji `path` i zakłada nieblokującą, wyłączną blokadę (LOW-01, F-09).
///
/// `Ok(Some(_))` — blokada na pliku, który leży pod `path`; `Ok(None)` — blokadę trzyma inna
/// instancja. `10B.1a` (`A-MED-02`): blokada na pliku odpiętym albo podmienionym w trakcie
/// (czyste wyjście poprzedniego właściciela) jest zwalniana, a otwarcie ponawiane.
pub(crate) fn lock_session_marker(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    lock_session_marker_with(
        path,
        |path| marker_open_options().open(path),
        false,
        cfg!(windows),
        |_| {},
    )
}

/// Jak [`lock_session_marker`], ale blokada jest współdzielona: plik może mieć wielu naraz.
pub(crate) fn lock_marker_shared(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    lock_session_marker_with(
        path,
        |path| marker_open_options().open(path),
        true,
        cfg!(windows),
        |_| {},
    )
}

/// Jak [`lock_session_marker`]; `open` i `windows` podstawia test ponowień, a `after_open`
/// działa między otwarciem a blokadą (testy wyścigu).
fn lock_session_marker_with(
    path: &Path,
    mut open: impl FnMut(&Path) -> std::io::Result<std::fs::File>,
    shared: bool,
    windows: bool,
    mut after_open: impl FnMut(&Path),
) -> std::io::Result<Option<std::fs::File>> {
    for attempt in 1..=MARKER_LOCK_ATTEMPTS {
        let file = match open(path) {
            Ok(file) => file,
            Err(e) if attempt < MARKER_LOCK_ATTEMPTS && marker_open_is_transient(&e, windows) => {
                std::thread::sleep(MARKER_BUSY_DELAY);
                continue;
            }
            Err(e) => return Err(e),
        };
        after_open(path);
        let locked = if shared {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match locked {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        if locked_file_is_at(&file, path)? {
            return Ok(Some(file));
        }
        // Plik zniknął albo został podmieniony — zwolnij blokadę martwego pliku i spróbuj znowu.
        drop(file);
    }
    Err(std::io::Error::other(format!(
        "the session marker {} kept being replaced while locking it",
        path.display()
    )))
}

/// Czyste zwolnienie znacznika: opróżnienie pod blokadą, potem usunięcie nazwy i zamknięcie
/// uchwytu. Unix: `unlink` przed zamknięciem (instancja, która otworzy stary i-węzeł, wykryje
/// to w [`lock_session_marker`]). Windows (`A-MED-02`): zamknięcie przed usunięciem —
/// bez `FILE_SHARE_DELETE` własny uchwyt blokowałby usunięcie, a jeśli inna instancja zdążyła
/// otworzyć opróżniony plik, usunięcie zawodzi i nie wywołuje `DELETE_PENDING`.
pub(crate) fn release_session_marker(file: std::fs::File, path: &Path) -> std::io::Result<()> {
    let emptied = file.set_len(0);
    #[cfg(windows)]
    drop(file);
    let removed = std::fs::remove_file(path);
    #[cfg(not(windows))]
    drop(file);
    marker_release_result(emptied, removed, cfg!(windows))
}

/// Wynik zwolnienia znacznika. Brak pliku to sukces. Windows (`10B.1g`, `R1-MED-01`): plik
/// otwarty przez inną instancję (`ERROR_SHARING_VIOLATION`) należy już do niej, a jest pusty.
/// Nieudane opróżnienie zawsze jest błędem: niepusty znacznik wygląda jak ślad awarii.
fn marker_release_result(
    emptied: std::io::Result<()>,
    removed: std::io::Result<()>,
    windows: bool,
) -> std::io::Result<()> {
    emptied?;
    match removed {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) if windows && e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(()),
        other => other,
    }
}

/// Wynik rozpoczęcia sesji.
#[derive(Debug)]
pub struct SessionStart {
    /// Raport nieczystego zamknięcia poprzedniej sesji (jeśli powstał).
    pub unclean_report: Option<PathBuf>,
    marker: PathBuf,
    /// Wyłączna blokada pliku znacznika trzymana przez właściciela sesji (`None`, gdy blokadę
    /// trzymała już inna działająca instancja albo otwarcie pliku nie powiodło się — w takim
    /// przypadku ta instancja nie zmienia ani nie usuwa znacznika przy wyjściu).
    lock_file: Option<std::fs::File>,
}

impl SessionStart {
    /// Czy ta instancja jest właścicielem znacznika sesji (utrzymała wyłączną blokadę pliku).
    pub fn is_owner(&self) -> bool {
        self.lock_file.is_some()
    }

    /// Czyste zamknięcie: opróżnia i usuwa znacznik sesji, jeśli ta instancja jest jego
    /// właścicielem. Nie jest wołane przy panice (`abort`) ani przy zabiciu procesu, więc
    /// niepusty znacznik zostaje dla następnego startu po zwolnieniu blokady przez system.
    pub fn end_clean(self) {
        if let Some(file) = self.lock_file {
            // Plik jest opróżniany pod blokadą przed usunięciem i zamknięciem uchwytu,
            // więc równoległy start nigdy nie uzna czystego wyjścia za awarię.
            if let Err(e) = release_session_marker(file, &self.marker) {
                log::warn!("cannot release the session marker: {e}");
            }
        }
    }

    pub fn marker_path(&self) -> &Path {
        &self.marker
    }
}

/// Rozpoczyna sesję: zakłada nieblokującą wyłączną blokadę na znaczniku `session_active`
/// (LOW-01), wykrywa nieczyste zamknięcie poprzedniej (pozostały niepusty znacznik bez
/// świeższego `crash_*.log`), zapisuje nowy znacznik i stosuje retencję.
///
/// Jeśli blokadę trzyma już inna żywa instancja aplikacji, nie generuje fałszywego raportu
/// `unclean_*.log` i nie narusza jej znacznika.
pub fn begin_session(dir: &Path, identity: &BuildIdentity) -> SessionStart {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let marker = dir.join(SESSION_MARKER_FILE);
    let mut unclean_report = None;
    let mut lock_file = None;

    // LOW-01: gdy blokadę trzyma inna żywa instancja (albo system plików nie obsługuje blokad /
    // zgłosił błąd I/O), nie emitujemy fałszywego raportu nieczystego zamknięcia i nie ruszamy
    // znacznika.
    if std::fs::create_dir_all(dir).is_ok()
        && let Ok(Some(mut file)) = lock_session_marker(&marker)
    {
        // Odczyt poprzedniej treści i czasu modyfikacji przed nadpisaniem znacznika.
        let marker_time = file.metadata().and_then(|m| m.modified()).ok();
        let mut previous = String::new();
        let _ = file.read_to_string(&mut previous);
        if !previous.trim().is_empty() {
            let explained_by_panic = marker_time.is_some_and(|since| {
                all_reports(dir).iter().any(|(name, path)| {
                    name.starts_with(PANIC_PREFIX)
                        && std::fs::metadata(path)
                            .and_then(|m| m.modified())
                            .is_ok_and(|t| t >= since)
                })
            });
            if !explained_by_panic {
                let (time, stamp) = now_utc();
                let mut report = String::new();
                let _ = writeln!(report, "SPLogbook crash report");
                let _ = writeln!(report, "kind: unclean_shutdown");
                write_identity(&mut report, identity, &time);
                let _ = writeln!(
                    report,
                    "details: the previous session ended without a clean exit and without a \
                     panic report (e.g. the process was killed, ran out of memory or crashed \
                     outside Rust)."
                );
                let _ = writeln!(report, "previous_session:");
                for line in previous.lines() {
                    let _ = writeln!(report, "  {line}");
                }
                unclean_report = write_report(dir, UNCLEAN_PREFIX, &stamp, &report).ok();
            }
        }

        let (time, _) = now_utc();
        let mut content = String::new();
        write_identity(&mut content, identity, &time);
        let _ = writeln!(content, "pid: {}", std::process::id());
        if file.seek(SeekFrom::Start(0)).is_ok() && file.set_len(0).is_ok() {
            let _ = file.write_all(content.as_bytes());
            let _ = file.flush();
        }
        lock_file = Some(file);
    }

    enforce_retention(dir, MAX_KEPT_REPORTS);
    SessionStart {
        unclean_report,
        marker,
        lock_file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> &'static BuildIdentity {
        BuildIdentity::current()
    }

    fn details() -> PanicDetails {
        PanicDetails {
            thread: "splog-plugins".to_string(),
            message: "boom at C:\\Users\\Jan\\AppData\\x token=abc123 gridsquare=JO81LC Authorization: Bearer-xyz"
                .to_string(),
            location: Some("src/gui/app.rs:12:5".to_string()),
            backtrace: "   0: 0x7ff6aa001000 - <unknown>\n   1: 0x7ff6aa002000 - <unknown>\n\
                        at /home/jan/.cargo/registry/src/x.rs:1"
                .to_string(),
            anchor_address: 0x7ff6_aa00_0500,
        }
    }

    fn redactor() -> Redactor {
        Redactor::new(
            vec!["C:\\Users\\Jan".to_string(), "/home/jan".to_string()],
            Some("Jan".to_string()),
        )
    }

    #[test]
    fn v141_panic_report_has_identity_location_thread_stack_and_anchor() {
        let report = panic_report(
            identity(),
            &details(),
            "2026-12-07T10:00:00.000Z",
            &redactor(),
        );
        for expected in [
            "kind: panic",
            "format: 1",
            "time_utc: 2026-12-07T10:00:00.000Z",
            &format!("version: {}", identity().package_version),
            &format!("commit: {}", identity().git_commit_hash),
            &format!("target: {}", identity().target_platform()),
            "thread: splog-plugins",
            "location: src/gui/app.rs:12:5",
            "anchor_symbol: splogbook::core::crash_report::crash_anchor",
            "anchor_address: 0x7ff6aa000500",
            "backtrace:",
            "0: 0x7ff6aa001000 - <unknown>",
        ] {
            assert!(report.contains(expected), "missing `{expected}`:\n{report}");
        }
    }

    #[test]
    fn v141_panic_report_masks_home_user_secrets_and_location() {
        let report = panic_report(identity(), &details(), "t", &redactor());
        for leaked in ["Users\\Jan", "/home/jan", "abc123", "JO81LC", "Bearer-xyz"] {
            assert!(!report.contains(leaked), "`{leaked}` leaked:\n{report}");
        }
        assert!(report.contains("boom at ~\\AppData\\x"), "{report}");
        assert!(report.contains("at ~/.cargo/registry"), "{report}");
        assert!(report.contains("[REDACTED]"));
    }

    /// Audyt CRIT-01 / MED-03: nagłówki `Authorization`, wartości w cudzysłowie (`{:?}`, JSON),
    /// wielowyrazowe QTH i polskie znaki w ścieżce domowej nie przeciekają do raportu.
    #[test]
    fn v141_audit_crash_report_redaction_covers_headers_quotes_qth_and_unicode_homes() {
        let redactor = Redactor::new(
            vec!["C:\\Users\\Łukasz".to_string()],
            Some("Łukasz".to_string()),
        );
        let mut details = details();
        details.message = [
            "request failed: Authorization: Bearer eyJhbGciOi.payload.sig",
            "proxy: authorization: Basic dXNlcjpodW50ZXIy",
            r#"cfg: Config { password: "hunter2", token: "abc", gridsquare: "JO81LC" }"#,
            r#"body: {"password":"hun\"ter2","api_key": "k-77","qth":"Nowy Sącz"}"#,
            "station qth=Nowy Sącz, power=100",
            r"path c:\users\łukasz\AppData\x and D:\logs\ŁUKASZ\y",
        ]
        .join("\n");
        let report = panic_report(identity(), &details, "t", &redactor);
        for leaked in [
            "eyJhbGciOi",
            "Bearer",
            "Basic",
            "dXNlcjpodW50ZXIy",
            "hunter2",
            "\"abc\"",
            "JO81LC",
            "hun",
            "ter2",
            "k-77",
            "Nowy",
            "Sącz",
            "łukasz",
            "ŁUKASZ",
        ] {
            assert!(!report.contains(leaked), "`{leaked}` leaked:\n{report}");
        }
        for kept in [
            "request failed: Authorization: [REDACTED]",
            "proxy: authorization: [REDACTED]",
            r#"password: "[REDACTED]""#,
            ", power=100",
            r"path ~\AppData\x and D:\logs\<user>\y",
        ] {
            assert!(report.contains(kept), "missing `{kept}`:\n{report}");
        }
    }

    #[test]
    fn v141_reports_go_to_the_given_data_directory_never_overwrite_and_are_retained() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data").join(CRASHES_SUBDIR);
        let mut paths = Vec::new();
        for i in 0..25 {
            let stamp = format!("20261207T1000{i:02}_000");
            paths.push(write_report(&dir, PANIC_PREFIX, &stamp, "x").unwrap());
        }
        assert!(paths.iter().all(|p| p.starts_with(&dir)), "{paths:?}");
        let exe_dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        assert!(paths.iter().all(|p| !p.starts_with(&exe_dir)));
        // Ten sam znacznik czasu nie nadpisuje raportu.
        let a = write_report(&dir, PANIC_PREFIX, "same", "a").unwrap();
        let b = write_report(&dir, PANIC_PREFIX, "same", "b").unwrap();
        assert_ne!(a, b);

        let removed = enforce_retention(&dir, MAX_KEPT_REPORTS);
        assert_eq!(removed, 27 - MAX_KEPT_REPORTS);
        let kept = all_reports(&dir);
        assert_eq!(kept.len(), MAX_KEPT_REPORTS);
        assert!(
            !kept.iter().any(|(name, _)| name.contains("T100000_")),
            "the oldest reports go first"
        );
    }

    #[test]
    fn v141_pending_reports_can_be_acknowledged_once() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(CRASHES_SUBDIR);
        write_report(&dir, PANIC_PREFIX, "20261201T000000_000", "old").unwrap();
        write_report(&dir, UNCLEAN_PREFIX, "20261202T000000_000", "new").unwrap();
        std::fs::write(dir.join("unrelated.txt"), "x").unwrap();
        let pending = pending_reports(&dir);
        assert_eq!(pending.len(), 2);
        assert!(pending[0].unclean, "newest first");
        assert!(!pending[1].unclean);
        acknowledge(&pending[0]).unwrap();
        let pending = pending_reports(&dir);
        assert_eq!(pending.len(), 1);
        assert!(pending[0].file_name.starts_with(PANIC_PREFIX));
        assert_eq!(
            all_reports(&dir).len(),
            2,
            "acknowledged reports stay on disk"
        );
    }

    #[test]
    fn v141_unclean_shutdown_is_detected_only_without_clean_exit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(CRASHES_SUBDIR);

        // Pierwszy start i czyste wyjście: brak alarmu przy kolejnym starcie.
        let first = begin_session(&dir, identity());
        assert!(first.unclean_report.is_none());
        assert!(first.marker_path().exists());
        first.end_clean();
        let second = begin_session(&dir, identity());
        assert!(second.unclean_report.is_none());
        assert_eq!(pending_reports(&dir), []);

        // Brak czystego wyjścia (zabicie procesu): raport przy następnym starcie.
        drop(second);
        let third = begin_session(&dir, identity());
        let report = third
            .unclean_report
            .clone()
            .expect("unclean shutdown detected");
        let text = std::fs::read_to_string(&report).unwrap();
        assert!(text.contains("kind: unclean_shutdown"), "{text}");
        assert!(text.contains("previous_session:"));
        assert!(text.contains(&format!("version: {}", identity().package_version)));
        assert_eq!(pending_reports(&dir).len(), 1);
        third.end_clean();
    }

    #[test]
    fn v141_a_fresh_panic_report_explains_the_unclean_exit() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(CRASHES_SUBDIR);
        let session = begin_session(&dir, identity());
        // Panika w trakcie sesji: hook zapisał raport, znacznik został (abort).
        write_report(&dir, PANIC_PREFIX, "20991231T235959_999", "panic").unwrap();
        drop(session);
        let next = begin_session(&dir, identity());
        assert!(
            next.unclean_report.is_none(),
            "the panic report already explains the previous session"
        );
        assert_eq!(pending_reports(&dir).len(), 1);
    }

    /// Granica `>=` (#10e): raport paniki z tym samym czasem modyfikacji co znacznik sesji
    /// wyjaśnia tę sesję (bez dubla `unclean_*`), a raport wyraźnie starszy od sesji — nie.
    /// Czasy ustawione jawnie, w pełnych sekundach (reprezentowalne na każdym systemie plików).
    #[test]
    fn v141_panic_report_explains_the_session_from_the_marker_time_on() {
        use std::time::Duration;
        fn set_mtime(path: &Path, time: std::time::SystemTime) {
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        let session_start = std::time::UNIX_EPOCH + Duration::from_secs(1_796_000_000);
        for (panic_time, explained) in [
            (session_start, true),
            (session_start + Duration::from_secs(5), true),
            (session_start - Duration::from_secs(60), false),
        ] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path().join(CRASHES_SUBDIR);
            let session = begin_session(&dir, identity());
            let panic = write_report(&dir, PANIC_PREFIX, "20261201T100000_000", "panic").unwrap();
            set_mtime(session.marker_path(), session_start);
            set_mtime(&panic, panic_time);
            drop(session);
            let next = begin_session(&dir, identity());
            assert_eq!(
                next.unclean_report.is_none(),
                explained,
                "panic at {panic_time:?}, session from {session_start:?}"
            );
            next.end_clean();
        }
    }

    /// Narzędzie deweloperskie: zapisuje prawdziwy raport paniki tego procesu testowego do
    /// pliku z `SPLOG_CRASH_REPORT_OUT` (sprawdzenie `scripts/symbolize_crash_report.py` na
    /// pliku wykonywalnym testów i jego symbolach).
    #[test]
    #[ignore = "manual: writes a real crash report for scripts/symbolize_crash_report.py"]
    fn write_real_crash_report_for_the_symbolizer() {
        let Some(out) = std::env::var_os("SPLOG_CRASH_REPORT_OUT") else {
            return;
        };
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let sink = std::sync::Arc::clone(&captured);
        std::panic::set_hook(Box::new(move |info| {
            *sink.lock().unwrap() = Some(PanicDetails::capture(info));
        }));
        let _ = std::panic::catch_unwind(|| panic!("symbolizer probe"));
        let _ = std::panic::take_hook();
        let details = captured.lock().unwrap().take().unwrap();
        let report = panic_report(identity(), &details, "probe", &Redactor::default());
        std::fs::write(out, report).unwrap();
        println!("test exe: {}", std::env::current_exe().unwrap().display());
    }

    #[test]
    fn v141_capture_reads_the_real_panic_hook_info() {
        // Hook testowy (nie hook programu): sprawdza, że `capture` odczytuje komunikat, miejsce
        // i nazwę wątku z prawdziwej paniki. Hook jest globalny dla procesu testów, więc
        // panik innych wątków (równoległe testy) nie zapisuje — przekazuje je dalej.
        type Hook = dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send + 'static;
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let sink = std::sync::Arc::clone(&captured);
        let previous: std::sync::Arc<Box<Hook>> = std::sync::Arc::new(std::panic::take_hook());
        let delegate = std::sync::Arc::clone(&previous);
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some("crash-probe") {
                *sink.lock().unwrap() = Some(PanicDetails::capture(info));
            } else {
                delegate(info);
            }
        }));
        let handle = std::thread::Builder::new()
            .name("crash-probe".to_string())
            .spawn(|| std::panic::catch_unwind(|| panic!("probe {}", 42)).is_err())
            .unwrap();
        let panicked = handle.join().unwrap();
        std::panic::set_hook(Box::new(move |info| previous(info)));
        assert!(panicked);
        let details = captured.lock().unwrap().take().expect("hook ran");
        assert_eq!(details.message, "probe 42");
        assert_eq!(details.thread, "crash-probe");
        assert!(
            details
                .location
                .as_deref()
                .is_some_and(|l| l.contains("crash_report.rs")),
            "{:?}",
            details.location
        );
        assert_eq!(details.anchor_address, anchor_address());
        assert_ne!(details.backtrace, "");
    }

    /// Audyt LOW-01: druga równoległa instancja przy żywej pierwszej nie emituje fałszywego
    /// `unclean_*.log`, nie psuje znacznika pierwszej i nie usuwa go przy swoim czystym wyjściu.
    #[test]
    fn v150_low01_concurrent_instance_does_not_emit_false_unclean_report_or_corrupt_marker() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(CRASHES_SUBDIR);

        let first = begin_session(&dir, identity());
        assert!(first.is_owner(), "first instance owns the session lock");
        assert!(first.unclean_report.is_none());
        assert!(first.marker_path().exists());

        // Druga równoległa instancja: brak fałszywego alarmu i brak przejęcia znacznika.
        let second = begin_session(&dir, identity());
        assert!(
            !second.is_owner(),
            "second concurrent instance must not steal the session lock"
        );
        assert!(
            second.unclean_report.is_none(),
            "concurrent instance must not emit a false unclean_*.log"
        );
        assert_eq!(pending_reports(&dir), []);

        // Czyste zamknięcie drugiej instancji nie może usunąć znacznika pierwszej.
        second.end_clean();
        assert!(
            first.marker_path().exists(),
            "closing the second instance must preserve the first instance's marker"
        );
        assert_eq!(pending_reports(&dir), []);

        // Czyste zamknięcie pierwszej instancji usuwa znacznik; kolejny start jest czysty.
        first.end_clean();
        assert!(!dir.join(SESSION_MARKER_FILE).exists());
        let third = begin_session(&dir, identity());
        assert!(third.is_owner());
        assert!(third.unclean_report.is_none());
        assert_eq!(pending_reports(&dir), []);
        third.end_clean();
    }

    /// Audyt LOW-01: jeśli pierwsza instancja zginie (brak `end_clean`, jak przy `SIGKILL`)
    /// po tym, jak druga równoległa instancja już wyszła, następny start nadal wykrywa awarię.
    #[test]
    fn v150_low01_crash_after_concurrent_instance_still_detects_unclean_shutdown() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(CRASHES_SUBDIR);

        let first = begin_session(&dir, identity());
        assert!(first.is_owner());
        let second = begin_session(&dir, identity());
        assert!(!second.is_owner());
        assert!(second.unclean_report.is_none());
        second.end_clean();

        // Zabicie pierwszej instancji: uchwyt pliku znika (system zwalnia blokadę), znacznik zostaje.
        drop(first);

        let next = begin_session(&dir, identity());
        assert!(next.is_owner());
        let report = next
            .unclean_report
            .clone()
            .expect("unclean shutdown of the first instance must still be detected");
        let text = std::fs::read_to_string(&report).unwrap();
        assert!(text.contains("kind: unclean_shutdown"), "{text}");
        assert!(text.contains("previous_session:"), "{text}");
        assert!(
            text.contains(&format!("pid: {}", std::process::id())),
            "{text}"
        );
        assert_eq!(pending_reports(&dir).len(), 1);
        next.end_clean();
    }

    /// Audyt LOW-01: pozostawiony, niezablokowany znacznik z martwym PID z poprzedniej sesji
    /// (np. po `SIGKILL` lub restarcie) nadal generuje raport `unclean_*.log`.
    #[test]
    fn v150_low01_stale_marker_from_dead_pid_is_detected_as_unclean_shutdown() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(CRASHES_SUBDIR);
        std::fs::create_dir_all(&dir).unwrap();
        let stale_marker = dir.join(SESSION_MARKER_FILE);
        std::fs::write(
            &stale_marker,
            "format: 1\ntime_utc: 2026-12-09T10:00:00.000Z\nversion: 1.4.1\npid: 999999999\n",
        )
        .unwrap();

        let next = begin_session(&dir, identity());
        assert!(next.is_owner());
        let report = next
            .unclean_report
            .clone()
            .expect("stale marker from dead PID must produce unclean_*.log");
        let text = std::fs::read_to_string(&report).unwrap();
        assert!(text.contains("kind: unclean_shutdown"), "{text}");
        assert!(text.contains("pid: 999999999"), "{text}");
        assert_eq!(pending_reports(&dir).len(), 1);
        next.end_clean();
    }

    /// Audyt LOW-01: dwa wątki startujące jednocześnie na tym samym katalogu nie wywołują
    /// fałszywego raportu, a dokładnie jeden z nich zostaje właścicielem znacznika.
    #[test]
    fn v150_low01_parallel_starts_never_emit_false_unclean_reports() {
        for _ in 0..20 {
            let root = tempfile::tempdir().unwrap();
            let dir = std::sync::Arc::new(root.path().join(CRASHES_SUBDIR));
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let dir = std::sync::Arc::clone(&dir);
                    let barrier = std::sync::Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        barrier.wait();
                        let session = begin_session(&dir, identity());
                        assert!(
                            session.unclean_report.is_none(),
                            "parallel start must not emit a false unclean report"
                        );
                        let owned = session.is_owner();
                        // Utrzymujemy sesję przez chwilę równolegle, żeby drugi wątek zobaczył
                        // aktywną blokadę, a następnie zamykamy czysto.
                        barrier.wait();
                        session.end_clean();
                        owned
                    })
                })
                .collect();
            let owners: usize = handles
                .into_iter()
                .map(|h| usize::from(h.join().unwrap()))
                .sum();
            assert_eq!(owners, 1, "exactly one parallel start owns the session");
            assert_eq!(pending_reports(&dir), []);
            assert!(!dir.join(SESSION_MARKER_FILE).exists());
        }
    }

    /// Prawdziwe otwarcie znacznika z `after_open` między otwarciem a blokadą.
    #[cfg(unix)]
    fn lock_raced(
        path: &Path,
        after_open: impl FnMut(&Path),
    ) -> std::io::Result<Option<std::fs::File>> {
        lock_session_marker_with(
            path,
            |path| marker_open_options().open(path),
            false,
            false,
            after_open,
        )
    }

    /// `10B.1g` (`R1-MED-01`): przejściowe kody Windows przy otwarciu znacznika są ponawiane w
    /// granicy liczby prób; inne błędy i te same numery na Uniksie kończą od razu.
    #[test]
    fn r1_med_01_transient_windows_open_errors_are_retried() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(SESSION_MARKER_FILE);
        let attempt = |codes: &[i32], windows: bool| {
            let mut calls = 0;
            let result = lock_session_marker_with(
                &marker,
                |path| {
                    calls += 1;
                    match codes.get(calls - 1) {
                        Some(code) => Err(std::io::Error::from_raw_os_error(*code)),
                        None => marker_open_options().open(path),
                    }
                },
                false,
                windows,
                |_| {},
            );
            (calls, result.map(|file| file.is_some()))
        };
        let (calls, owned) = attempt(&[32, 5, 32], true);
        assert_eq!((calls, owned.unwrap()), (4, true));

        let (calls, owned) = attempt(&[5; 20], true);
        assert_eq!(calls, MARKER_LOCK_ATTEMPTS);
        assert_eq!(owned.unwrap_err().raw_os_error(), Some(5));

        for (codes, windows) in [([2], true), ([32], false), ([5], false)] {
            let (calls, owned) = attempt(&codes, windows);
            assert_eq!(calls, 1, "{codes:?} / windows {windows}");
            assert_eq!(owned.unwrap_err().raw_os_error(), Some(codes[0]));
        }
    }

    /// `10B.1g` (`R1-MED-01`): plik przejęty przez inną instancję to czyste zwolnienie tylko na
    /// Windows; nieudane opróżnienie jest błędem także wtedy, gdy usunięcie się udało.
    #[test]
    fn r1_med_01_release_result_reports_only_real_failures() {
        let os = |code| Err(std::io::Error::from_raw_os_error(code));
        let missing = || Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        for windows in [false, true] {
            assert!(marker_release_result(Ok(()), Ok(()), windows).is_ok());
            assert!(marker_release_result(Ok(()), missing(), windows).is_ok());
            assert!(marker_release_result(Ok(()), os(5), windows).is_err());
            assert!(marker_release_result(os(112), Ok(()), windows).is_err());
            assert!(marker_release_result(os(112), os(32), windows).is_err());
        }
        assert!(marker_release_result(Ok(()), os(32), true).is_ok());
        assert!(marker_release_result(Ok(()), os(32), false).is_err());
    }

    /// `10B.1g` (`R1-MED-01`, Windows): znacznik otwarty na wyłączność przez krótki czas
    /// (usuwanie, antywirus) jest blokowany po ponowieniu, a zwolnienie pliku otwartego już
    /// przez inną instancję kończy się sukcesem i zostawia pusty znacznik.
    #[cfg(windows)]
    #[test]
    fn r1_med_01_windows_marker_survives_a_sharing_violation() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(SESSION_MARKER_FILE);
        std::fs::write(&marker, b"").unwrap();
        let exclusive = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&marker)
            .unwrap();
        assert_eq!(
            marker_open_options()
                .open(&marker)
                .unwrap_err()
                .raw_os_error(),
            Some(ERROR_SHARING_VIOLATION)
        );
        let closer = std::thread::spawn(move || {
            std::thread::sleep(MARKER_BUSY_DELAY * 2);
            drop(exclusive);
        });
        let file = lock_session_marker(&marker).unwrap().expect("owner");
        closer.join().unwrap();

        // Druga instancja otworzyła plik przed zwolnieniem i nie dostała jeszcze blokady.
        let second = marker_open_options().open(&marker).unwrap();
        assert!(second.try_lock().is_err());
        release_session_marker(file, &marker).unwrap();
        assert_eq!(std::fs::metadata(&marker).unwrap().len(), 0);
        second.try_lock().unwrap();
        release_session_marker(second, &marker).unwrap();
        assert!(!marker.exists());
    }

    /// `10B.1a` (`A-MED-02`, Unix): uchwyt otwarty tuż przed czystym wyjściem poprzedniego
    /// właściciela (opróżnienie, `unlink`, zwolnienie blokady) i nowy plik pod tą samą
    /// ścieżką — blokada odpiętego i-węzła nie może dać własności. Znacznik jest otwierany
    /// ponownie, a zwrócony uchwyt wskazuje plik, który leży pod ścieżką.
    #[cfg(unix)]
    #[test]
    fn a_med_02_lock_on_an_unlinked_marker_is_retried() {
        use std::os::unix::fs::MetadataExt as _;
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(SESSION_MARKER_FILE);
        let mut swaps = 0;
        let file = lock_raced(&marker, |path| {
            if swaps < 2 {
                // Poprzedni właściciel kończy czysto (usuwa plik), trzecia instancja zakłada
                // nowy znacznik — zanim ta instancja zdąży założyć blokadę.
                std::fs::remove_file(path).unwrap();
                std::fs::write(path, b"").unwrap();
                swaps += 1;
            }
        })
        .unwrap()
        .expect("owner after the retries");
        assert_eq!(swaps, 2);
        let held = file.metadata().unwrap();
        let on_disk = std::fs::metadata(&marker).unwrap();
        assert_eq!(
            (held.dev(), held.ino()),
            (on_disk.dev(), on_disk.ino()),
            "the lock is on the file at the marker path"
        );
        // Inna instancja nie dostaje blokady tego samego znacznika.
        assert!(lock_session_marker(&marker).unwrap().is_none());
        release_session_marker(file, &marker).unwrap();
        assert!(!marker.exists());

        // Plik usunięty i niezałożony ponownie: otwarcie go odtwarza i blokuje nowy plik.
        let mut removed = false;
        let file = lock_raced(&marker, |path| {
            if !removed {
                std::fs::remove_file(path).unwrap();
                removed = true;
            }
        })
        .unwrap()
        .expect("owner");
        assert_eq!(
            file.metadata().unwrap().ino(),
            std::fs::metadata(&marker).unwrap().ino()
        );

        // Znacznik bez przerwy podmieniany: ograniczona liczba prób i błąd zamiast własności.
        drop(file);
        let err = lock_raced(&marker, |path| {
            std::fs::remove_file(path).unwrap();
            std::fs::write(path, b"").unwrap();
        })
        .unwrap_err();
        assert!(err.to_string().contains("kept being replaced"), "{err}");
    }

    /// `D-10-MED-01`, `G-10-MED-04`: strumień błędów i dziennik dostają ten sam zamazany tekst co
    /// plik, a lista kluczy zna hasła wszystkich usług.
    #[test]
    fn v160_7b_the_error_stream_has_no_secrets() {
        let redactor = Redactor::new(
            vec!["/home/jan".to_string(), "/data/config".to_string()],
            Some("jan".to_string()),
        );
        for message in [
            "token=TAJNE",
            "EQSL_PSWD=TAJNE&x=1",
            "hrdlog_upload_code: \"TAJNE\"",
            "pass: \"TAJNE\"",
            "{\"pwd\": \"TAJNE\"}",
            "Cookie: session=TAJNE; other=TAJNE",
            "/home/jan/log.db and /data/config/x",
        ] {
            let report = "/home/jan/.local/share/crash.log";
            let line = diagnostic_line(&redactor, message, report);
            for secret in ["TAJNE", "/home/jan", "/data/config"] {
                assert!(!line.contains(secret), "{message} -> {line}");
            }
            assert!(line.contains("crash.log"), "{line}");
        }
    }
}
