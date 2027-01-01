// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use std::path::{Path, PathBuf};

use crate::core::confirm_sync::RemoteConfirmation;
use crate::core::database::confirm_match::{DETAIL_FIELDS, field_text};

/// Domyślne potencjalne ścieżki do instalacji programu Trusted QSL (tqsl / tqsl.exe)
pub const DEFAULT_TQSL_PATHS: &[&str] = &[
    "C:\\Program Files (x86)\\Trusted QSL\\tqsl.exe",
    "C:\\Program Files\\Trusted QSL\\tqsl.exe",
    "/usr/bin/tqsl",
    "/usr/local/bin/tqsl",
    "/opt/trustedqsl/bin/tqsl",
    "tqsl.exe",
    "tqsl",
];

/// Wykrywa czy program Trusted QSL jest zainstalowany w standardowej lokalizacji lub w PATH
pub fn detect_tqsl_path() -> Option<PathBuf> {
    for candidate in DEFAULT_TQSL_PATHS {
        let path = Path::new(candidate);
        if path.exists() && path.is_file() {
            return Some(path.to_path_buf());
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        let bin_names = ["tqsl", "tqsl.exe"];
        let separator = if cfg!(target_os = "windows") {
            ';'
        } else {
            ':'
        };
        for dir in path_var.split(separator) {
            for bin_name in &bin_names {
                let p_buf = PathBuf::from(dir).join(bin_name);
                if p_buf.exists() && p_buf.is_file() {
                    return Some(p_buf);
                }
            }
        }
    }

    None
}

/// Limit czasu jednego wywołania TQSL (podpisanie + wysyłka paczki).
///
/// Po jego przekroczeniu proces jest zabijany, a wynik jest klasyfikowany jako
/// [`TqslStatus::TimedOut`] — czyli **nigdy** jako sukces.
pub const TQSL_TIMEOUT_SECS: u64 = 300;

/// Maksymalna długość fragmentu stdout/stderr zachowywana w diagnostyce.
const OUTPUT_EXCERPT_LIMIT: usize = 400;

/// Wynik pojedynczego wywołania TQSL.
///
/// `status` jest klasyfikacją opartą wyłącznie na udokumentowanym kontrakcie
/// kodów wyjścia TQSL (0–11) oraz — pomocniczo — na ostatniej linii stderr
/// w formacie `Final Status: <opis> (<kod>)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TqslRun {
    pub status: TqslStatus,
    pub exit_code: Option<i32>,
    pub stderr_excerpt: String,
    pub stdout_excerpt: String,
}

impl TqslRun {
    /// Czy TQSL zaraportował pełny sukces (kod 0).
    pub fn is_success(&self) -> bool {
        matches!(self.status, TqslStatus::Success)
    }

    /// Krótki opis do komunikatów i logów.
    pub fn describe(&self) -> String {
        match self.exit_code {
            Some(code) => format!("{} (kod {code})", self.status.describe()),
            None => self.status.describe().to_string(),
        }
    }
}

/// Klasyfikacja udokumentowanych kodów wyjścia TQSL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TqslStatus {
    /// 0 — wszystkie QSO podpisane i zapisane/wysłane.
    Success,
    /// 1 — anulowane przez użytkownika.
    CancelledByUser,
    /// 2 — odrzucone przez LoTW.
    RejectedByLotw,
    /// 3 — nieoczekiwana odpowiedź serwera TQSL.
    UnexpectedResponse,
    /// 4 — błąd TQSL.
    TqslError,
    /// 5 — błąd TQSLlib.
    TqslLibError,
    /// 6 — nie można otworzyć pliku wejściowego.
    InputFileError,
    /// 7 — nie można otworzyć pliku wyjściowego.
    OutputFileError,
    /// 8 — nie przetworzono żadnego QSO (duplikaty i/lub poza zakresem dat).
    NoQsosProcessed,
    /// 9 — część QSO przetworzona, część pominięta (duplikaty / zakres dat).
    SomeQsosProcessed,
    /// 10 — błąd składni polecenia.
    SyntaxError,
    /// 11 — błąd połączenia z LoTW.
    ConnectionError,
    /// Przekroczono limit czasu — proces zabity, brak dowodu sukcesu.
    TimedOut,
    /// Kod nieudokumentowany lub brak kodu (np. proces zabity sygnałem).
    Unknown,
}

impl TqslStatus {
    /// Stabilny identyfikator tekstowy (do logów i testów).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::CancelledByUser => "cancelled_by_user",
            Self::RejectedByLotw => "rejected_by_lotw",
            Self::UnexpectedResponse => "unexpected_response",
            Self::TqslError => "tqsl_error",
            Self::TqslLibError => "tqsllib_error",
            Self::InputFileError => "input_file_error",
            Self::OutputFileError => "output_file_error",
            Self::NoQsosProcessed => "no_qsos_processed",
            Self::SomeQsosProcessed => "some_qsos_processed",
            Self::SyntaxError => "syntax_error",
            Self::ConnectionError => "connection_error",
            Self::TimedOut => "timed_out",
            Self::Unknown => "unknown",
        }
    }

    /// Krótki opis po polsku do komunikatów użytkownika.
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Success => "TQSL: wszystkie QSO podpisane i wysłane",
            Self::CancelledByUser => "TQSL: anulowane przez użytkownika",
            Self::RejectedByLotw => "TQSL: odrzucone przez LoTW",
            Self::UnexpectedResponse => "TQSL: nieoczekiwana odpowiedź serwera",
            Self::TqslError => "TQSL: błąd TQSL",
            Self::TqslLibError => "TQSL: błąd biblioteki TQSL",
            Self::InputFileError => "TQSL: nie można otworzyć pliku wejściowego",
            Self::OutputFileError => "TQSL: nie można otworzyć pliku wyjściowego",
            Self::NoQsosProcessed => "TQSL: nie przetworzono żadnego QSO",
            Self::SomeQsosProcessed => "TQSL: część QSO przetworzona, część pominięta",
            Self::SyntaxError => "TQSL: błąd składni polecenia",
            Self::ConnectionError => "TQSL: błąd połączenia z LoTW",
            Self::TimedOut => "TQSL: przekroczono limit czasu",
            Self::Unknown => "TQSL: nieznany wynik",
        }
    }
}

/// Mapuje udokumentowany kod wyjścia TQSL na status.
///
/// Kody 0–11 pochodzą z oficjalnej tabeli „Status Information” dokumentacji
/// TQSL. Kod 0 jest jedynym sukcesem; kod 9 jest wynikiem **częściowym**, a kod
/// 8 oznacza brak przetworzonych QSO — żaden z nich nie jest sukcesem.
pub fn classify_tqsl_exit(code: Option<i32>) -> TqslStatus {
    match code {
        Some(0) => TqslStatus::Success,
        Some(1) => TqslStatus::CancelledByUser,
        Some(2) => TqslStatus::RejectedByLotw,
        Some(3) => TqslStatus::UnexpectedResponse,
        Some(4) => TqslStatus::TqslError,
        Some(5) => TqslStatus::TqslLibError,
        Some(6) => TqslStatus::InputFileError,
        Some(7) => TqslStatus::OutputFileError,
        Some(8) => TqslStatus::NoQsosProcessed,
        Some(9) => TqslStatus::SomeQsosProcessed,
        Some(10) => TqslStatus::SyntaxError,
        Some(11) => TqslStatus::ConnectionError,
        _ => TqslStatus::Unknown,
    }
}

/// Wyciąga `(opis, kod)` z ostatniej linii stderr w formacie
/// `HH:MM:SS AM/PM Final Status: <opis> (<kod>)`.
pub fn parse_tqsl_final_status(stderr: &str) -> Option<(String, i32)> {
    for line in stderr.lines().rev() {
        let Some(position) = line.find("Final Status:") else {
            continue;
        };
        let rest = line[position + "Final Status:".len()..].trim();
        let open = rest.rfind('(')?;
        let close = rest.rfind(')')?;
        if close <= open {
            continue;
        }
        let code = rest[open + 1..close].trim().parse::<i32>().ok()?;
        let description = rest[..open].trim().to_string();
        return Some((description, code));
    }
    None
}

/// Klasyfikuje przebieg TQSL: kod wyjścia jest autorytatywny, a linia
/// `Final Status:` służy wyłącznie jako sygnał pomocniczy, gdy kod jest
/// niedostępny.
pub fn classify_tqsl_run(exit_code: Option<i32>, stderr: &str) -> TqslStatus {
    match exit_code {
        Some(code) => classify_tqsl_exit(Some(code)),
        None => match parse_tqsl_final_status(stderr) {
            Some((_, code)) => classify_tqsl_exit(Some(code)),
            None => TqslStatus::Unknown,
        },
    }
}

/// Mapuje wynik TQSL na wynik paczki w centralnym modelu uploadu.
///
/// Tylko kod 0 daje [`BatchOutcome::Accepted`]. Kod 9 (część pominięta) jest
/// wynikiem częściowym, kod 8 (nic nie przetworzono) nie jest sukcesem, a kod 1
/// (anulowanie) nie może zostać uznany za powodzenie.
pub fn tqsl_batch_outcome(run: &TqslRun) -> crate::cloud::upload_plan::BatchOutcome {
    use crate::cloud::upload_plan::BatchOutcome;

    let detail = run.describe();
    match run.status {
        TqslStatus::Success => BatchOutcome::Accepted,
        TqslStatus::CancelledByUser => BatchOutcome::Cancelled,
        TqslStatus::RejectedByLotw => BatchOutcome::Rejected { detail },
        TqslStatus::UnexpectedResponse | TqslStatus::Unknown => BatchOutcome::Unknown { detail },
        TqslStatus::TqslError
        | TqslStatus::TqslLibError
        | TqslStatus::InputFileError
        | TqslStatus::OutputFileError
        | TqslStatus::SyntaxError
        | TqslStatus::ConnectionError => BatchOutcome::Failed { detail },
        TqslStatus::NoQsosProcessed => BatchOutcome::NoRecordsProcessed { detail },
        TqslStatus::SomeQsosProcessed => BatchOutcome::PartiallyAccepted {
            rejected: 0,
            detail: format!("{detail} (liczba pominiętych rekordów nieznana)"),
        },
        TqslStatus::TimedOut => BatchOutcome::TimedOut { detail },
    }
}

/// Błąd uruchomienia procesu TQSL (nie mylić z wynikiem podpisywania).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TqslSpawnError {
    /// Nie udało się uruchomić procesu (np. brak pliku wykonywalnego).
    Spawn(String),
    /// Błąd operacji na plikach tymczasowych.
    Io(String),
}

impl std::fmt::Display for TqslSpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(detail) => write!(f, "nie można uruchomić TQSL: {detail}"),
            Self::Io(detail) => write!(f, "błąd pliku tymczasowego TQSL: {detail}"),
        }
    }
}

impl std::error::Error for TqslSpawnError {}

/// Skrót wyjścia programu: początek i koniec, bo wynik TQSL stoi w ostatniej linii.
fn excerpt(text: &str) -> String {
    let text = text.trim();
    let length = text.chars().count();
    if length <= OUTPUT_EXCERPT_LIMIT {
        return text.to_string();
    }
    let half = OUTPUT_EXCERPT_LIMIT / 2;
    let start = text.chars().take(half);
    let end = text.chars().skip(length - half);
    start.chain(std::iter::once('…')).chain(end).collect()
}

/// Podpisuje i wysyła paczkę, a wynik klasyfikuje dla kolejki. Błąd przed uruchomieniem TQSL
/// (brak programu, plik tymczasowy) wstrzymuje serwis: ponawianie nic nie zmieni.
pub async fn send(
    tqsl_path: &str,
    station_location: &str,
    adif: &str,
    other: Option<&crate::core::database::upload_queue::OtherCall>,
) -> crate::core::upload_outcome::SendOutcome {
    match run_tqsl_async(tqsl_path, station_location, adif).await {
        Ok(run) => crate::cloud::classify::lotw(&run, other),
        Err(error) => crate::core::upload_outcome::SendOutcome::Suspend(error.to_string()),
    }
}

/// Zapisuje dziennik dla TQSL w pliku, który przeczyta tylko ten użytkownik: katalog
/// tymczasowy jest wspólny (`F-LOW-12`). Na Windows katalog tymczasowy należy do konta.
async fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    file.write_all(text.as_bytes()).await?;
    file.flush().await
}

/// Asynchronicznie podpisuje i wysyła jeden pakiet ADIF przez TQSL.
///
/// Parametry wywołania TQSL są zgodne z oficjalnym kontraktem CLI:
/// `-d` (bez okna zakresu dat), `-u` (wyślij zamiast zapisywać), `-a all`
/// (podpisz wszystkie QSO z wybranej paczki), `-x` (tryb wsadowy, status na
/// stderr), `-l <lokalizacja stacji>`. Hasło certyfikatu **nigdy** nie jest
/// przekazywane w argumentach (`-p` nie jest używane).
///
/// Zwraca [`TqslRun`] także dla niezerowych kodów wyjścia — błąd procesu nie
/// jest tym samym co nieudany upload, a rozróżnienie jest konieczne dla modelu
/// częściowego sukcesu.
pub async fn run_tqsl_async(
    tqsl_path: impl AsRef<Path>,
    station_location: &str,
    adif_content: &str,
) -> Result<TqslRun, TqslSpawnError> {
    use std::process::Stdio;

    let temp_dir = std::env::temp_dir();
    let adif_path = temp_dir.join(format!("splogbook_lotw_{}.adi", uuid::Uuid::new_v4()));
    if let Err(e) = write_private(&adif_path, adif_content).await {
        let _ = tokio::fs::remove_file(&adif_path).await;
        return Err(TqslSpawnError::Io(e.to_string()));
    }

    let mut command = tokio::process::Command::new(tqsl_path.as_ref());
    command
        .arg("-d")
        .arg("-u")
        .arg("-a")
        .arg("all")
        .arg("-x")
        .arg("-l")
        .arg(station_location)
        .arg(&adif_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = command.spawn();

    let result = match child {
        Ok(child) => {
            match tokio::time::timeout(
                std::time::Duration::from_secs(TQSL_TIMEOUT_SECS),
                child.wait_with_output(),
            )
            .await
            {
                Ok(Ok(output)) => {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let status = classify_tqsl_run(output.status.code(), &stderr);
                    Ok(TqslRun {
                        status,
                        exit_code: output.status.code(),
                        stderr_excerpt: excerpt(&stderr),
                        stdout_excerpt: excerpt(&String::from_utf8_lossy(&output.stdout)),
                    })
                }
                Ok(Err(e)) => Err(TqslSpawnError::Spawn(e.to_string())),
                Err(_elapsed) => Ok(TqslRun {
                    status: TqslStatus::TimedOut,
                    exit_code: None,
                    stderr_excerpt: String::new(),
                    stdout_excerpt: String::new(),
                }),
            }
        }
        Err(e) => Err(TqslSpawnError::Spawn(e.to_string())),
    };

    let _ = tokio::fs::remove_file(&adif_path).await;
    result
}

/// Asynchronicznie eksportuje i podpisuje plik ADIF za pomocą TQSL, a następnie przesyła do LoTW
pub async fn export_and_sign_tqsl_async(
    tqsl_path: impl AsRef<Path>,
    station_location: &str,
    adif_content: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let run = run_tqsl_async(tqsl_path, station_location, adif_content).await?;
    if run.is_success() {
        Ok(run.describe())
    } else {
        Err(format!("{}: {}", run.describe(), run.stderr_excerpt).into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LotwError {
    InvalidDateFormat(String),
    Network(String),
    AuthFailed,
    /// Status HTTP inny niż 200 — raport nie jest dowodem potwierdzeń (B-11).
    HttpStatus(u16),
    UnknownResponse(String),
    /// W raporcie jest inna liczba rekordów, niż podał jego nagłówek.
    Incomplete {
        declared: usize,
        counted: usize,
    },
}

impl std::fmt::Display for LotwError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDateFormat(d) => {
                write!(f, "Invalid LoTW date '{d}'")
            }
            Self::Network(msg) => write!(f, "LoTW network error: {msg}"),
            Self::AuthFailed => write!(f, "Błąd logowania do LoTW: Nieprawidłowy login lub hasło."),
            Self::HttpStatus(code) => write!(f, "Serwer LoTW odrzucił zapytanie (HTTP {code})"),
            Self::UnknownResponse(msg) => write!(f, "Nieznana odpowiedź z serwera LoTW: {msg}"),
            Self::Incomplete { declared, counted } => {
                write!(f, "LoTW: niepełny raport ({counted} z {declared} rekordów)")
            }
        }
    }
}

impl std::error::Error for LotwError {}

/// Klient API serwera ARRL Logbook of the World (LoTW)
#[derive(Clone)]
pub struct LotwClient {
    pub username: String,
    pub password: String,
}

/// Hasło nie trafia do logów ani komunikatów formatowanych przez `{:?}` (`10B.1h`, `F-MED-21`).
impl std::fmt::Debug for LotwClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LotwClient")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl LotwClient {
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
        }
    }

    /// Cenzuruje wrażliwe dane uwierzytelniające (hasło) w logach błędów
    pub fn redact_credentials(text: &str) -> String {
        let mut result = text.to_string();
        if let Some(idx) = result.find("password=") {
            let after = &result[idx + 9..];
            let end_idx = after.find('&').unwrap_or(after.len());
            result.replace_range(idx + 9..idx + 9 + end_idx, "***");
        }
        result
    }
}

/// Oficjalny endpoint raportu QSO/QSL LoTW (developer query).
pub const LOTW_REPORT_ENDPOINT: &str = "https://lotw.arrl.org/lotwuser/lotwreport.adi";

/// Parametry zapytania obowiązkowe według dokumentacji LoTW (B-11): bez `qso_query=1` raport
/// nie zawiera rekordów QSO, `qso_qsl=yes` ogranicza go do potwierdzeń, a `qso_withown=yes`
/// dodaje własny znak, bo jedno konto obsługuje kilka znaków.
pub const LOTW_REPORT_QUERY: &[(&str, &str)] = &[
    ("qso_query", "1"),
    ("qso_qsl", "yes"),
    ("qso_withown", "yes"),
];

/// Limit czasu raportu: pełny raport dużego dziennika LoTW buduje długo.
const LOTW_REPORT_TIMEOUT_SECS: u64 = 300;

/// Sprawdza wartość `qso_qslsince`: `RRRR-MM-DD` albo `RRRR-MM-DD GG:MM:SS`.
pub fn validate_since(since: &str) -> Result<String, LotwError> {
    let since = since.trim();
    let valid = match since.len() {
        10 => jiff::civil::Date::strptime("%Y-%m-%d", since).is_ok(),
        19 => jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", since).is_ok(),
        _ => false,
    };
    if valid {
        Ok(since.to_string())
    } else {
        Err(LotwError::InvalidDateFormat(since.to_string()))
    }
}

/// Parametry raportu bez danych logowania. Data jest zawsze: bez niej LoTW oddaje tylko
/// potwierdzenia nowsze niż w poprzednim zapytaniu, także zrobionym innym programem.
fn report_query(since: &str, detail: bool) -> Result<Vec<(&'static str, String)>, LotwError> {
    let mut query: Vec<_> = LOTW_REPORT_QUERY
        .iter()
        .map(|(name, value)| (*name, (*value).to_string()))
        .collect();
    query.push(("qso_qslsince", validate_since(since)?));
    if detail {
        query.push(("qso_qsldetail", "yes".to_string()));
    }
    Ok(query)
}

/// Pobiera raport potwierdzeń (QSL report) z serwerów ARRL LoTW w formacie ADIF.
///
/// Oficjalna dokumentacja (`https://lotw.arrl.org/lotw-help/developer-query-qsos-qsls/`)
/// dopuszcza **wyłącznie** `GET` z poświadczeniami `login`/`password` w query
/// stringu; nie dokumentuje POST, HTTP Basic, sesji, cookies, klucza API ani
/// OAuth. Zmiana metody byłaby wymyśleniem protokołu, dlatego:
///
///  * adres powstaje jako [`crate::core::http::SecretUrl`] i nigdy nie jest zamieniany na tekst,
///  * klient ma **wyłączone przekierowania**, więc query nie może zostać
///    przeniesiony do innego adresu,
///  * każdy błąd transportu jest sanowany, zanim opuści tę funkcję,
///  * adres nie jest logowany, zapisywany ani emitowany w błędzie.
///
/// Produkcja woła ją wyłącznie z [`LOTW_REPORT_ENDPOINT`].
pub(crate) async fn download_lotw_report_from(
    endpoint: &str,
    username: &str,
    password: &str,
    since: &str,
    detail: bool,
) -> Result<String, LotwError> {
    use crate::core::http::{SecretUrl, http_client_no_redirect, retry_async};

    let client = http_client_no_redirect(LOTW_REPORT_TIMEOUT_SECS);
    let query = report_query(since, detail)?;
    let mut params: Vec<(&str, &str)> = vec![("login", username), ("password", password)];
    params.extend(query.iter().map(|(name, value)| (*name, value.as_str())));
    let secret_url = SecretUrl::parse_with_params(endpoint, &params)
        .map_err(|e| LotwError::Network(e.to_string()))?;
    let network = |text: String| LotwError::Network(LotwClient::redact_credentials(&text));

    let resp = retry_async(
        || {
            let client = client.clone();
            let secret_url = secret_url.clone();
            async move { secret_url.get(&client).send().await }
        },
        3,
    )
    .await
    .map_err(|e| network(crate::core::http::sanitize_network_error(&e)))?;
    let status = resp.status().as_u16();
    let text = crate::core::http::read_text_capped(resp, crate::core::http::LOG_DOWNLOAD_LIMIT)
        .await
        .map_err(|e| network(e.to_string()))?;

    match classify_lotw_report(status, &text) {
        Ok(()) => Ok(text),
        // Opis błędu to początek treści, więc hasło znika, zanim treść zostanie skrócona.
        Err(LotwError::UnknownResponse(_)) => {
            classify_lotw_report(status, &crate::cloud::classify::redact(&text, &[password]))
                .and(Err(LotwError::HttpStatus(status)))
        }
        Err(error) => Err(error),
    }
}

/// Fragmenty strony błędnego logowania LoTW (porównywane bez rozróżniania wielkości liter).
/// Strona ma tytuł „ARRL Logbook of the World”, więc tytuł nie jest dowodem sukcesu.
const LOTW_AUTH_FAILURE_MARKERS: &[&str] = &[
    "username/password incorrect",
    "password incorrect",
    "incorrect password",
    "unknown username",
    "type=\"password\"",
    "type='password'",
    "type=password",
];

/// Ocenia odpowiedź raportu LoTW (B-11). Sukces wymaga HTTP 200, nagłówka ADIF zakończonego
/// `<EOH>` oraz dowodu kompletności: znacznika końca `<APP_LoTW_EOF>` albo, gdy LoTW kiedyś go
/// usunie, liczby rekordów w nagłówku, którą sprawdza [`read_lotw_report`].
/// Strona logowania i każda inna strona HTML są błędem, sprawdzanym przed `<EOH>`
/// i tylko w części przed nagłówkiem ADIF (rekordy nie mogą udawać błędu).
pub fn classify_lotw_report(status: u16, text: &str) -> Result<(), LotwError> {
    if status != 200 {
        return Err(LotwError::HttpStatus(status));
    }
    let lower = text.to_ascii_lowercase();
    let eoh = lower.find("<eoh>");
    let header = eoh.map_or(lower.as_str(), |end| &lower[..end]);
    if LOTW_AUTH_FAILURE_MARKERS
        .iter()
        .any(|marker| header.contains(marker))
    {
        return Err(LotwError::AuthFailed);
    }
    let Some(eoh_pos) = eoh else {
        let excerpt: String = text.trim().chars().take(200).collect();
        return Err(LotwError::UnknownResponse(LotwClient::redact_credentials(
            &excerpt,
        )));
    };
    if header.contains("<html") || header.contains("<!doctype") {
        let excerpt: String = text.trim().chars().take(200).collect();
        return Err(LotwError::UnknownResponse(LotwClient::redact_credentials(
            &excerpt,
        )));
    }
    let body = &lower[eoh_pos + "<eoh>".len()..];
    if !body.contains("<app_lotw_eof>") && header_field(header, NUMREC).is_none() {
        let excerpt: String = text.trim().chars().take(200).collect();
        return Err(LotwError::UnknownResponse(LotwClient::redact_credentials(
            &excerpt,
        )));
    }
    Ok(())
}

const NUMREC: &str = "APP_LoTW_NUMREC";
const LAST_QSL: &str = "APP_LoTW_LASTQSL";

/// Wartość pola nagłówka ADIF; pusta to brak.
fn header_field<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    let tag = format!("<{}:", name.to_ascii_lowercase());
    let start = header.to_ascii_lowercase().find(&tag)? + tag.len();
    let (length, rest) = header.get(start..)?.split_once('>')?;
    let length: usize = length.split(':').next()?.trim().parse().ok()?;
    let value = rest.get(..length)?.trim();
    (!value.is_empty()).then_some(value)
}

/// Kompletny raport potwierdzeń.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LotwReport {
    pub confirmations: Vec<RemoteConfirmation>,
    /// Wszystkie rekordy, także odrzucone przez parser i niepotwierdzone.
    pub records: usize,
    /// `APP_LoTW_LASTQSL`: od tej chwili pytać następnym razem.
    pub last_qsl: Option<String>,
}

/// Czy po ostatnim `<EOR>` jest jeszcze pole rekordu, czyli raport urwał się w jego środku.
fn ends_inside_a_record(body: &str) -> bool {
    let closed = body
        .as_bytes()
        .windows(5)
        .rposition(|window| window.eq_ignore_ascii_case(b"<eor>"));
    let tail = &body[closed.map_or(0, |at| at + 5)..];
    let mut tags = tail.split('<').skip(1);
    tags.any(|tag| tag.split('>').next().is_some_and(|name| name.contains(':')))
}

/// Czyta raport i sprawdza, czy jest cały: liczba rekordów musi zgadzać się z nagłówkiem.
pub fn read_lotw_report(adif: &str) -> Result<LotwReport, LotwError> {
    let end = adif.to_ascii_lowercase().find("<eoh>").unwrap_or(0);
    let header = &adif[..end];
    let parsed = crate::core::adif::parse_adif_with_report(adif);
    let records = parsed.qsos.len() + parsed.rejected;
    // Urwany ostatni rekord też jest „odrzucony”, więc sama liczba by się zgadzała.
    let whole = records - usize::from(records > 0 && ends_inside_a_record(&adif[end..]));
    let declared = header_field(header, NUMREC).and_then(|n| n.parse::<usize>().ok());
    if declared.unwrap_or(records) != whole {
        return Err(LotwError::Incomplete {
            declared: declared.unwrap_or(records),
            counted: whole,
        });
    }
    Ok(LotwReport {
        confirmations: parsed.qsos.into_iter().filter_map(confirmation).collect(),
        records,
        last_qsl: header_field(header, LAST_QSL).and_then(|text| validate_since(text).ok()),
    })
}

/// Parsuje raport ADIF z LoTW i wyciąga potwierdzone łączności.
#[must_use]
pub fn parse_lotw_confirmations(adif: &str) -> Vec<RemoteConfirmation> {
    let qsos = crate::core::adif::parse_adif(adif);
    qsos.into_iter().filter_map(confirmation).collect()
}

/// B-11: potwierdzeniem jest wyłącznie rekord z `QSL_RCVD=Y` albo `LOTW_QSL_RCVD=Y`; zapytanie
/// `qso_qsl=yes` zwraca tylko takie rekordy, a ten filtr jest obroną w głąb.
///
/// F20-R4: the received date is, in order, `LOTW_QSLRDATE`, the date part of
/// `APP_LoTW_RXQSL` (both resolved by the ADIF import), then `QSLRDATE` when the report says
/// `QSL_RCVD=Y`. Without a valid date it stays `None`.
fn confirmation(qso: crate::core::qso::QsoRecord) -> Option<RemoteConfirmation> {
    let paper = qso.qsl_rcvd.trim().eq_ignore_ascii_case("Y");
    if !paper && !qso.lotw_qsl_rcvd.trim().eq_ignore_ascii_case("Y") {
        return None;
    }
    let detail = DETAIL_FIELDS
        .iter()
        .map(|field| ((*field).to_string(), field_text(&qso, field)))
        .filter(|(_, value)| !value.is_empty())
        .collect();
    let mut extra = qso.extra_fields.into_iter();
    let credit = extra.find(|(name, _)| name.eq_ignore_ascii_case("CREDIT_GRANTED"));
    let rdate = qso.lotw_qslrdate.or_else(|| {
        let date = qso.qsl_rcvd_date.filter(|_| paper);
        date.as_deref().and_then(crate::core::adif::adif_date_part)
    });
    Some(RemoteConfirmation {
        callsign: qso.callsign,
        band: qso.band.to_lowercase(),
        mode: qso.mode,
        qso_date: qso.qso_date,
        // The ADIF parser rejects records without TIME_ON, so the time is the report's own value.
        time_on: Some(qso.time_on).filter(|time| !time.trim().is_empty()),
        rdate,
        own_call: qso.station_callsign,
        detail,
        credit: credit.map(|(_, value)| value),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::confirm_sync::EVERYTHING_SINCE;

    /// Błąd H: data jest w każdym zapytaniu, dokładnie raz, w formacie z opisu LoTW.
    #[test]
    fn lotw_report_always_asks_from_an_explicit_date() {
        for since in ["2026-05-15", "2026-05-15 07:08:09", EVERYTHING_SINCE] {
            let query = report_query(since, false).unwrap();
            let dates: Vec<_> = query.iter().filter(|(n, _)| *n == "qso_qslsince").collect();
            assert_eq!(dates, [&("qso_qslsince", since.to_string())]);
            assert!(query.contains(&("qso_withown", "yes".to_string())));
            assert!(!query.iter().any(|(name, _)| *name == "qso_qsldetail"));
        }
        let query = report_query("2026-05-15", true).unwrap();
        assert!(query.contains(&("qso_qsldetail", "yes".to_string())));
    }

    #[test]
    fn lotw_report_handles_utc_day_boundary() {
        let utc_today = jiff::Timestamp::now().strftime("%Y-%m-%d").to_string();
        assert_eq!(validate_since(&utc_today), Ok(utc_today));
    }

    #[test]
    fn lotw_report_rejects_invalid_date_format() {
        for bad in [
            "15-05-2026",
            "2026/05/15",
            "NOT_A_DATE",
            "",
            "2026-02-30",
            "2026-05-15 25:00:00",
            "2026-05-15&login=X",
        ] {
            assert!(validate_since(bad).is_err(), "{bad}");
            assert!(report_query(bad, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn lotw_report_redacts_credentials_on_error() {
        let sensitive = "Error connecting to https://lotw.arrl.org/?login=SP6INA&password=SuperSecretPassword123&other=param";
        let redacted = LotwClient::redact_credentials(sensitive);
        assert!(!redacted.contains("SuperSecretPassword123"));
        assert!(redacted.contains("password=***"));
    }

    #[test]
    fn test_parse_lotw_adif() {
        // A LoTW QSL record: the report marks the confirmation with QSL_RCVD=Y.
        let adif = "<CALL:6>SP6INA<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:6>120000<QSL_RCVD:1>Y<APP_LOTW_RXQSL:8>20260920<EOR>";
        let confs = parse_lotw_confirmations(adif);
        assert_eq!(confs.len(), 1);
        assert_eq!(confs[0].callsign, "SP6INA");
        assert_eq!(confs[0].band, "20m");
        assert_eq!(confs[0].mode, "CW");
        assert_eq!(confs[0].qso_date, "20260920");
        assert_eq!(confs[0].rdate.as_deref(), Some("20260920"));
    }

    fn rdate_of(fields: &str) -> Option<String> {
        // LOTW_QSL_RCVD=Y keeps every record a confirmation (B-11), so the cases below test the
        // received date alone; QSL_RCVD still decides the QSLRDATE fallback.
        let adif = format!(
            "<CALL:6>SP6INA<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:6>120000<LOTW_QSL_RCVD:1>Y{fields}<EOR>"
        );
        let confs = parse_lotw_confirmations(&adif);
        assert_eq!(confs.len(), 1);
        confs[0].rdate.clone()
    }

    #[test]
    fn f20r4_received_date_uses_explicit_lotw_qslrdate_first() {
        assert_eq!(
            rdate_of("<LOTW_QSLRDATE:8>20260921").as_deref(),
            Some("20260921")
        );
        assert_eq!(
            rdate_of(
                "<LOTW_QSLRDATE:8>20260921<APP_LoTW_RXQSL:19>2026-09-22 10:00:00\
                 <QSL_RCVD:1>Y<QSLRDATE:8>20260923"
            )
            .as_deref(),
            Some("20260921")
        );
    }

    #[test]
    fn f20r4_received_date_falls_back_to_app_lotw_rxqsl() {
        assert_eq!(
            rdate_of("<QSL_RCVD:1>Y<APP_LoTW_RXQSL:19>2026-09-22 10:11:12").as_deref(),
            Some("20260922")
        );
        assert_eq!(
            rdate_of("<QSL_RCVD:1>Y<APP_LoTW_RXQSL:19>2026-09-22 10:11:12<QSLRDATE:8>20260923")
                .as_deref(),
            Some("20260922")
        );
        // An invalid LOTW_QSLRDATE does not hide a valid APP_LoTW_RXQSL.
        assert_eq!(
            rdate_of("<LOTW_QSLRDATE:8>20261341<APP_LoTW_RXQSL:19>2026-09-22 10:11:12").as_deref(),
            Some("20260922")
        );
    }

    #[test]
    fn f20r4_received_date_falls_back_to_qslrdate_only_when_qsl_rcvd_is_y() {
        assert_eq!(
            rdate_of("<QSL_RCVD:1>Y<QSLRDATE:8>20260923").as_deref(),
            Some("20260923")
        );
        assert_eq!(
            rdate_of("<QSL_RCVD:1>y<APP_LoTW_RXQSL:10>not-a-date<QSLRDATE:10>2026-09-23")
                .as_deref(),
            Some("20260923")
        );
        assert_eq!(rdate_of("<QSL_RCVD:1>N<QSLRDATE:8>20260923"), None);
        assert_eq!(rdate_of("<QSLRDATE:8>20260923"), None);
    }

    #[test]
    fn f20r4_received_date_is_none_without_a_valid_date() {
        assert_eq!(rdate_of(""), None);
        assert_eq!(rdate_of("<QSL_RCVD:1>Y"), None);
        assert_eq!(
            rdate_of(
                "<LOTW_QSLRDATE:8>20260230<APP_LoTW_RXQSL:19>1929-12-31 23:59:59\
                 <QSL_RCVD:1>Y<QSLRDATE:8>2026093X"
            ),
            None
        );
    }
}

/// B-11: raport LoTW przez lokalny serwer HTTP (`127.0.0.1:0`); żaden test nie łączy się z LoTW.
#[cfg(test)]
mod b11_report_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    const SECRET: &str = "TEST_LOTW_SECRET_B11";

    /// Serwer HTTP na pętli lokalnej: zapisuje wiersze żądań i odpowiada jedną stałą odpowiedzią.
    struct MockLotwServer {
        endpoint: String,
        requests: Arc<Mutex<Vec<String>>>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockLotwServer {
        fn start(status: &str, body: &str) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
            let addr = listener.local_addr().expect("addr");
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let handle = std::thread::spawn(move || {
                // `retry_async` ponawia tylko błędy transportu: jedna odpowiedź wystarcza,
                // a połączenie z `Drop` kończy pętlę.
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut chunk = [0u8; 2048];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&chunk[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&head)
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                seen.lock().expect("requests").push(line);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            });
            Self {
                endpoint: format!("http://{addr}/lotwuser/lotwreport.adi"),
                requests,
                handle: Some(handle),
            }
        }

        fn request_lines(&mut self) -> Vec<String> {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            self.requests.lock().expect("requests").clone()
        }
    }

    impl Drop for MockLotwServer {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                let addr = self
                    .endpoint
                    .trim_start_matches("http://")
                    .split('/')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let _ = std::net::TcpStream::connect(addr);
                let _ = handle.join();
            }
        }
    }

    async fn download(server: &MockLotwServer) -> Result<String, LotwError> {
        let since = "2026-05-15 07:08:09";
        download_lotw_report_from(&server.endpoint, "TST&CALL", SECRET, since, true).await
    }

    const REPORT: &str = "ARRL Logbook of the World Status Report\n\
        <PROGRAMID:4>LoTW\n<APP_LoTW_NUMREC:1>1\n<eoh>\n\
        <CALL:5>W1AW<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:6>120000\
        <QSL_RCVD:1>Y<QSLRDATE:8>20260921<eor>\n<APP_LoTW_EOF>\n";

    #[tokio::test]
    async fn b11_report_query_asks_for_qso_records_and_qsls_only() {
        let mut server = MockLotwServer::start("200 OK", REPORT);
        let text = download(&server).await.expect("report");
        assert!(text.contains("<CALL:5>W1AW"));
        let lines = server.request_lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = &lines[0];
        assert!(line.starts_with("GET /lotwuser/lotwreport.adi?"), "{line}");
        assert!(line.contains("qso_query=1"), "{line}");
        assert!(line.contains("qso_qsl=yes"), "{line}");
        assert!(line.contains("login=TST%26CALL"), "{line}");
        assert!(line.contains("qso_withown=yes"), "{line}");
        assert!(line.contains("qso_qsldetail=yes"), "{line}");
        assert_eq!(line.matches("qso_qslsince=").count(), 1, "{line}");
        assert!(
            line.contains("qso_qslsince=2026-05-15+07%3A08%3A09"),
            "{line}"
        );
    }

    #[tokio::test]
    async fn b11_login_error_page_with_the_lotw_title_is_an_auth_failure() {
        for page in [
            "<html><head><title>ARRL Logbook of the World</title></head>\
             <body>Username/password incorrect</body></html>",
            "<HTML><TITLE>ARRL Logbook of the World</TITLE>USERNAME/PASSWORD INCORRECT</HTML>",
            "<html><title>ARRL Logbook of the World</title><form>\
             <input type=\"password\" name=\"password\"></form></html>",
        ] {
            let server = MockLotwServer::start("200 OK", page);
            assert_eq!(
                download(&server).await,
                Err(LotwError::AuthFailed),
                "{page}"
            );
        }
    }

    #[tokio::test]
    async fn b11_any_status_other_than_200_is_an_error_even_with_adif() {
        for (status, code) in [
            ("503 Service Unavailable", 503),
            ("500 Internal Server Error", 500),
            ("404 Not Found", 404),
        ] {
            let server = MockLotwServer::start(status, REPORT);
            assert_eq!(download(&server).await, Err(LotwError::HttpStatus(code)));
        }
    }

    #[tokio::test]
    async fn b11_html_page_without_an_adif_header_is_never_success() {
        let server = MockLotwServer::start(
            "200 OK",
            "<html><title>ARRL Logbook of the World</title>Down for maintenance</html>",
        );
        let result = download(&server).await;
        assert!(
            matches!(result, Err(LotwError::UnknownResponse(_))),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn b11_echoed_password_never_reaches_the_error() {
        let server = MockLotwServer::start("200 OK", &format!("<html>bad {SECRET}</html>"));
        let result = download(&server).await;
        let Err(LotwError::UnknownResponse(snippet)) = result else {
            panic!("expected an unknown response, got {result:?}");
        };
        assert!(!snippet.contains(SECRET), "{snippet}");
    }

    #[test]
    fn b11_classification_checks_status_then_login_errors_then_the_header() {
        assert_eq!(classify_lotw_report(200, REPORT), Ok(()));
        assert_eq!(
            classify_lotw_report(200, &REPORT.replace("<eoh>", "<EOH>")),
            Ok(())
        );
        assert_eq!(
            classify_lotw_report(503, REPORT),
            Err(LotwError::HttpStatus(503))
        );
        assert_eq!(
            classify_lotw_report(200, "Unknown Username <eoh>"),
            Err(LotwError::AuthFailed)
        );
        assert!(matches!(
            classify_lotw_report(200, "ARRL Logbook of the World"),
            Err(LotwError::UnknownResponse(_))
        ));
        // Text after the ADIF header belongs to the records and is not a login error.
        assert_eq!(
            classify_lotw_report(
                200,
                "<eoh><CALL:4>W1AW<COMMENT:18>password incorrect<eor><APP_LoTW_EOF>"
            ),
            Ok(())
        );
        // Truncated HTTP 200 without <APP_LoTW_EOF> must fail closed.
        assert!(matches!(
            classify_lotw_report(200, "<eoh><CALL:4>W1AW<QSL_RCVD:1>Y<eor>"),
            Err(LotwError::UnknownResponse(_))
        ));
    }

    /// Kompletność: znacznik końca albo zgodna liczba; liczba liczy też rekordy odrzucone.
    #[test]
    fn v160_4b_a_report_is_whole_when_the_count_agrees() {
        let report = |numrec: &str, records: &str, end: &str| {
            format!("ARRL\n<APP_LoTW_LASTQSL:19>2026-12-24 10:11:12\n{numrec}<eoh>\n{records}{end}")
        };
        let good = "<CALL:5>W1AAA<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:4>1200\
            <STATION_CALLSIGN:6>SP6INA<QSL_RCVD:1>Y<QSLRDATE:8>20260921\
            <CREDIT_GRANTED:4>DXCC<GRIDSQUARE:4>FN31<CQZ:1>5<eor>\n";
        // Bez `CALL`: parser go odrzuca, ale rekord w raporcie był.
        let broken = "<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:4>1200<eor>\n";
        let both = format!("{good}{broken}");
        let eof = "<APP_LoTW_EOF>\n";
        for (text, records) in [
            (report("<APP_LoTW_NUMREC:1>2\n", &both, eof), 2),
            (report("<APP_LoTW_NUMREC:1>2\n", &both, ""), 2),
            (report("", good, eof), 1),
            (report("<APP_LoTW_NUMREC:1>0\n", "", eof), 0),
        ] {
            assert_eq!(classify_lotw_report(200, &text), Ok(()));
            let read = read_lotw_report(&text).unwrap();
            assert_eq!(read.records, records);
            assert_eq!(read.last_qsl.as_deref(), Some("2026-12-24 10:11:12"));
            if let Some(first) = read.confirmations.first() {
                assert_eq!(first.own_call.as_deref(), Some("SP6INA"));
                assert_eq!(first.credit.as_deref(), Some("DXCC"));
                assert_eq!(first.rdate.as_deref(), Some("20260921"));
                let detail = [("cqz", "5"), ("gridsquare", "FN31")];
                assert_eq!(
                    first.detail,
                    detail.map(|(field, value)| (field.to_string(), value.to_string()))
                );
            }
        }
        // Raport urwany w dowolnym miejscu przed końcem ostatniego rekordu nie jest cały.
        let whole = report("<APP_LoTW_NUMREC:1>2\n", &both, "");
        let start = whole.find("<eoh>").unwrap() + 5;
        for cut in start..whole.rfind("<eor>").unwrap() + 5 {
            let read = read_lotw_report(&whole[..cut]);
            assert!(
                matches!(read, Err(LotwError::Incomplete { declared: 2, .. })),
                "{cut}: {read:?}"
            );
        }
        // Ucięty raport: z końcem albo bez, liczba się nie zgadza.
        for end in ["", eof] {
            let text = report("<APP_LoTW_NUMREC:1>3\n", &both, end);
            assert_eq!(
                read_lotw_report(&text),
                Err(LotwError::Incomplete {
                    declared: 3,
                    counted: 2
                })
            );
        }
        assert!(classify_lotw_report(200, &report("", good, "")).is_err());
        // Zła data w nagłówku nie staje się znacznikiem.
        let text = report("", good, eof).replace("2026-12-24 10:11:12", "2026-13-24 10:11:12");
        assert_eq!(read_lotw_report(&text).unwrap().last_qsl, None);
    }

    #[test]
    fn b11_unconfirmed_records_are_never_confirmations() {
        let adif = "<CALL:5>W1AAA<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:4>1200<QSL_RCVD:1>N<eor>\
            <CALL:5>W1BBB<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:4>1201<eor>\
            <CALL:5>W1CCC<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:4>1202<QSL_RCVD:1>Y<eor>\
            <CALL:5>W1DDD<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20260920<TIME_ON:4>1203<LOTW_QSL_RCVD:1>y<eor>";
        let calls: Vec<String> = parse_lotw_confirmations(adif)
            .into_iter()
            .map(|c| c.callsign)
            .collect();
        assert_eq!(calls, vec!["W1CCC", "W1DDD"]);
    }
}

#[cfg(test)]
mod tqsl_contract_tests {
    use super::*;
    use crate::cloud::upload_plan::BatchOutcome;

    fn run_with_status(status: TqslStatus, exit_code: Option<i32>, stderr: &str) -> TqslRun {
        TqslRun {
            status,
            exit_code,
            stderr_excerpt: stderr.to_string(),
            stdout_excerpt: String::new(),
        }
    }

    /// `F-LOW-12`: plik z dziennikiem dla TQSL czyta tylko właściciel; po wysyłce znika.
    #[cfg(unix)]
    #[tokio::test]
    async fn v160_5b_the_tqsl_file_is_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let (tqsl, seen) = (dir.path().join("tqsl"), dir.path().join("seen"));
        let script = format!(
            "#!/bin/sh\nfor last; do :; done\nls -l \"$last\" > '{0}'\ncat \"$last\" >> '{0}'\n",
            seen.display()
        );
        std::fs::write(&tqsl, script).unwrap();
        std::fs::set_permissions(&tqsl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = run_tqsl_async(&tqsl, "Home", "<CALL:5>W1ABC<EOR>").await;
        assert_eq!(run.unwrap().exit_code, Some(0));
        let seen = std::fs::read_to_string(seen).unwrap();
        assert!(seen.starts_with("-rw-------"), "{seen}");
        assert!(seen.ends_with("<CALL:5>W1ABC<EOR>"), "{seen}");
        let path = seen
            .split_whitespace()
            .map(Path::new)
            .find(|path| path.extension().is_some_and(|kind| kind == "adi"));
        assert!(!path.unwrap().exists());
    }

    #[test]
    fn documented_exit_codes_map_to_documented_statuses() {
        let expected = [
            (0, TqslStatus::Success),
            (1, TqslStatus::CancelledByUser),
            (2, TqslStatus::RejectedByLotw),
            (3, TqslStatus::UnexpectedResponse),
            (4, TqslStatus::TqslError),
            (5, TqslStatus::TqslLibError),
            (6, TqslStatus::InputFileError),
            (7, TqslStatus::OutputFileError),
            (8, TqslStatus::NoQsosProcessed),
            (9, TqslStatus::SomeQsosProcessed),
            (10, TqslStatus::SyntaxError),
            (11, TqslStatus::ConnectionError),
        ];
        for (code, status) in expected {
            assert_eq!(
                classify_tqsl_exit(Some(code)),
                status,
                "kod wyjścia TQSL {code}"
            );
        }
    }

    #[test]
    fn undocumented_or_missing_exit_code_is_unknown() {
        assert_eq!(classify_tqsl_exit(Some(12)), TqslStatus::Unknown);
        assert_eq!(classify_tqsl_exit(Some(-1)), TqslStatus::Unknown);
        assert_eq!(classify_tqsl_exit(Some(255)), TqslStatus::Unknown);
        assert_eq!(classify_tqsl_exit(None), TqslStatus::Unknown);
    }

    #[test]
    fn only_exit_code_zero_is_success() {
        for code in [1i32, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] {
            assert!(
                !classify_tqsl_exit(Some(code)).as_str().is_empty(),
                "kod {code} musi mieć opis"
            );
            let run = run_with_status(classify_tqsl_exit(Some(code)), Some(code), "");
            assert!(
                !tqsl_batch_outcome(&run).is_accepted(),
                "kod {code} nie może być sukcesem"
            );
        }
        let ok = run_with_status(TqslStatus::Success, Some(0), "");
        assert!(tqsl_batch_outcome(&ok).is_accepted());
    }

    #[test]
    fn partial_exit_code_nine_is_partial_not_success() {
        let run = run_with_status(TqslStatus::SomeQsosProcessed, Some(9), "");
        let outcome = tqsl_batch_outcome(&run);
        assert!(matches!(outcome, BatchOutcome::PartiallyAccepted { .. }));
        assert!(!outcome.is_accepted());
    }

    #[test]
    fn duplicate_or_out_of_range_exit_code_eight_is_not_success() {
        let run = run_with_status(TqslStatus::NoQsosProcessed, Some(8), "");
        assert!(matches!(
            tqsl_batch_outcome(&run),
            BatchOutcome::NoRecordsProcessed { .. }
        ));
    }

    #[test]
    fn cancellation_is_never_success() {
        let run = run_with_status(TqslStatus::CancelledByUser, Some(1), "");
        assert!(matches!(tqsl_batch_outcome(&run), BatchOutcome::Cancelled));
    }

    #[test]
    fn timeout_is_never_success() {
        let run = run_with_status(TqslStatus::TimedOut, None, "");
        assert!(matches!(
            tqsl_batch_outcome(&run),
            BatchOutcome::TimedOut { .. }
        ));
    }

    #[test]
    fn connection_error_is_a_failure_not_a_success() {
        let run = run_with_status(TqslStatus::ConnectionError, Some(11), "");
        assert!(matches!(
            tqsl_batch_outcome(&run),
            BatchOutcome::Failed { .. }
        ));
    }

    #[test]
    fn final_status_line_is_parsed_from_the_last_matching_line() {
        let stderr = "06:05:56 PM: /home/x/k1mu.adi: 414 QSO records were duplicates\n\
                      06:05:56 PM: Final Status: Some QSOs were duplicates or out of date range (9)\n";
        assert_eq!(
            parse_tqsl_final_status(stderr),
            Some((
                "Some QSOs were duplicates or out of date range".to_string(),
                9
            ))
        );
    }

    #[test]
    fn final_status_success_line_is_parsed() {
        let stderr = "17:21:33 PM: Final Status: Success (0)";
        assert_eq!(
            parse_tqsl_final_status(stderr),
            Some(("Success".to_string(), 0))
        );
    }

    #[test]
    fn final_status_without_line_returns_none() {
        assert_eq!(parse_tqsl_final_status(""), None);
        assert_eq!(parse_tqsl_final_status("random output"), None);
        assert_eq!(parse_tqsl_final_status("Final Status: no code"), None);
    }

    #[test]
    fn exit_code_is_authoritative_over_stderr() {
        // Exit code mówi o sukcesie, a stderr zawiera starą linię o duplikatach.
        let stderr = "Final Status: Some QSOs were duplicates or out of date range (9)";
        assert_eq!(classify_tqsl_run(Some(0), stderr), TqslStatus::Success);
    }

    #[test]
    fn stderr_is_the_fallback_when_exit_code_is_missing() {
        let stderr = "06:05:56 PM: Final Status: Success (0)";
        assert_eq!(classify_tqsl_run(None, stderr), TqslStatus::Success);
        assert_eq!(classify_tqsl_run(None, "no status"), TqslStatus::Unknown);
    }

    #[test]
    fn run_description_contains_code_when_known() {
        let run = run_with_status(TqslStatus::Success, Some(0), "");
        assert!(run.describe().contains('0'));
        assert!(run.is_success());
        let unknown = run_with_status(TqslStatus::Unknown, None, "");
        assert!(!unknown.is_success());
    }

    /// `10B.1h` (`F-MED-21`): hasło LoTW nie trafia do `{:?}`.
    #[test]
    fn f_med_21_debug_never_shows_the_password() {
        let client = LotwClient::new("SP6INA", "SECRET_LOTW_PASSWORD_123");
        let shown = format!("{client:?}");
        assert!(!shown.contains("SECRET_LOTW_PASSWORD_123"), "{shown}");
        assert!(shown.contains("SP6INA") && shown.contains("<redacted>"));
    }

    /// `G-06-LOW-05`: wynik TQSL stoi na końcu długiego tekstu.
    #[cfg(unix)]
    #[tokio::test]
    async fn v160_7c_the_result_after_a_long_text_is_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let tqsl = dir.path().join("tqsl");
        let warning = "Warning: a duplicate QSO was left out. ".repeat(30);
        // Zabity program nie ma kodu wyjścia, więc zostaje tylko tekst.
        let script = format!(
            "#!/bin/sh\necho '{warning}' >&2\necho 'Final Status: No QSOs (8)' >&2\nkill -9 $$\n"
        );
        std::fs::write(&tqsl, script).unwrap();
        std::fs::set_permissions(&tqsl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = run_tqsl_async(&tqsl, "Home", "<EOR>").await.unwrap();
        assert_eq!(
            (run.exit_code, run.status),
            (None, TqslStatus::NoQsosProcessed)
        );
        assert!(run.stderr_excerpt.ends_with("No QSOs (8)"));
        assert!(run.stderr_excerpt.starts_with("Warning"));
    }
}
