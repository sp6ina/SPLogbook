// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Klient eQSL.cc.
//!
//! Kontrakt uploadu oparty wyłącznie na oficjalnej dokumentacji eQSL
//! (`https://www.eqsl.cc/qslcard/ImportADIF.txt`, wersja z 01.03.2026):
//!
//!  * procesor to `https://www.eQSL.cc/qslcard/ImportADIF.cfm`, wywoływany
//!    metodą **FORM POST**,
//!  * ładunek ADIF jest plikiem w polu `Filename` (`multipart/form-data`): polem `ADIFData`
//!    wolno wysłać tylko jedno QSO, a paczka ma ich więcej,
//!  * poświadczenia są przekazywane polami formularza `EQSL_USER`/`EQSL_PSWD`
//!    (dokumentacja: „do NOT encapsulate them in ADIF style tags!”),
//!  * odpowiedź to strona HTML oznaczona komentarzem
//!    `<!-- Reply form eQSL.cc ADIF Real-time Interface -->`,
//!  * **sukces jest tekstem w treści**, nie kodem HTTP:
//!    `Result: x out of y records added`, gdzie `x == y` oznacza pełną akceptację,
//!  * `Warning:` oznacza rekord, który **nie został** zaimportowany,
//!  * `Error:` jest błędem krytycznym, a **każdy status HTTP inny niż 200** także,
//!  * od 02.03.2026 ładunek bez co najmniej jednego `<EOR>` kończy program
//!    **bez żadnego komunikatu** — brak linii `Result:` nie jest sukcesem.
//!
//! Dlatego ten moduł nigdy nie uznaje odpowiedzi za sukces bez jawnego dowodu
//! (`Result:`), a nieznaną odpowiedź klasyfikuje jako niejednoznaczną.

use crate::core::confirm_sync::RemoteConfirmation;
use crate::core::upload_outcome::SendOutcome;
use reqwest::Client;

/// Oficjalny endpoint procesora `ImportADIF` (dokumentacja eQSL).
pub const EQSL_IMPORT_ENDPOINT: &str = "https://www.eqsl.cc/qslcard/ImportADIF.cfm";

/// Komentarz identyfikujący stronę odpowiedzi procesora.
pub const EQSL_REPLY_MARKER: &str = "Reply form eQSL.cc ADIF Real-time Interface";

/// Oficjalny adres skrzynki odbiorczej (`https://www.eqsl.cc/qslcard/DownloadInBox.txt`).
pub const EQSL_INBOX_ENDPOINT: &str = "https://www.eqsl.cc/qslcard/DownloadInBox.cfm";

/// Wynik pojedynczego wywołania `ImportADIF`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqslSubmission {
    pub http_status: u16,
    /// Kiedy serwis pozwala spróbować znowu (`Retry-After`, sekundy).
    pub retry_after: Option<u64>,
    pub body: String,
}

impl EqslSubmission {
    /// Krótki, zredagowany fragment treści do komunikatów i logów.
    pub fn body_excerpt(&self) -> String {
        let trimmed = self.body.trim();
        let mut excerpt: String = trimmed.chars().take(300).collect();
        if trimmed.chars().count() > 300 {
            excerpt.push('…');
        }
        excerpt
    }
}

/// Błąd transportu przy wysyłce do eQSL (bez treści żądania i bez sekretów).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EqslSubmitError {
    /// Przekroczono limit czasu — wynik jest niejednoznaczny.
    Timeout,
    /// Połączenie nie powstało: eQSL niczego nie dostał.
    NotSent(String),
    /// Błąd połączenia/transportu.
    Transport(String),
}

impl std::fmt::Display for EqslSubmitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => write!(f, "eQSL: przekroczono limit czasu połączenia"),
            Self::NotSent(detail) | Self::Transport(detail) => {
                write!(f, "eQSL: błąd połączenia: {detail}")
            }
        }
    }
}

impl std::error::Error for EqslSubmitError {}

/// Klasyfikacja odpowiedzi `ImportADIF`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EqslClassification {
    /// Odpowiedź zawiera `Result: x out of y records added`.
    RecordsResult { added: usize, total: usize },
    /// Błąd krytyczny, po którym nic nie zostało zaimportowane.
    FatalNothingImported { detail: String },
    /// Błąd krytyczny, po którym stan importu jest niejednoznaczny
    /// (m.in. błędy zatrzymujące przetwarzanie na konkretnym rekordzie).
    FatalAmbiguous { detail: String },
    /// Brak `Result:`, ale obecne są ostrzeżenia o rekordach niezaimportowanych.
    WarningsOnly { rejected: usize, detail: String },
    /// Brak jakiegokolwiek dowodu (`Result:`), w tym ciche zakończenie przy
    /// braku `<EOR>`.
    NoResult { detail: String },
}

impl std::fmt::Display for EqslClassification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RecordsResult { added, total } => {
                write!(f, "eQSL: dodano {added} z {total} rekordów")
            }
            Self::FatalNothingImported { detail } => {
                write!(f, "eQSL: błąd krytyczny (nic nie zaimportowano): {detail}")
            }
            Self::FatalAmbiguous { detail } => {
                write!(
                    f,
                    "eQSL: błąd krytyczny o niejednoznacznym stanie importu: {detail}"
                )
            }
            Self::WarningsOnly { rejected, detail } => {
                write!(f, "eQSL: {rejected} rekordów niezaimportowanych: {detail}")
            }
            Self::NoResult { detail } => write!(f, "eQSL: brak wyniku importu: {detail}"),
        }
    }
}

/// Poświadczenia eQSL do wysyłki ADIF.
pub struct EqslClient {
    client: Client,
    username: String,
    password: String,
    /// Nadpisanie endpointu wyłącznie w zakresie testów (`#[cfg(test)]`).
    /// W kompilacji produkcyjnej pole nie istnieje.
    #[cfg(test)]
    endpoint: Option<String>,
    /// Nadpisanie adresu skrzynki `DownloadInBox` wyłącznie w testach (`#[cfg(test)]`).
    #[cfg(test)]
    inbox_endpoint: Option<String>,
}

impl EqslClient {
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        // Hasło jest wysyłane w POST: przekierowania muszą być wyłączone.
        let client = crate::core::http::http_client_no_redirect(15);
        Self {
            client,
            username: username.into(),
            password: password.into(),
            #[cfg(test)]
            endpoint: None,
            #[cfg(test)]
            inbox_endpoint: None,
        }
    }

    /// Adres skrzynki odbiorczej. W produkcji zawsze oficjalny [`EQSL_INBOX_ENDPOINT`].
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn inbox_endpoint(&self) -> &str {
        #[cfg(test)]
        {
            if let Some(endpoint) = self.inbox_endpoint.as_deref() {
                return endpoint;
            }
        }
        EQSL_INBOX_ENDPOINT
    }

    /// Nadpisuje adres skrzynki wyłącznie w testach (serwer loopback).
    #[cfg(test)]
    pub fn with_test_inbox_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.inbox_endpoint = Some(endpoint.into());
        self
    }

    /// Endpoint wysyłki. W produkcji zawsze oficjalny procesor eQSL.
    ///
    /// `self` jest używane wyłącznie w kompilacji testowej (nadpisanie
    /// endpointu jest dostępne tylko pod `#[cfg(test)]`).
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn upload_endpoint(&self) -> &str {
        #[cfg(test)]
        {
            if let Some(endpoint) = self.endpoint.as_deref() {
                return endpoint;
            }
        }
        EQSL_IMPORT_ENDPOINT
    }

    /// Nadpisuje endpoint wyłącznie w testach (serwer loopback).
    #[cfg(test)]
    pub fn with_test_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    /// Wysyła paczkę i klasyfikuje odpowiedź dla kolejki.
    pub async fn send(&self, adif: &str, records: usize) -> SendOutcome {
        match self.upload_adif(adif).await {
            Ok(submission) => crate::cloud::classify::eqsl(
                &crate::cloud::classify::Reply {
                    status: submission.http_status,
                    retry_after: submission.retry_after,
                    body: Some(submission.body),
                },
                records,
            ),
            Err(EqslSubmitError::NotSent(detail)) => SendOutcome::NotSent(detail),
            Err(error) => SendOutcome::Unknown(error.to_string()),
        }
    }

    /// Wysyła jeden pakiet ADIF do procesora eQSL.
    ///
    /// Świadomie **bez automatycznego ponawiania**: wynik niejednoznaczny
    /// (timeout, zerwane połączenie) nie może być zamieniony w sukces przez retry.
    /// Treść odpowiedzi jest redagowana z hasła, zanim opuści tę funkcję.
    pub async fn upload_adif(&self, adif_content: &str) -> Result<EqslSubmission, EqslSubmitError> {
        let file = reqwest::multipart::Part::bytes(adif_content.as_bytes().to_vec())
            .file_name("splogbook.adi");
        let form = reqwest::multipart::Form::new()
            .text("EQSL_USER", self.username.clone())
            .text("EQSL_PSWD", self.password.clone())
            .part("Filename", file);
        let response = self
            .client
            .post(self.upload_endpoint())
            .multipart(form)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    EqslSubmitError::NotSent(crate::core::http::sanitize_network_error(&e))
                } else if e.is_timeout() {
                    EqslSubmitError::Timeout
                } else {
                    EqslSubmitError::Transport(crate::core::http::sanitize_network_error(&e))
                }
            })?;

        let http_status = response.status().as_u16();
        let retry_after = crate::cloud::classify::retry_after_of(&response);
        if (300..400).contains(&http_status) {
            return Err(EqslSubmitError::Transport(format!(
                "HTTP redirect {http_status} is not allowed for an upload"
            )));
        }
        let body =
            crate::core::http::read_text_capped(response, crate::core::http::API_RESPONSE_LIMIT)
                .await
                .map_err(|e| {
                    if e == crate::core::http::CappedReadError::Timeout {
                        EqslSubmitError::Timeout
                    } else {
                        EqslSubmitError::Transport(e.to_string())
                    }
                })?;

        Ok(EqslSubmission {
            http_status,
            retry_after,
            body: redact_secret(&body, &self.password),
        })
    }

    /// Pobiera skrzynkę odbiorczą potwierdzonych łączności z serwisu eQSL.cc.
    ///
    /// Oficjalna dokumentacja (`https://www.eqsl.cc/qslcard/DownloadInBox.txt`,
    /// wersja z 12.10.2025) opisuje ten interfejs **wyłącznie** jako wywołanie
    /// z parametrami `UserName` i `Password` w URL. POST nie jest udokumentowany,
    /// a sesja/cookie są wzmiankowane bez żadnego mechanizmu (brak adresu
    /// logowania, nazwy cookie i czasu życia tokenu). Zmiana metody byłaby
    /// wymyśleniem protokołu, dlatego:
    ///
    ///  * adres powstaje jako [`crate::core::http::SecretUrl`] i nigdy nie jest zamieniany na tekst,
    ///  * klient ma **wyłączone przekierowania**, więc query nie może zostać
    ///    przeniesiony do innego adresu,
    ///  * błąd transportu jest sanowany, a strona z odpowiedzią na hasło jest z niego
    ///    redagowana. Sam plik ADIF przychodzi osobnym żądaniem, bez poświadczeń, i zostaje
    ///    bez zmian: hasło bywa zwykłym słowem albo znakiem, który jest też w dzienniku.
    ///
    /// `since` to `RcvdSince` (`RRRRMMDDGGMM`); `None` pobiera całą skrzynkę.
    pub async fn download_inbox_adif(
        &self,
        since: Option<&str>,
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        use crate::core::http::{SecretUrl, http_client_no_redirect};
        use reqwest::StatusCode;

        let client = http_client_no_redirect(INBOX_TIMEOUT_SECS);
        let mut query = vec![
            ("UserName", self.username.as_str()),
            ("Password", self.password.as_str()),
        ];
        query.extend(since.map(|since| ("RcvdSince", since)));
        let secret_url = SecretUrl::parse_with_params(self.inbox_endpoint(), &query)?;

        let resp = secret_url.get(&client).send().await.map_err(
            |e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            },
        )?;

        let status = resp.status();
        let body = crate::core::http::read_text_capped(resp, crate::core::http::API_RESPONSE_LIMIT)
            .await
            .map_err(|e| format!("eQSL: błąd odczytu odpowiedzi ({}): {}", status.as_u16(), e))?;
        let body = redact_secret(&body, &self.password);

        // Oficjalna dokumentacja: HTTP 200 jest zwracane także dla strony
        // „You are not yet logged in”, więc status HTTP nie jest dowodem.
        if status != StatusCode::OK {
            return Err(format!(
                "eQSL: pobieranie skrzynki odrzucone (HTTP {})",
                status.as_u16()
            )
            .into());
        }

        // Opis podaje ten tekst dla nadawczej; przy pytaniu o nowsze niż ostatnio znaczy to samo.
        if since.is_some() && body.to_ascii_lowercase().contains(EQSL_EMPTY_MARKER) {
            return Ok(String::new());
        }

        // B-11, krok 1: strona HTML z komunikatem o zbudowanym pliku i łączem do pliku `.adi`
        // (adresu pliku nie wolno konstruować — dokumentacja przenosi katalog plików).
        let file_url = inbox_adi_link(&body, self.inbox_endpoint())?;
        if !self.is_trusted_download_url(&file_url) {
            return Err("eQSL: łącze do pliku ADIF wskazuje poza serwis eqsl.cc".into());
        }

        // Krok 2: sam plik ADIF, bez poświadczeń i bez przekierowań.
        let file_resp = client.get(file_url).send().await.map_err(
            |e| -> Box<dyn std::error::Error + Send + Sync> {
                crate::core::http::sanitize_network_error(&e).into()
            },
        )?;
        let file_status = file_resp.status();
        let adif =
            crate::core::http::read_text_capped(file_resp, crate::core::http::LOG_DOWNLOAD_LIMIT)
                .await
                .map_err(|e| {
                    format!(
                        "eQSL: błąd odczytu pliku ADIF ({}): {}",
                        file_status.as_u16(),
                        e
                    )
                })?;
        // Tego żądania nie poprzedza hasło, a wymazanie jego liter zmieniłoby dane QSO.
        if file_status != StatusCode::OK {
            return Err(format!(
                "eQSL: pobieranie pliku ADIF odrzucone (HTTP {})",
                file_status.as_u16()
            )
            .into());
        }
        let lower = adif.to_ascii_lowercase();
        let Some(header) = lower.find("<eoh>") else {
            return Err("eQSL: pobrany plik nie jest plikiem ADIF (brak <EOH>)".into());
        };
        // Plik nie ma liczby rekordów; ucięty kończy się w środku rekordu.
        let rest = lower[header + 5..].rsplit("<eor>").next();
        if rest.is_some_and(|rest| rest.contains("<call:")) {
            return Err("eQSL: pobrany plik ADIF jest ucięty".into());
        }
        Ok(adif)
    }

    /// Czy adres pliku z kroku 1 wolno pobrać: w produkcji wyłącznie [`is_eqsl_download_url`];
    /// w testach także host i port nadpisanego adresu skrzynki (serwer loopback).
    #[cfg_attr(not(test), allow(clippy::unused_self))]
    fn is_trusted_download_url(&self, url: &reqwest::Url) -> bool {
        #[cfg(test)]
        {
            if let Some(endpoint) = self.inbox_endpoint.as_deref()
                && let Ok(base) = reqwest::Url::parse(endpoint)
                && base.host_str() == url.host_str()
                && base.port_or_known_default() == url.port_or_known_default()
            {
                return true;
            }
        }
        is_eqsl_download_url(url)
    }
}

/// Budowanie i pobranie dużej skrzynki trwa.
const INBOX_TIMEOUT_SECS: u64 = 120;

const EQSL_EMPTY_MARKER: &str = "you have no log entries";

/// Czyta skrzynkę: potwierdzenia i liczba wszystkich rekordów. Data otrzymania to
/// `EQSL_QSLRDATE`, a bez niej `QSLRDATE` przy `*_QSL_RCVD=Y` (F20-R4).
#[must_use]
pub fn read_inbox(adif: &str) -> (Vec<RemoteConfirmation>, usize) {
    let parsed = crate::core::adif::parse_adif_with_report(adif);
    let records = parsed.qsos.len() + parsed.rejected;
    let items = parsed.qsos.into_iter().map(|qso| {
        let received = [&qso.eqsl_qsl_rcvd, &qso.qsl_rcvd]
            .iter()
            .any(|status| status.trim().eq_ignore_ascii_case("Y"));
        let part =
            |date: &Option<String>| date.as_deref().and_then(crate::core::adif::adif_date_part);
        RemoteConfirmation {
            rdate: part(&qso.eqsl_qslrdate)
                .or_else(|| part(&qso.qsl_rcvd_date).filter(|_| received)),
            callsign: qso.callsign,
            band: qso.band.to_lowercase(),
            mode: qso.mode,
            qso_date: qso.qso_date,
            time_on: Some(qso.time_on).filter(|time| !time.trim().is_empty()),
            own_call: qso.station_callsign,
            detail: Vec::new(),
            credit: None,
        }
    });
    (items.collect(), records)
}

/// `RcvdSince` na następny raz: dzień przed najnowszą datą otrzymania z raportu. Opis nie podaje
/// strefy czasu, a daty są bez godziny, stąd dzień zapasu; powtórzone eQSL niczego nie zmieniają.
/// Data z przyszłości nie może przesunąć znacznika, dlatego `today` ją odsiewa.
#[must_use]
pub fn next_since(items: &[RemoteConfirmation], today: jiff::civil::Date) -> Option<String> {
    let last = items
        .iter()
        .filter_map(|item| item.rdate.as_deref())
        .filter_map(|date| jiff::civil::Date::strptime("%Y%m%d", date).ok())
        .filter(|date| *date <= today.tomorrow().unwrap_or(today))
        .max()?;
    let day = last.yesterday().ok()?;
    Some(format!("{}0000", day.strftime("%Y%m%d")))
}

/// Komunikat strony `DownloadInBox`, który jedyny dowodzi zbudowania pliku ADIF.
pub const EQSL_INBOX_BUILT_MARKER: &str = "Your ADIF log file has been built";

fn is_eqsl_host(host: Option<&str>) -> bool {
    host.is_some_and(|host| {
        let host = host.to_ascii_lowercase();
        host == "eqsl.cc" || host.ends_with(".eqsl.cc")
    })
}

/// Adres pliku ADIF, który wolno pobrać w kroku 2 (B-11): `https`, host `eqsl.cc` albo jego
/// subdomena, domyślny port, bez danych logowania w adresie, ścieżka kończąca się na `.adi`.
pub fn is_eqsl_download_url(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && is_eqsl_host(url.host_str())
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path().to_ascii_lowercase().ends_with(".adi")
}

/// Krok 1 pobierania skrzynki (B-11): sprawdza komunikat [`EQSL_INBOX_BUILT_MARKER`] i zwraca
/// pierwsze łącze `href` do pliku `.adi`, rozwiązane względem adresu strony. Łącze `http` do
/// eqsl.cc jest podnoszone do `https`; inne hosty sprawdza wywołujący.
pub fn inbox_adi_link(body: &str, page_url: &str) -> Result<reqwest::Url, EqslInboxError> {
    let lower = body.to_ascii_lowercase();
    if !lower.contains(&EQSL_INBOX_BUILT_MARKER.to_ascii_lowercase()) {
        return Err(EqslInboxError::NotBuilt(
            body.trim().chars().take(300).collect(),
        ));
    }
    let page =
        reqwest::Url::parse(page_url).map_err(|e| EqslInboxError::InvalidUrl(e.to_string()))?;
    let bytes = lower.as_bytes();
    let mut from = 0;
    while let Some(found) = lower[from..].find("href") {
        let mut index = from + found + 4;
        from = index;
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        if bytes.get(index) != Some(&b'=') {
            continue;
        }
        index += 1;
        while bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        }
        let (start, end) = if let Some(quote @ (b'"' | b'\'')) = bytes.get(index) {
            let start = index + 1;
            let length = lower[start..].find(char::from(*quote)).unwrap_or(0);
            (start, start + length)
        } else {
            let length = lower[index..]
                .find(|c: char| c.is_ascii_whitespace() || c == '>')
                .unwrap_or(lower.len() - index);
            (index, index + length)
        };
        from = end.max(from);
        let value = body[start..end].trim();
        let path = value.split(['?', '#']).next().unwrap_or_default();
        if !path.to_ascii_lowercase().ends_with(".adi") {
            continue;
        }
        let mut url = page
            .join(value)
            .map_err(|e| EqslInboxError::InvalidUrl(e.to_string()))?;
        if url.scheme() == "http" && is_eqsl_host(url.host_str()) {
            let _ = url.set_scheme("https");
        }
        return Ok(url);
    }
    Err(EqslInboxError::NoAdiLink)
}

/// Błąd kroku 1 pobierania skrzynki eQSL (B-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EqslInboxError {
    /// Brak komunikatu [`EQSL_INBOX_BUILT_MARKER`]; początek odpowiedzi (już bez hasła).
    NotBuilt(String),
    /// Strona nie zawiera łącza do pliku `.adi`.
    NoAdiLink,
    /// Nieprawidłowy adres strony albo łącza.
    InvalidUrl(String),
}

impl std::fmt::Display for EqslInboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotBuilt(excerpt) => write!(
                f,
                "eQSL: skrzynka nie została zbudowana (brak komunikatu „{EQSL_INBOX_BUILT_MARKER}”): {excerpt}"
            ),
            Self::NoAdiLink => write!(f, "eQSL: strona skrzynki nie zawiera łącza do pliku .adi"),
            Self::InvalidUrl(detail) => write!(f, "eQSL: nieprawidłowy adres pliku ADIF: {detail}"),
        }
    }
}

impl std::error::Error for EqslInboxError {}

/// Usuwa wszystkie wystąpienia sekretu z tekstu (także pojedynczo znakowanych).
pub fn redact_secret(text: &str, secret: &str) -> String {
    crate::cloud::classify::redact(text, &[secret])
}

/// Klasyfikuje odpowiedź procesora `ImportADIF`.
///
/// Reguły pochodzą wyłącznie z oficjalnej dokumentacji eQSL:
/// 1. status HTTP inny niż 200 jest błędem krytycznym,
/// 2. `Result: x out of y records added` jest jedynym dowodem importu,
/// 3. `Error:` jest błędem krytycznym ( część z nich gwarantuje brak importu,
///    część zatrzymuje przetwarzanie na rekordzie — te są niejednoznaczne),
/// 4. `Warning:` oznacza rekord niezaimportowany,
/// 5. brak `Result:` (np. ciche zakończenie przy braku `<EOR>`) nie jest sukcesem.
pub fn classify_eqsl_response(http_status: u16, body: &str) -> EqslClassification {
    if http_status != 200 {
        return EqslClassification::FatalNothingImported {
            detail: format!("HTTP {http_status}"),
        };
    }

    if let Some((added, total)) = parse_records_result(body) {
        return EqslClassification::RecordsResult { added, total };
    }

    let lower = body.to_ascii_lowercase();
    if lower.contains("error:") {
        let detail = first_line_containing(body, "error:").unwrap_or_else(|| "Error".to_string());
        if is_error_that_imports_nothing(&lower) {
            return EqslClassification::FatalNothingImported { detail };
        }
        return EqslClassification::FatalAmbiguous { detail };
    }

    let warnings = count_occurrences(&lower, "warning:");
    if warnings > 0 {
        return EqslClassification::WarningsOnly {
            rejected: warnings,
            detail: first_line_containing(body, "warning:")
                .unwrap_or_else(|| "Warning".to_string()),
        };
    }

    let detail = if body.contains(EQSL_REPLY_MARKER) {
        "strona odpowiedzi eQSL bez linii `Result:`".to_string()
    } else {
        "nierozpoznana odpowiedź eQSL".to_string()
    };
    EqslClassification::NoResult { detail }
}

/// Wylicza wynik paczki na podstawie klasyfikacji odpowiedzi i liczby rekordów,
/// które faktycznie wysłano.
///
/// Kluczowy niezmiennik: `Accepted` wymaga, aby usługa zaraportowała
/// `Result: n out of n records added` **dla dokładnie tej liczby rekordów,
/// którą wysłano**. Rozbieżność liczby rekordów oznacza, że ładunek nie dotarł
/// w całości i nigdy nie jest traktowana jako sukces.
pub fn eqsl_batch_outcome(
    classification: &EqslClassification,
    expected_records: usize,
) -> crate::cloud::upload_plan::BatchOutcome {
    use crate::cloud::upload_plan::BatchOutcome;

    match classification {
        EqslClassification::RecordsResult { added, total } => {
            // `10B.1h` (`F-MED-17`): więcej dodanych niż wysłanych to błędna odpowiedź usługi.
            if *total != expected_records || *added > expected_records {
                return BatchOutcome::Failed {
                    detail: format!(
                        "eQSL zaraportował {added} dodanych z {total} rekordów, wysłano {expected_records}"
                    ),
                };
            }
            if *added == expected_records && expected_records > 0 {
                BatchOutcome::Accepted
            } else if *added == 0 {
                BatchOutcome::NoRecordsProcessed {
                    detail: "eQSL: 0 rekordów dodanych".to_string(),
                }
            } else {
                BatchOutcome::PartiallyAccepted {
                    rejected: expected_records.saturating_sub(*added),
                    detail: format!("eQSL: dodano {added} z {total}"),
                }
            }
        }
        EqslClassification::FatalNothingImported { detail } => BatchOutcome::Rejected {
            detail: detail.clone(),
        },
        EqslClassification::FatalAmbiguous { detail } | EqslClassification::NoResult { detail } => {
            BatchOutcome::Unknown {
                detail: detail.clone(),
            }
        }
        EqslClassification::WarningsOnly { rejected, detail } => BatchOutcome::PartiallyAccepted {
            rejected: (*rejected).min(expected_records),
            detail: detail.clone(),
        },
    }
}

/// Wyciąga `(added, total)` z linii `Result: x out of y records added`.
pub fn parse_records_result(body: &str) -> Option<(usize, usize)> {
    let lower = body.to_ascii_lowercase();
    let start = lower.find("result:")? + "result:".len();
    let tail = &lower[start..];
    let out_pos = tail.find("out of")?;
    let added = digits_only(&tail[..out_pos]).parse::<usize>().ok()?;
    let after = &tail[out_pos + "out of".len()..];
    let record_pos = after.find("record")?;
    let total = digits_only(&after[..record_pos]).parse::<usize>().ok()?;
    Some((added, total))
}

fn digits_only(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

fn count_occurrences(haystack_lower: &str, needle_lower: &str) -> usize {
    haystack_lower.matches(needle_lower).count()
}

fn first_line_containing(body: &str, needle_lower: &str) -> Option<String> {
    body.lines()
        .find(|line| line.to_ascii_lowercase().contains(needle_lower))
        .map(|line| {
            let trimmed = line.trim();
            let mut out: String = trimmed.chars().take(160).collect();
            if trimmed.chars().count() > 160 {
                out.push('…');
            }
            out
        })
}

/// Błędy, po których dokumentacja gwarantuje, że **nic** nie zostało zaimportowane.
fn is_error_that_imports_nothing(body_lower: &str) -> bool {
    const NOTHING_IMPORTED: &[&str] = &[
        "error: file not saved",
        "error: the system is down",
        "error: uploads with empty file extensions are not allowed",
        "error: the form field filename did not contain a file",
        "error: missing adifdata",
        "error: missing eqsl_user",
        "error: missing eqsl_pswd",
    ];
    if NOTHING_IMPORTED
        .iter()
        .any(|needle| body_lower.contains(needle))
    {
        return true;
    }
    // „No match on eQSL_User/eQSL_Pswd” bez kwalifikatora daty jest błędem
    // wywołującego program (nic nie zaimportowano). Wariant z „for date …”
    // zatrzymuje przetwarzanie na rekordzie, więc jest niejednoznaczny.
    body_lower.contains("error: no match on eqsl_user/eqsl_pswd")
        && !body_lower.contains("for date")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::upload_plan::BatchOutcome;
    use std::io::{Read, Write};

    const SECRET: &str = "TEST_SECRET_DO_NOT_USE_EQSL";

    // ---- klasyfikacja (czysta, bez sieci) ----

    #[test]
    fn http_200_with_full_result_is_a_records_result() {
        let body = "<!-- Reply form eQSL.cc ADIF Real-time Interface --><BR>Result: 3 out of 3 records added<BR>";
        assert_eq!(
            classify_eqsl_response(200, body),
            EqslClassification::RecordsResult { added: 3, total: 3 }
        );
    }

    #[test]
    fn result_line_is_parsed_case_insensitively() {
        assert_eq!(
            parse_records_result("RESULT: 12 OUT OF 12 RECORDS ADDED"),
            Some((12, 12))
        );
        assert_eq!(
            parse_records_result("result: 1 out of 2 records added"),
            Some((1, 2))
        );
    }

    #[test]
    fn result_with_missing_counts_is_not_parsed() {
        assert_eq!(parse_records_result("Result: 200"), None);
        assert_eq!(parse_records_result("Result: 0 records"), None);
        assert_eq!(parse_records_result("nothing here"), None);
    }

    #[test]
    fn non_200_status_is_fatal_even_with_success_text() {
        let body = "Result: 5 out of 5 records added";
        assert!(matches!(
            classify_eqsl_response(500, body),
            EqslClassification::FatalNothingImported { .. }
        ));
        assert!(matches!(
            classify_eqsl_response(503, body),
            EqslClassification::FatalNothingImported { .. }
        ));
    }

    #[test]
    fn documented_nothing_imported_errors_are_fatal() {
        for body in [
            "Error: File not saved",
            "Error: The system is down until 12:00",
            "Error: Uploads with empty file extensions are not allowed",
            "Error: The form field Filename did not contain a file.",
            "Error: Missing ADIFData parameter",
            "Error: Missing eQSL_User",
            "Error: Missing eQSL_Pswd",
            "Error: No match on eQSL_User/eQSL_Pswd",
        ] {
            assert!(
                matches!(
                    classify_eqsl_response(200, body),
                    EqslClassification::FatalNothingImported { .. }
                ),
                "body={body}"
            );
        }
    }

    #[test]
    fn stop_at_record_error_is_ambiguous_not_fatal_nothing() {
        let body = "Error: No match on eQSL_User/eQSL_Pswd for date 20260101 12:00";
        assert!(matches!(
            classify_eqsl_response(200, body),
            EqslClassification::FatalAmbiguous { .. }
        ));
    }

    #[test]
    fn warnings_only_is_a_partial_outcome() {
        let body =
            "Warning: Y=2026 M=01 D=01 Bad record: Duplicate<BR>Warning: Bad QSO Date: 20260231";
        match classify_eqsl_response(200, body) {
            EqslClassification::WarningsOnly { rejected, .. } => assert_eq!(rejected, 2),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reply_page_without_result_is_never_success() {
        let body = include_str_marker_only();
        assert!(matches!(
            classify_eqsl_response(200, &body),
            EqslClassification::NoResult { .. }
        ));
    }

    fn include_str_marker_only() -> String {
        format!("<!-- {EQSL_REPLY_MARKER} --><HTML><BODY></BODY></HTML>")
    }

    #[test]
    fn unrecognised_body_is_never_success() {
        assert!(matches!(
            classify_eqsl_response(200, "<html>hello</html>"),
            EqslClassification::NoResult { .. }
        ));
    }

    #[test]
    fn information_only_body_is_unknown_not_success() {
        let body = "Information: Received 123 bytes<BR>Information: Records were posted to multiple accounts for callsign TST1AA";
        assert!(matches!(
            classify_eqsl_response(200, body),
            EqslClassification::NoResult { .. }
        ));
    }

    // ---- mapowanie na wynik paczki ----

    #[test]
    fn full_result_for_exact_expected_count_is_accepted() {
        let classification = EqslClassification::RecordsResult { added: 5, total: 5 };
        assert_eq!(
            eqsl_batch_outcome(&classification, 5),
            BatchOutcome::Accepted
        );
    }

    #[test]
    fn full_result_for_wrong_expected_count_is_not_accepted() {
        // Usługa widziała mniej rekordów niż wysłano — ładunek nie dotarł w całości.
        let classification = EqslClassification::RecordsResult { added: 4, total: 4 };
        assert!(matches!(
            eqsl_batch_outcome(&classification, 5),
            BatchOutcome::Failed { .. }
        ));
    }

    /// `R3-LOW-09`: komunikat podaje obie liczby usługi, więc widać też „dodano więcej, niż wysłano”.
    #[test]
    fn v160_5b_a_wrong_count_names_added_and_total() {
        let classification = EqslClassification::RecordsResult { added: 7, total: 5 };
        let BatchOutcome::Failed { detail } = eqsl_batch_outcome(&classification, 5) else {
            panic!("more added than sent is an error");
        };
        assert_eq!(
            detail,
            "eQSL zaraportował 7 dodanych z 5 rekordów, wysłano 5"
        );
    }

    #[test]
    fn partial_result_is_partial_not_accepted() {
        let classification = EqslClassification::RecordsResult { added: 2, total: 5 };
        assert_eq!(
            eqsl_batch_outcome(&classification, 5),
            BatchOutcome::PartiallyAccepted {
                rejected: 3,
                detail: "eQSL: dodano 2 z 5".to_string()
            }
        );
    }

    #[test]
    fn zero_added_is_no_records_processed() {
        let classification = EqslClassification::RecordsResult { added: 0, total: 4 };
        assert!(matches!(
            eqsl_batch_outcome(&classification, 4),
            BatchOutcome::NoRecordsProcessed { .. }
        ));
    }

    #[test]
    fn fatal_nothing_is_rejected_and_ambiguous_is_unknown() {
        assert!(matches!(
            eqsl_batch_outcome(
                &EqslClassification::FatalNothingImported { detail: "x".into() },
                3
            ),
            BatchOutcome::Rejected { .. }
        ));
        assert!(matches!(
            eqsl_batch_outcome(
                &EqslClassification::FatalAmbiguous { detail: "x".into() },
                3
            ),
            BatchOutcome::Unknown { .. }
        ));
        assert!(matches!(
            eqsl_batch_outcome(&EqslClassification::NoResult { detail: "x".into() }, 3),
            BatchOutcome::Unknown { .. }
        ));
    }

    #[test]
    fn empty_expected_count_never_yields_accepted() {
        let classification = EqslClassification::RecordsResult { added: 0, total: 0 };
        assert!(!eqsl_batch_outcome(&classification, 0).is_accepted());
    }

    // ---- redakcja ----

    #[test]
    fn passwords_are_redacted_from_any_text() {
        let text = format!("echo {SECRET} and {SECRET}");
        let redacted = redact_secret(&text, SECRET);
        assert!(!redacted.contains(SECRET));
        assert_eq!(redacted.matches("<redacted>").count(), 2);
    }

    #[test]
    fn empty_secret_does_not_rewrite_text() {
        assert_eq!(redact_secret("abc", ""), "abc");
    }

    // ---- serwer loopback (transport testowy tylko w #[cfg(test)]) ----

    struct LoopbackServer {
        base_url: String,
        handle: Option<std::thread::JoinHandle<()>>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Pierwsze wiersze odebranych żądań (np. `GET /ścieżka?query HTTP/1.1`).
        requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl LoopbackServer {
        fn start(response_status: &str, response_body: String, max_requests: usize) -> Self {
            Self::start_script(vec![
                (response_status.to_string(), response_body);
                max_requests
            ])
        }

        /// Kolejne odpowiedzi `(status, treść)` dla kolejnych żądań.
        fn start_script(script: Vec<(String, String)>) -> Self {
            let listener =
                std::net::TcpListener::bind("127.0.0.1:0").expect("loopback bind 127.0.0.1");
            let addr = listener.local_addr().expect("loopback addr");
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop_inner = stop.clone();
            let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let seen = requests.clone();
            let handle = std::thread::spawn(move || {
                listener
                    .set_nonblocking(false)
                    .expect("loopback blocking mode");
                for (response_status, response_body) in script {
                    if stop_inner.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    if stop_inner.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let head = read_http_request(&mut stream);
                    seen.lock()
                        .expect("requests")
                        .push(head.lines().next().unwrap_or_default().to_string());
                    let response = format!(
                        "HTTP/1.1 {response_status}\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                        response_body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
            });
            Self {
                base_url: format!("http://{addr}/"),
                handle: Some(handle),
                stop,
                requests,
            }
        }

        fn request_lines(&self) -> Vec<String> {
            self.requests.lock().expect("requests").clone()
        }
    }

    impl Drop for LoopbackServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(
                self.base_url
                    .trim_start_matches("http://")
                    .trim_end_matches('/'),
            );
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut request_head = String::new();
        loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buffer.extend_from_slice(&chunk[..n]);
                    if let Some(header_end) = find_subslice(&buffer, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
                        request_head.clone_from(&head);
                        let content_length = head
                            .lines()
                            .find_map(|line| {
                                let lower = line.to_ascii_lowercase();
                                lower
                                    .strip_prefix("content-length:")
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        let body_len = buffer.len().saturating_sub(header_end + 4);
                        if body_len >= content_length {
                            break;
                        }
                    }
                }
            }
        }
        request_head
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    #[tokio::test]
    async fn loopback_success_response_is_classified_as_accepted() {
        let server = LoopbackServer::start(
            "200 OK",
            format!("<!-- {EQSL_REPLY_MARKER} --><BR>Result: 2 out of 2 records added<BR>"),
            4,
        );
        let client = EqslClient::new("TSTCALL", SECRET).with_test_endpoint(server.base_url.clone());
        let submission = client
            .upload_adif("<EOR>")
            .await
            .expect("loopback response");
        assert_eq!(submission.http_status, 200);
        let classification = classify_eqsl_response(submission.http_status, &submission.body);
        assert_eq!(
            eqsl_batch_outcome(&classification, 2),
            BatchOutcome::Accepted
        );
    }

    /// Hasło bywa zwykłym słowem: plik z potwierdzeniami musi przyjść bez zmian.
    #[tokio::test]
    async fn v160_7b_the_inbox_file_keeps_words_equal_to_the_password() {
        let file = INBOX_ADIF.replace("<EOH>", "note K1AA<EOH>");
        let server = LoopbackServer::start_script(vec![
            ("200 OK".to_string(), INBOX_PAGE.to_string()),
            ("200 OK".to_string(), file.clone()),
        ]);
        let endpoint = format!("{}qslcard/DownloadInBox.cfm", server.base_url);
        let client = EqslClient::new("TSTCALL", "K1AA").with_test_inbox_endpoint(endpoint);
        assert_eq!(client.download_inbox_adif(None).await.unwrap(), file);
    }

    #[test]
    fn loopback_error_page_is_not_success() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let server = LoopbackServer::start(
                "200 OK",
                "<!-- Reply form eQSL.cc ADIF Real-time Interface -->Error: Missing ADIFData parameter"
                    .to_string(),
                4,
            );
            let client =
                EqslClient::new("TSTCALL", SECRET).with_test_endpoint(server.base_url.clone());
            let submission = client.upload_adif("<EOR>").await.expect("loopback response");
            let classification = classify_eqsl_response(submission.http_status, &submission.body);
            assert!(matches!(
                eqsl_batch_outcome(&classification, 3),
                BatchOutcome::Rejected { .. }
            ));
        });
    }

    #[test]
    fn loopback_http_500_is_not_success() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let server = LoopbackServer::start("500 Internal Server Error", "oops".to_string(), 4);
            let client =
                EqslClient::new("TSTCALL", SECRET).with_test_endpoint(server.base_url.clone());
            let submission = client
                .upload_adif("<EOR>")
                .await
                .expect("loopback response");
            assert_eq!(submission.http_status, 500);
            let classification = classify_eqsl_response(submission.http_status, &submission.body);
            assert!(!eqsl_batch_outcome(&classification, 1).is_accepted());
        });
    }

    #[test]
    fn loopback_echoed_password_is_never_returned() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let server = LoopbackServer::start(
                "200 OK",
                format!("Error: No match on eQSL_User/eQSL_Pswd password={SECRET}"),
                4,
            );
            let client =
                EqslClient::new("TSTCALL", SECRET).with_test_endpoint(server.base_url.clone());
            let submission = client
                .upload_adif("<EOR>")
                .await
                .expect("loopback response");
            assert!(!submission.body.contains(SECRET));
            assert!(submission.body.contains("<redacted>"));
        });
    }

    #[test]
    fn loopback_1000_requests_all_classified_without_false_success() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async {
            let server = LoopbackServer::start(
                "200 OK",
                "<!-- Reply form eQSL.cc ADIF Real-time Interface --><BR>Result: 1 out of 1 records added<BR>"
                    .to_string(),
                1000,
            );
            let client =
                EqslClient::new("TSTCALL", SECRET).with_test_endpoint(server.base_url.clone());
            let mut accepted = 0usize;
            for _ in 0..1000 {
                let submission = client.upload_adif("<EOR>").await.expect("loopback response");
                let classification =
                    classify_eqsl_response(submission.http_status, &submission.body);
                if eqsl_batch_outcome(&classification, 1).is_accepted() {
                    accepted += 1;
                }
            }
            assert_eq!(accepted, 1000);
        });
    }

    #[test]
    fn production_endpoint_is_the_documented_processor() {
        assert_eq!(
            EQSL_IMPORT_ENDPOINT,
            "https://www.eqsl.cc/qslcard/ImportADIF.cfm"
        );
        assert!(!EQSL_IMPORT_ENDPOINT.to_ascii_lowercase().ends_with(".txt"));
        assert!(EQSL_IMPORT_ENDPOINT.starts_with("https://"));
    }

    #[test]
    fn default_client_targets_the_documented_processor() {
        let client = EqslClient::new("TSTCALL", SECRET);
        assert_eq!(client.upload_endpoint(), EQSL_IMPORT_ENDPOINT);
    }

    // ---- B-11: skrzynka odbiorcza w dwóch krokach (strona HTML → plik .adi) ----

    const INBOX_PAGE: &str = "<HTML><BODY><CENTER>Your ADIF log file has been built and is \
        ready to download.<BR><LI><A HREF=\"../downloadedfiles/TSTCALL1234.adi\">.ADI file</A>\
        </CENTER></BODY></HTML>";

    const INBOX_ADIF: &str = "Received eQSLs for TSTCALL\n<PROGRAMID:21>eQSL.cc DownloadInBox\n\
        <EOH>\n<CALL:4>W1AW<QSO_DATE:8>20261001<TIME_ON:4>1200<BAND:3>20M<MODE:2>CW\
        <QSL_SENT:1>Y<QSL_SENT_VIA:1>E<EOR>\n";

    fn inbox_client(server: &LoopbackServer) -> EqslClient {
        EqslClient::new("TSTCALL", SECRET)
            .with_test_inbox_endpoint(format!("{}qslcard/DownloadInBox.cfm", server.base_url))
    }

    fn script(steps: &[(&str, &str)]) -> Vec<(String, String)> {
        steps
            .iter()
            .map(|(status, body)| ((*status).to_string(), (*body).to_string()))
            .collect()
    }

    #[tokio::test]
    async fn b11_inbox_download_follows_the_built_page_link_to_the_adi_file() {
        let server =
            LoopbackServer::start_script(script(&[("200 OK", INBOX_PAGE), ("200 OK", INBOX_ADIF)]));
        let adif = inbox_client(&server)
            .download_inbox_adif(None)
            .await
            .expect("two-step inbox download");
        assert!(adif.contains("<CALL:4>W1AW"), "{adif}");
        let lines = server.request_lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with("GET /qslcard/DownloadInBox.cfm?"),
            "{lines:?}"
        );
        assert_eq!(lines[1], "GET /downloadedfiles/TSTCALL1234.adi HTTP/1.1");
        assert!(
            !lines[1].contains(SECRET),
            "the file request carries no credentials"
        );
    }

    #[tokio::test]
    async fn b11_inbox_page_without_the_built_message_is_an_error() {
        for page in [
            "<HTML>You are not yet logged in</HTML>",
            "<HTML>Error: No such Username/Password found</HTML>",
            "<HTML><A HREF=\"../downloadedfiles/x.adi\">.ADI file</A></HTML>",
        ] {
            let server =
                LoopbackServer::start_script(script(&[("200 OK", page), ("200 OK", INBOX_ADIF)]));
            let result = inbox_client(&server).download_inbox_adif(None).await;
            assert!(result.is_err(), "{page}");
            assert_eq!(server.request_lines().len(), 1, "{page}");
        }
    }

    #[tokio::test]
    async fn b11_inbox_link_outside_eqsl_is_refused_without_a_second_request() {
        for link in [
            "https://eqsl.cc.evil.example/downloadedfiles/x.adi",
            "https://evileqsl.cc/downloadedfiles/x.adi",
            "http://198.51.100.7/downloadedfiles/x.adi",
        ] {
            let page = format!(
                "Your ADIF log file has been built and is ready.<A HREF=\"{link}\">.ADI file</A>"
            );
            let server = LoopbackServer::start_script(vec![
                ("200 OK".to_string(), page),
                ("200 OK".to_string(), INBOX_ADIF.to_string()),
            ]);
            let result = inbox_client(&server).download_inbox_adif(None).await;
            assert!(result.is_err(), "{link}");
            assert_eq!(server.request_lines().len(), 1, "{link}");
        }
    }

    #[tokio::test]
    async fn b11_inbox_file_must_be_adif_with_http_200() {
        for (status, body) in [
            ("200 OK", "<HTML>The file has expired</HTML>"),
            ("404 Not Found", INBOX_ADIF),
            ("500 Internal Server Error", INBOX_ADIF),
        ] {
            let server =
                LoopbackServer::start_script(script(&[("200 OK", INBOX_PAGE), (status, body)]));
            let result = inbox_client(&server).download_inbox_adif(None).await;
            assert!(result.is_err(), "{status}: {body}");
            assert_eq!(server.request_lines().len(), 2, "{status}");
        }
    }

    #[test]
    fn b11_inbox_link_is_resolved_against_the_inbox_page() {
        let url = inbox_adi_link(INBOX_PAGE, EQSL_INBOX_ENDPOINT).expect("link");
        assert_eq!(
            url.as_str(),
            "https://www.eqsl.cc/downloadedfiles/TSTCALL1234.adi"
        );
        assert!(is_eqsl_download_url(&url));

        let page = "your adif log file has been built <a class=x href = \
            'http://www.eqsl.cc/downloadedfiles/A.ADI'>file</a>";
        let url = inbox_adi_link(page, EQSL_INBOX_ENDPOINT).expect("link");
        assert_eq!(url.as_str(), "https://www.eqsl.cc/downloadedfiles/A.ADI");

        let unquoted = "Your ADIF log file has been built <A HREF=../x/B.adi>file</A>";
        let url = inbox_adi_link(unquoted, EQSL_INBOX_ENDPOINT).expect("link");
        assert_eq!(url.as_str(), "https://www.eqsl.cc/x/B.adi");

        // The first .adi link wins; other links on the page are skipped.
        let two = "Your ADIF log file has been built <a href=\"/help.cfm\">help</a>\
            <a href=\"../f/C.adi\">ADI</a><a href=\"../f/D.adi\">ADI</a>";
        let url = inbox_adi_link(two, EQSL_INBOX_ENDPOINT).expect("link");
        assert_eq!(url.as_str(), "https://www.eqsl.cc/f/C.adi");

        assert!(inbox_adi_link("<a href=\"../x.adi\">", EQSL_INBOX_ENDPOINT).is_err());
        assert!(
            inbox_adi_link(
                "Your ADIF log file has been built <a href=\"../x.txt\">",
                EQSL_INBOX_ENDPOINT
            )
            .is_err()
        );
        assert!(inbox_adi_link("Your ADIF log file has been built", EQSL_INBOX_ENDPOINT).is_err());
    }

    #[test]
    fn b11_only_https_eqsl_cc_adi_files_are_trusted() {
        for trusted in [
            "https://www.eqsl.cc/downloadedfiles/a.adi",
            "https://eqsl.cc/downloadedfiles/A.ADI",
        ] {
            let url = reqwest::Url::parse(trusted).expect("url");
            assert!(is_eqsl_download_url(&url), "{trusted}");
        }
        for refused in [
            "http://www.eqsl.cc/downloadedfiles/a.adi",
            "https://eqsl.cc.evil.example/a.adi",
            "https://evileqsl.cc/a.adi",
            "https://www.eqsl.cc/downloadedfiles/a.txt",
            "https://user:pw@www.eqsl.cc/a.adi",
            "https://www.eqsl.cc:8443/a.adi",
            "ftp://www.eqsl.cc/a.adi",
        ] {
            let url = reqwest::Url::parse(refused).expect("url");
            assert!(!is_eqsl_download_url(&url), "{refused}");
        }
        assert_eq!(
            EQSL_INBOX_ENDPOINT,
            "https://www.eqsl.cc/qslcard/DownloadInBox.cfm"
        );
    }

    #[test]
    fn b11_production_client_trusts_only_eqsl_downloads() {
        let client = EqslClient::new("TSTCALL", SECRET);
        assert_eq!(client.inbox_endpoint(), EQSL_INBOX_ENDPOINT);
        let loopback = reqwest::Url::parse("http://127.0.0.1:8080/f/a.adi").expect("url");
        assert!(!client.is_trusted_download_url(&loopback));
    }

    #[tokio::test]
    async fn b11_inbox_http_error_on_the_page_is_an_error() {
        let server =
            LoopbackServer::start_script(script(&[("503 Service Unavailable", INBOX_PAGE)]));
        let result = inbox_client(&server).download_inbox_adif(None).await;
        assert!(result.is_err());
    }

    /// `10B.1h` (`F-MED-17`): więcej dodanych niż wysłanych to błąd, nie panika.
    #[test]
    fn f_med_17_more_added_than_sent_is_a_failure() {
        use crate::cloud::upload_plan::BatchOutcome;
        let outcome =
            eqsl_batch_outcome(&EqslClassification::RecordsResult { added: 5, total: 3 }, 3);
        assert!(
            matches!(outcome, BatchOutcome::Failed { .. }),
            "{outcome:?}"
        );
        let outcome =
            eqsl_batch_outcome(&EqslClassification::RecordsResult { added: 4, total: 4 }, 3);
        assert!(
            matches!(outcome, BatchOutcome::Failed { .. }),
            "{outcome:?}"
        );
    }
}
