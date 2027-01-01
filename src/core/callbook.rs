// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{Msg, key};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub enum CallbookError {
    Http(String),
    Json(String),
    NotFound,
}

impl std::fmt::Display for CallbookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(detail) => write!(f, "HTTP request failed: {detail}"),
            Self::Json(detail) => write!(f, "JSON parse failed: {detail}"),
            Self::NotFound => write!(f, "Station not found in FCC database"),
        }
    }
}

impl std::error::Error for CallbookError {}

impl CallbookError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::NotFound => Msg::new(key::CALLBOOK_NOT_FOUND),
            Self::Http(detail) | Self::Json(detail) => {
                Msg::new(key::CALLBOOK_ERROR).arg("detail", detail)
            }
        }
    }
}

/// Dane korespondenta pobrane z internetowej bazy danych (QRZ.COM / HamQTH)
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct CallbookData {
    pub callsign: String,
    pub name: Option<String>,
    pub qth: Option<String>,
    pub gridsquare: Option<String>,
    pub state: Option<String>,
    pub dxcc: Option<u32>,
    pub country: Option<String>,
    pub qsl_manager: Option<String>,
    pub email: Option<String>,
    pub image_url: Option<String>,
}

/// Źródło danych callbook używane w agregacji z priorytetami.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallbookSource {
    /// Lokalna baza offline (tabele użytkownika).
    Local,
    /// Cache offline wyników wcześniejszych zapytań online.
    Cache,
    /// Darmowe API callook.info (stacje USA z bazy FCC).
    Callook,
    /// HamQTH XML (wymaga loginu/hasła).
    HamQth,
    /// QRZ.com XML (wymaga loginu/hasła).
    Qrz,
}

impl CallbookSource {
    /// Czytelna etykieta źródła (interfejs PL).
    pub fn label(&self) -> &'static str {
        match self {
            CallbookSource::Local => "Lokalna baza (offline)",
            CallbookSource::Cache => "Cache offline",
            CallbookSource::Callook => "Callook.info (USA)",
            CallbookSource::HamQth => "HamQTH",
            CallbookSource::Qrz => "QRZ.com",
        }
    }
}

/// Domyślna kolejność źródeł: najpierw tanie/offline, potem online.
pub fn default_callbook_priority() -> Vec<CallbookSource> {
    vec![
        CallbookSource::Local,
        CallbookSource::Cache,
        CallbookSource::Callook,
        CallbookSource::HamQth,
        CallbookSource::Qrz,
    ]
}

/// Lokalna baza danych Callbook (offline) + cache wyników online
#[derive(Debug, Clone)]
pub struct LocalCallbook {
    cache_path: Option<PathBuf>,
    cache_ttl_days: u32,
    /// Callbook i managerowie QSL zaimportowani przez użytkownika.
    user: Arc<std::sync::RwLock<crate::core::reference::tables::UserTables>>,
}

impl Default for LocalCallbook {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalCallbook {
    pub fn new() -> Self {
        Self {
            cache_path: None,
            cache_ttl_days: 30,
            user: crate::core::reference::loader::user_tables(),
        }
    }

    /// Korzysta z podanych tabel użytkownika zamiast współdzielonych.
    #[must_use]
    pub fn with_user_tables(
        mut self,
        user: Arc<std::sync::RwLock<crate::core::reference::tables::UserTables>>,
    ) -> Self {
        self.user = user;
        self
    }

    /// Włącza trwały cache offline dla wyników zapytań online.
    pub fn with_cache(mut self, cache_path: Option<PathBuf>, ttl_days: u32) -> Self {
        self.cache_path = cache_path;
        self.cache_ttl_days = ttl_days.max(1);
        self
    }

    /// Pobiera dane z cache offline (jeśli nie starsze niż TTL).
    pub fn cache_lookup(&self, callsign: &str) -> Option<CallbookData> {
        let clean = callsign.trim().to_uppercase();
        if clean.is_empty() {
            return None;
        }
        let path = self.cache_path.as_ref()?;
        if !path.exists() {
            return None;
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let ttl_secs = u64::from(self.cache_ttl_days) * 86_400;
        let now = unix_now();
        let mut stmt = conn
            .prepare(
                "SELECT Name, QTH, Grid, State, DXCC, Country, Manager, Email, ImageUrl, LastFetched \
                 FROM CallbookCache WHERE Call = ?1 LIMIT 1",
            )
            .ok()?;

        stmt.query_row([&clean], |row| {
            let last_fetched: i64 = row.get(9).unwrap_or(0);
            if last_fetched < 0 || now.saturating_sub(last_fetched as u64) > ttl_secs {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            Ok(CallbookData {
                callsign: clean.clone(),
                name: row.get(0).ok().and_then(|s: String| clean_opt_str(&s)),
                qth: row.get(1).ok().and_then(|s: String| clean_opt_str(&s)),
                gridsquare: row.get(2).ok().and_then(|s: String| clean_opt_str(&s)),
                state: row.get(3).ok().and_then(|s: String| clean_opt_str(&s)),
                dxcc: row.get(4).ok(),
                country: row.get(5).ok().and_then(|s: String| clean_opt_str(&s)),
                qsl_manager: row.get(6).ok().and_then(|s: String| clean_opt_str(&s)),
                email: row.get(7).ok().and_then(|s: String| clean_opt_str(&s)),
                image_url: row.get(8).ok().and_then(|s: String| clean_opt_str(&s)),
            })
        })
        .ok()
    }

    /// Zapisuje dane callbook do cache offline (upsert).
    pub fn cache_store(&self, data: &CallbookData) {
        let Some(path) = &self.cache_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(conn) = Connection::open(path) else {
            return;
        };
        let _ = conn.execute(
            "CREATE TABLE IF NOT EXISTS CallbookCache (
                Call TEXT PRIMARY KEY,
                Name TEXT, QTH TEXT, Grid TEXT, State TEXT,
                DXCC INTEGER, Country TEXT, Manager TEXT, Email TEXT, ImageUrl TEXT,
                LastFetched INTEGER
            )",
            [],
        );
        let _ = conn.execute(
            "INSERT INTO CallbookCache
                (Call, Name, QTH, Grid, State, DXCC, Country, Manager, Email, ImageUrl, LastFetched)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(Call) DO UPDATE SET
                Name = excluded.Name, QTH = excluded.QTH, Grid = excluded.Grid,
                State = excluded.State, DXCC = excluded.DXCC, Country = excluded.Country,
                Manager = excluded.Manager, Email = excluded.Email,
                ImageUrl = excluded.ImageUrl, LastFetched = excluded.LastFetched",
            rusqlite::params![
                data.callsign,
                data.name.as_deref(),
                data.qth.as_deref(),
                data.gridsquare.as_deref(),
                data.state.as_deref(),
                data.dxcc,
                data.country.as_deref(),
                data.qsl_manager.as_deref(),
                data.email.as_deref(),
                data.image_url.as_deref(),
                unix_now() as i64,
            ],
        );
    }

    /// Wyszukuje stację w lokalnych tabelach użytkownika (callbook i managerowie QSL)
    pub fn lookup(&self, callsign: &str) -> Option<CallbookData> {
        let clean = callsign.trim().to_uppercase();
        if clean.is_empty() {
            return None;
        }

        // Pobieramy bazowy znak, np. z DL/SP1ADT bierzemy SP1ADT, z SP1ADT/P bierzemy SP1ADT
        let base_call = extract_base_call(&clean);

        let user = self
            .user
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Callbook zaimportowany przez użytkownika (pełny znak, potem bazowy).
        let mut data: Option<CallbookData> = [clean.as_str(), base_call]
            .iter()
            .find_map(|c| user.find_callbook(c))
            .map(|e| CallbookData {
                callsign: clean.clone(),
                name: e.name.clone(),
                qth: e.qth.clone(),
                gridsquare: e.grid.clone(),
                state: e.state.clone(),
                dxcc: None,
                country: None,
                qsl_manager: e.manager.clone(),
                email: None,
                image_url: None,
            });

        // Managerowie QSL zaimportowani przez użytkownika.
        if data
            .as_ref()
            .is_none_or(|d| d.qsl_manager.as_deref().is_none_or(str::is_empty))
            && let Some(m) = [clean.as_str(), base_call]
                .iter()
                .find_map(|c| user.find_manager(c))
        {
            match &mut data {
                Some(d) => d.qsl_manager = Some(m.manager),
                None => {
                    data = Some(CallbookData {
                        callsign: clean.clone(),
                        name: None,
                        qth: None,
                        gridsquare: None,
                        state: None,
                        dxcc: None,
                        country: None,
                        qsl_manager: Some(m.manager),
                        email: None,
                        image_url: None,
                    });
                }
            }
        }

        data
    }
}

/// Pomocnik oczyszczający puste ciągi i znaki specjalne
fn clean_opt_str(s: &str) -> Option<String> {
    let trimmed = s.trim().to_string();
    if trimmed.is_empty() || trimmed == "-" || trimmed == "?" {
        None
    } else {
        Some(trimmed)
    }
}

/// Wyciąga bazowy znak z ewentualnych prefiksów/sufiksów
pub fn extract_base_call(call: &str) -> &str {
    let parts: Vec<&str> = call.split('/').collect();
    if parts.len() == 1 {
        return call;
    }
    // Wybieramy najdłuższą część jako właściwy znak stacji
    let mut longest = parts[0];
    for p in &parts[1..] {
        if p.len() > longest.len() {
            longest = p;
        }
    }
    longest
}

/// Klient darmowego API callook.info (stacje USA z bazy FCC)
pub async fn lookup_callook_info(callsign: &str) -> Result<CallbookData, CallbookError> {
    lookup_callook_at("https://callook.info", callsign).await
}

/// Znak, o który wolno zapytać callook.info: bez dopisków i tylko z liter i cyfr, bo staje się
/// częścią adresu. Pytanie ma sens tylko o stację, której znak zaczyna się od znaku z USA.
#[must_use]
pub fn callook_call(callsign: &str) -> Option<String> {
    let clean = callsign.trim().to_uppercase();
    let base = extract_base_call(&clean);
    let plain = base.len() >= 3 && base.bytes().all(|byte| byte.is_ascii_alphanumeric());
    let mut chars = base.chars();
    let usa = match chars.next() {
        Some('W' | 'K' | 'N') => true,
        Some('A') => chars.next().is_some_and(|c| ('A'..='L').contains(&c)),
        _ => false,
    };
    (plain && usa && clean.starts_with(base)).then(|| base.to_string())
}

/// Treść odpowiedzi, którą wolno czytać: tylko z kodem 200. Strona błędu nie jest danymi stacji.
pub(crate) async fn read_ok(resp: reqwest::Response) -> Result<Vec<u8>, CallbookError> {
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(CallbookError::Http(format!("HTTP {status}")));
    }
    crate::core::http::read_response_capped(resp, crate::core::http::API_RESPONSE_LIMIT)
        .await
        .map_err(|e| CallbookError::Http(e.to_string()))
}

async fn lookup_callook_at(base: &str, callsign: &str) -> Result<CallbookData, CallbookError> {
    let clean = callook_call(callsign).ok_or(CallbookError::NotFound)?;
    let url = format!("{base}/{clean}/json");

    let client = crate::core::http::http_client_with_timeout(6);

    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| CallbookError::Http(e.to_string()))?;
    let body = read_ok(resp).await?;
    let json: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| CallbookError::Json(e.to_string()))?;

    if json.get("status").and_then(|v| v.as_str()) != Some("VALID") {
        return Err(CallbookError::NotFound);
    }

    let raw_name = json.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let name = format_american_name(raw_name);

    let mut qth = None;
    let mut state = None;
    if let Some(addr) = json.get("address")
        && let Some(line2) = addr.get("line2").and_then(|v| v.as_str())
    {
        // format: "PERU, MA 01235"
        let parts: Vec<&str> = line2.split(',').collect();
        if !parts.is_empty() {
            qth = Some(parts[0].trim().to_string());
        }
        if parts.len() > 1 {
            let st_zip = parts[1].trim();
            let st_words: Vec<&str> = st_zip.split_whitespace().collect();
            if !st_words.is_empty() {
                state = Some(st_words[0].trim().to_uppercase());
            }
        }
    }

    let grid = json
        .get("location")
        .and_then(|loc| loc.get("gridsquare"))
        .and_then(|v| v.as_str())
        .map(str::to_uppercase);

    let (dxcc, country) = match state.as_deref() {
        Some("AK") => (Some(6), Some("Alaska".to_string())),
        Some("HI") => (Some(110), Some("Hawaii".to_string())),
        Some("PR") => (Some(202), Some("Puerto Rico".to_string())),
        Some("VI") => (Some(285), Some("US Virgin Islands".to_string())),
        Some("GU") => (Some(103), Some("Guam".to_string())),
        Some("MP") => (Some(166), Some("Mariana Islands".to_string())),
        Some("AS") => (Some(9), Some("American Samoa".to_string())),
        _ => {
            if clean.starts_with("KL")
                || clean.starts_with("AL")
                || clean.starts_with("NL")
                || clean.starts_with("WL")
            {
                (Some(6), Some("Alaska".to_string()))
            } else if clean.starts_with("KH6")
                || clean.starts_with("NH6")
                || clean.starts_with("WH6")
                || clean.starts_with("AH6")
                || clean.starts_with("KH7")
                || clean.starts_with("NH7")
                || clean.starts_with("WH7")
                || clean.starts_with("AH7")
            {
                (Some(110), Some("Hawaii".to_string()))
            } else if clean.starts_with("KP4")
                || clean.starts_with("NP4")
                || clean.starts_with("WP4")
                || clean.starts_with("KP3")
                || clean.starts_with("NP3")
                || clean.starts_with("WP3")
            {
                (Some(202), Some("Puerto Rico".to_string()))
            } else if clean.starts_with("KP2")
                || clean.starts_with("NP2")
                || clean.starts_with("WP2")
            {
                (Some(285), Some("US Virgin Islands".to_string()))
            } else if clean.starts_with("KH2")
                || clean.starts_with("NH2")
                || clean.starts_with("WH2")
                || clean.starts_with("AH2")
            {
                (Some(103), Some("Guam".to_string()))
            } else {
                (Some(291), Some("United States".to_string()))
            }
        }
    };

    let name = (!name.is_empty()).then_some(name);
    let full = callsign.trim().to_uppercase();
    if full != clean {
        // Adres z FCC jest domowy, a stacja z dopiskiem pracuje skądinąd.
        return Ok(CallbookData {
            callsign: full,
            name,
            ..CallbookData::default()
        });
    }
    Ok(CallbookData {
        callsign: clean,
        name,
        qth,
        gridsquare: grid,
        state,
        dxcc,
        country,
        qsl_manager: None,
        email: None,
        image_url: None,
    })
}

/// Konwertuje nazwisko z FCC "DOE, JOHN M" na czytelne "John Doe"
fn format_american_name(raw: &str) -> String {
    let clean = raw.trim();
    if clean.is_empty() {
        return String::new();
    }
    if clean.contains(',') {
        let parts: Vec<&str> = clean.split(',').collect();
        let last = to_title_case(parts[0].trim());
        let first = if parts.len() > 1 {
            to_title_case(parts[1].trim())
        } else {
            String::new()
        };
        if first.is_empty() {
            last
        } else {
            format!("{first} {last}")
        }
    } else {
        to_title_case(clean)
    }
}

fn to_title_case(s: &str) -> String {
    let mut result = String::new();
    for word in s.split_whitespace() {
        if !result.is_empty() {
            result.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            result.extend(first.to_uppercase());
            result.extend(chars.flat_map(char::to_lowercase));
        }
    }
    result
}

/// Aktualny czas uniksowy w sekundach.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Atrapa callook.info: jedna odpowiedź; zwraca adres i pierwszy wiersz żądania.
    fn one_answer(status: &str, body: &str) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (seen, line) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = [0; 4096];
            let read = stream.read(&mut head).unwrap();
            let head = String::from_utf8_lossy(&head[..read]).into_owned();
            let _ = seen.send(head.lines().next().unwrap_or_default().to_string());
            let _ = stream.write_all(answer.as_bytes());
        });
        (base, line)
    }

    const FCC: &str = r#"{"status":"VALID","name":"DOE, JOHN M",
        "address":{"line2":"PERU, MA 01235"},"location":{"gridsquare":"FN32"}}"#;

    #[tokio::test]
    async fn v160_7b_only_an_answer_with_code_200_is_read() {
        for status in ["403 Forbidden", "500 Error"] {
            let (base, _line) = one_answer(status, FCC);
            let found = lookup_callook_at(&base, "K1AA").await;
            assert!(matches!(found, Err(CallbookError::Http(_))), "{status}");
        }
        let (base, line) = one_answer("200 OK", FCC);
        let found = lookup_callook_at(&base, "K1AA").await.unwrap();
        assert_eq!(line.recv().unwrap(), "GET /K1AA/json HTTP/1.1");
        assert_eq!(found.qth.as_deref(), Some("PERU"));
    }

    /// Dopisek nie trafia do adresu, a adres domowy nie staje się miejscem pracy stacji.
    #[tokio::test]
    async fn v160_7b_callook_is_asked_about_the_home_call() {
        let (base, line) = one_answer("200 OK", FCC);
        let found = lookup_callook_at(&base, "k1aa/kh6").await.unwrap();
        assert_eq!(line.recv().unwrap(), "GET /K1AA/json HTTP/1.1");
        assert_eq!(found.callsign, "K1AA/KH6");
        assert_eq!(found.name.as_deref(), Some("John M Doe"));
        assert_eq!(
            (found.dxcc, found.state, found.gridsquare),
            (None, None, None)
        );
        for (call, asked) in [
            ("K1AA", Some("K1AA")),
            ("AA1AA/M", Some("AA1AA")),
            ("SP6INA", None),
            ("AP2AA", None),
            // Zagraniczna stacja w USA i amerykańska za granicą: FCC nie wie, skąd pracują.
            ("W1/SP6INA", None),
            ("VP9/K1AA", None),
            ("K1AA?x=1", None),
            ("K1..", None),
        ] {
            assert_eq!(callook_call(call).as_deref(), asked, "{call}");
        }
    }

    #[test]
    fn test_extract_base_call() {
        assert_eq!(extract_base_call("SP6INA"), "SP6INA");
        assert_eq!(extract_base_call("DL/SP6INA"), "SP6INA");
        assert_eq!(extract_base_call("SP6INA/P"), "SP6INA");
        assert_eq!(extract_base_call("SP/DL1ABC/M"), "DL1ABC");
    }

    #[test]
    fn test_format_american_name() {
        assert_eq!(format_american_name("ROBBINS, DAVID R"), "David R Robbins");
        assert_eq!(format_american_name("DOE, JOHN"), "John Doe");
        assert_eq!(format_american_name("MARIUSZ WOZNIAK"), "Mariusz Wozniak");
    }

    #[test]
    fn test_local_callbook_lookup() {
        use crate::core::reference::tables::{TableKind, UserTables, import_table};
        use std::sync::RwLock;

        let root = tempfile::tempdir().unwrap();
        let cb_csv = root.path().join("callbook.csv");
        std::fs::write(
            &cb_csv,
            "#splogbook-callbook,1\ncallsign,name,qth,grid,state,manager\n\
             QA1ADT,Andrzej,Zlocieniec,JO83am,,\n\
             QA2QSL,Jan,Testowo,JO81wa,,\n",
        )
        .unwrap();
        import_table(root.path(), TableKind::Callbook, &cb_csv).unwrap();

        let mgr_csv = root.path().join("qsl-managers.csv");
        std::fs::write(
            &mgr_csv,
            "#splogbook-qsl-managers,1\ncallsign,manager\nQA2QSL,QB9MGR\n",
        )
        .unwrap();
        import_table(root.path(), TableKind::QslManagers, &mgr_csv).unwrap();

        let tables = Arc::new(RwLock::new(UserTables::load(root.path()).0));
        let cb = LocalCallbook::new().with_user_tables(tables);

        let data = cb.lookup("QA1ADT").expect("exact callbook entry");
        assert_eq!(data.callsign, "QA1ADT");
        assert_eq!(data.name.as_deref(), Some("Andrzej"));
        assert_eq!(data.qth.as_deref(), Some("Zlocieniec"));
        assert_eq!(data.gridsquare.as_deref(), Some("JO83am"));

        // Prefix fallback to base call
        let prefixed = cb.lookup("DL/QA1ADT").expect("base call fallback");
        assert_eq!(prefixed.name.as_deref(), Some("Andrzej"));

        // Manager merged from QslManagers table when missing in callbook
        let merged = cb.lookup("QA2QSL/P").expect("merged manager");
        assert_eq!(merged.name.as_deref(), Some("Jan"));
        assert_eq!(merged.qsl_manager.as_deref(), Some("QB9MGR"));
    }

    #[test]
    fn test_callbook_cache_roundtrip() {
        let cache_path =
            std::env::temp_dir().join(format!("splogbook_cache_test_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&cache_path);

        let cb = LocalCallbook::new().with_cache(Some(cache_path.clone()), 30);
        let data = CallbookData {
            callsign: "SP6INA".to_string(),
            name: Some("Mariusz".to_string()),
            qth: Some("Wrocław".to_string()),
            gridsquare: Some("JO81WA".to_string()),
            state: None,
            dxcc: Some(269),
            country: Some("Poland".to_string()),
            qsl_manager: None,
            email: None,
            image_url: None,
        };

        cb.cache_store(&data);

        let got = cb
            .cache_lookup("sp6ina")
            .expect("cache should return stored entry");
        assert_eq!(got.callsign, "SP6INA");
        assert_eq!(got.name.as_deref(), Some("Mariusz"));
        assert_eq!(got.qth.as_deref(), Some("Wrocław"));
        assert_eq!(got.gridsquare.as_deref(), Some("JO81WA"));
        assert_eq!(got.dxcc, Some(269));
        assert_eq!(got.country.as_deref(), Some("Poland"));

        let _ = std::fs::remove_file(&cache_path);
    }
}

#[cfg(test)]
mod user_table_tests {
    use super::*;
    use crate::core::reference::tables::{TableKind, UserTables, import_table};
    use std::sync::RwLock;

    fn shared(files: &[(TableKind, &str)]) -> Arc<RwLock<UserTables>> {
        let root = tempfile::tempdir().unwrap();
        for (kind, text) in files {
            let p = root.path().join(format!("{}.csv", kind.set_name()));
            std::fs::write(&p, text).unwrap();
            import_table(root.path(), *kind, &p).unwrap();
        }
        Arc::new(RwLock::new(UserTables::load(root.path()).0))
    }

    #[test]
    fn user_callbook_answers_offline_lookups() {
        let cb = LocalCallbook::new().with_user_tables(shared(&[(
            TableKind::Callbook,
            "#splogbook-callbook,1\ncallsign,name,qth,grid,state,manager\nQA1AA,Test Operator,Testville,JO81wa,QS,QB1BB\n",
        )]));
        let d = cb.lookup("qa1aa").unwrap();
        assert_eq!(d.callsign, "QA1AA");
        assert_eq!(d.name.as_deref(), Some("Test Operator"));
        assert_eq!(d.qth.as_deref(), Some("Testville"));
        assert_eq!(d.gridsquare.as_deref(), Some("JO81wa"));
        assert_eq!(d.state.as_deref(), Some("QS"));
        assert_eq!(d.qsl_manager.as_deref(), Some("QB1BB"));
        // Portable and guest forms fall back to the base call.
        assert_eq!(
            cb.lookup("QA1AA/P").unwrap().name.as_deref(),
            Some("Test Operator")
        );
        assert!(cb.lookup("QA9ZZ").is_none());
    }

    #[test]
    fn user_managers_complete_a_lookup_without_callbook_entry() {
        let cb = LocalCallbook::new().with_user_tables(shared(&[(
            TableKind::QslManagers,
            "#splogbook-qsl-managers,1\ncallsign,manager\nQA2AA,QB2BB\n",
        )]));
        let d = cb.lookup("QA2AA").unwrap();
        assert_eq!(d.qsl_manager.as_deref(), Some("QB2BB"));
        assert_eq!(d.name, None);
    }

    #[test]
    fn no_data_gives_no_result_and_no_panic() {
        let cb = LocalCallbook::new().with_user_tables(Arc::default());
        assert!(cb.lookup("QA1AA").is_none());
        assert!(cb.lookup("").is_none());
    }
}
