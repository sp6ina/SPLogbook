// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use serde::{Deserialize, Serialize};

/// Profil stacji roboczej (Domowa, Terenowa /P, Mobilna /M, Aktywacja SOTA/POTA)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StationProfile {
    pub id: String,
    pub name: String,
    pub callsign: String,
    pub operator: String,
    pub gridsquare: String,
    pub city: String,
    pub country: String,
    pub itu_zone: u32,
    pub cq_zone: u32,
    pub pga_gmina: Option<String>,
    pub sota_ref: Option<String>,
    pub pota_ref: Option<String>,
    /// Własny obszar WWFF; profile zapisane przed `v1.6.0` go nie mają.
    #[serde(default)]
    pub wwff_ref: Option<String>,
    pub power_watts: u32,
    pub default_rig: Option<String>,
    pub default_antenna: Option<String>,
}

impl Default for StationProfile {
    fn default() -> Self {
        Self {
            id: "default".to_string(),
            name: "Home QTH".to_string(),
            callsign: String::new(),
            operator: String::new(),
            gridsquare: String::new(),
            city: String::new(),
            country: String::new(),
            itu_zone: 0,
            cq_zone: 0,
            pga_gmina: None,
            sota_ref: None,
            pota_ref: None,
            wwff_ref: None,
            power_watts: 100,
            default_rig: None,
            default_antenna: None,
        }
    }
}

/// Sprzęt radiowy w stacji (Księga sprzętowa - Equipment Ledger)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EquipmentItem {
    pub id: String,
    pub category: EquipmentCategory,
    pub model: String,
    pub manufacturer: String,
    pub serial_number: Option<String>,
    pub purchase_date: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum EquipmentCategory {
    Transceiver,
    Antenna,
    Amplifier,
    Tuner,
    PowerSupply,
    Keyer,
    Other,
}

impl EquipmentCategory {
    pub fn all() -> &'static [EquipmentCategory] {
        &[
            EquipmentCategory::Transceiver,
            EquipmentCategory::Antenna,
            EquipmentCategory::Amplifier,
            EquipmentCategory::Tuner,
            EquipmentCategory::PowerSupply,
            EquipmentCategory::Keyer,
            EquipmentCategory::Other,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            EquipmentCategory::Transceiver => "Transceiver",
            EquipmentCategory::Antenna => "Antenna",
            EquipmentCategory::Amplifier => "Amplifier",
            EquipmentCategory::Tuner => "Tuner",
            EquipmentCategory::PowerSupply => "Power Supply",
            EquipmentCategory::Keyer => "CW Keyer",
            EquipmentCategory::Other => "Other",
        }
    }
}

fn default_lotw_collect_minutes() -> u32 {
    60
}
fn default_rotor_host() -> String {
    "127.0.0.1".to_string()
}
fn default_rotor_port() -> u16 {
    4533
}
fn default_cat_backend() -> String {
    "hamlib".to_string()
}
fn default_tci_host() -> String {
    "127.0.0.1".to_string()
}
fn default_tci_port() -> u16 {
    40001
}
fn default_fldigi_host() -> String {
    "127.0.0.1".to_string()
}
fn default_fldigi_port() -> u16 {
    7362
}
fn default_js8call_host() -> String {
    "127.0.0.1".to_string()
}
fn default_js8call_port() -> u16 {
    2442
}
fn default_lan_sync_port() -> u16 {
    7373
}
fn default_lan_sync_server_ip() -> String {
    String::new()
}
fn default_theme_preset() -> String {
    "operator_dark".to_string()
}
fn default_font_scale() -> f32 {
    1.0
}
fn default_font_family() -> String {
    String::new()
}
fn default_distance_unit() -> String {
    "km".to_string()
}
fn default_n1mm_broadcast_host() -> String {
    "127.0.0.1".to_string()
}
fn default_n1mm_broadcast_port() -> u16 {
    12060
}
fn default_callbook_cache_enabled() -> bool {
    true
}
fn default_callbook_cache_ttl_days() -> u32 {
    30
}
fn default_profile_id() -> String {
    "default".to_string()
}
/// Port REST API programu; wspólny CAT nie może go zająć.
pub(super) const REST_PORT: u16 = 8420;

fn default_cat_sharing_port() -> u16 {
    4534
}
fn default_hamlib_source() -> String {
    "bundled".to_string()
}
fn default_plugins_dir() -> String {
    "plugins".to_string()
}
fn default_operator_assistant_enabled() -> bool {
    true
}

/// Konfiguracja pojedynczej kolumny w tabeli dziennika łączności
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct LogColumn {
    pub id: String,
    pub label: String,
    pub visible: bool,
    pub width: f32,
}

impl LogColumn {
    fn new(id: &str, label: &str, visible: bool, width: f32) -> Self {
        Self {
            id: id.to_string(),
            label: label.to_string(),
            visible,
            width,
        }
    }
}

/// Zapisany zestaw kolumn dziennika (preset użytkownika).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct ColumnPreset {
    pub name: String,
    pub columns: Vec<LogColumn>,
}

fn default_cloudlog_station_id() -> String {
    "1".to_string()
}

pub fn default_logbook_columns() -> Vec<LogColumn> {
    vec![
        LogColumn::new("nr", "#", true, 40.0),
        LogColumn::new("date", "Data", true, 85.0),
        LogColumn::new("time", "Czas", true, 55.0),
        LogColumn::new("callsign", "Znak", true, 105.0),
        LogColumn::new("band", "Pasmo", true, 60.0),
        LogColumn::new("mode", "Emisja", true, 60.0),
        LogColumn::new("rst_s", "RST S", true, 55.0),
        LogColumn::new("rst_r", "RST R", true, 55.0),
        LogColumn::new("country", "Kraj", true, 130.0),
        LogColumn::new("name", "Imie", false, 90.0),
        LogColumn::new("qsl", "QSL", true, 90.0),
        LogColumn::new("freq", "Freq", false, 80.0),
        LogColumn::new("cqz", "CQZ", false, 45.0),
        LogColumn::new("iota", "IOTA", false, 70.0),
        LogColumn::new("comment", "Uwagi", false, 160.0),
    ]
}

/// Pojedynczy komunikat voice keyer'a (SSB). Komunikat może być odtwarzany
/// z pliku WAV (przez kartę dźwiękową do radia) lub — gdy plik nie jest
/// ustawiony — zastępowany krótkim sygnałem testowym.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceKeyerMessage {
    pub label: String,
    pub text: String,
    pub wav_path: Option<String>,
    pub enabled: bool,
    /// Powtarzanie w pętli do momentu ręcznego zatrzymania (CQ loop).
    pub repeat: bool,
    /// Czy podczas odtwarzania kluczować PTT przez CAT (TX).
    pub ptt: bool,
}

impl Default for VoiceKeyerMessage {
    fn default() -> Self {
        Self {
            label: "F1 CQ".to_string(),
            text: "CQ CQ CQ de SP6INA SP6INA SP6INA k".to_string(),
            wav_path: None,
            enabled: true,
            repeat: false,
            ptt: true,
        }
    }
}

/// Domyślny zestaw slotów voice keyer'a (F1..F4).
pub fn default_voice_keyer_messages() -> Vec<VoiceKeyerMessage> {
    vec![
        VoiceKeyerMessage {
            label: "F1 CQ".to_string(),
            text: "CQ CQ CQ de SP6INA SP6INA SP6INA k".to_string(),
            enabled: true,
            repeat: true,
            ..Default::default()
        },
        VoiceKeyerMessage {
            label: "F2 Raport".to_string(),
            text: "59 59 dziękuję".to_string(),
            enabled: true,
            ..Default::default()
        },
        VoiceKeyerMessage {
            label: "F3 Podziękowanie".to_string(),
            text: "Dziękuję za łączność 73!".to_string(),
            enabled: true,
            ..Default::default()
        },
        VoiceKeyerMessage {
            label: "F4 Znak".to_string(),
            text: "SP6INA SP6INA".to_string(),
            enabled: true,
            ..Default::default()
        },
    ]
}

pub const CURRENT_CONFIG_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    CURRENT_CONFIG_SCHEMA_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigValidationError {
    UnsupportedSchemaVersion(u32),
    EmptyCallsign,
    InvalidPort { name: &'static str, port: u16 },
    PortConflict { port: u16, reason: &'static str },
    CatValidation(String),
}

impl std::fmt::Display for ConfigValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedSchemaVersion(v) => {
                write!(f, "nieobsługiwana wersja schematu konfiguracji: {v}")
            }
            Self::EmptyCallsign => write!(f, "skonfigurowana stacja wymaga niepustego znaku"),
            Self::InvalidPort { name, port } => {
                write!(f, "nieprawidłowy port {name}: {port} (wymagany 1..=65535)")
            }
            Self::PortConflict { port, reason } => write!(f, "konflikt portu {port}: {reason}"),
            Self::CatValidation(err) => write!(f, "błąd walidacji konfiguracji CAT: {err}"),
        }
    }
}

impl std::error::Error for ConfigValidationError {}

/// Ustawienia kopii zapasowych (STAGE-V140-S5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    /// Odstęp kopii okresowych bazy w minutach; 0 wyłącza kopie okresowe.
    pub interval_minutes: u32,
    /// Liczba zachowywanych kopii bazy i kopii ADIF.
    pub keep: u32,
    /// Kopia bazy przy zamknięciu programu.
    pub on_exit: bool,
    /// Kopia ręczna i kopia przy zamknięciu zapisują też dziennik w ADIF.
    pub with_adif: bool,
}

impl BackupSettings {
    pub const MAX_INTERVAL_MINUTES: u32 = 24 * 60;
    pub const MAX_KEEP: u32 = 500;

    /// Liczba kopii do zachowania, zawsze w zakresie 1..=MAX_KEEP.
    pub fn keep_count(&self) -> usize {
        self.keep.clamp(1, Self::MAX_KEEP) as usize
    }

    /// Odstęp kopii okresowych; `None`, gdy są wyłączone.
    pub fn interval(&self) -> Option<std::time::Duration> {
        (self.interval_minutes > 0).then(|| {
            std::time::Duration::from_secs(
                u64::from(self.interval_minutes.min(Self::MAX_INTERVAL_MINUTES)) * 60,
            )
        })
    }
}

impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            interval_minutes: 30,
            keep: crate::core::backup::DEFAULT_BACKUP_KEEP as u32,
            on_exit: true,
            with_adif: true,
        }
    }
}

/// Domyślne makra F1..F8.
pub fn default_cw_macros() -> Vec<String> {
    [
        "CQ TEST %MYCALL% %MYCALL% TEST",
        "%HISCALL% 5NN %SERIAL%",
        "TU %MYCALL% TEST",
        "%MYCALL%",
        "%HISCALL%",
        "QTH %MYQTH% LOC %MYLOC%",
        "%SERIAL%",
        "?",
    ]
    .iter()
    .map(|m| (*m).to_string())
    .collect()
}

/// Klucz CW i makra F1..F8 (STAGE-V140-S6).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CwConfig {
    pub keyer: crate::core::cw_keyer_settings::CwKeyerSettings,
    pub macros: Vec<String>,
}

impl Default for CwConfig {
    fn default() -> Self {
        Self {
            keyer: crate::core::cw_keyer_settings::CwKeyerSettings::default(),
            macros: default_cw_macros(),
        }
    }
}

/// Ustawienia wodospadu audio zapamiętywane między uruchomieniami.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaterfallSettings {
    /// Identyfikator palety (`WaterfallPalette::id`).
    pub palette: String,
    pub fft_index: usize,
    pub gain_db: f32,
    pub floor_db: f32,
    pub color_scale: f32,
    pub auto_level: bool,
    pub peak_hold: bool,
    pub view_max_hz: f32,
}

impl Default for WaterfallSettings {
    fn default() -> Self {
        Self {
            palette: "classic".to_string(),
            fft_index: 1,
            gain_db: 0.0,
            floor_db: -100.0,
            color_scale: 1.0,
            auto_level: true,
            peak_hold: true,
            view_max_hz: 3000.0,
        }
    }
}

/// Stan interfejsu zapamiętywany między uruchomieniami (STAGE-V140-S5): filtry,
/// rozmiar strony dziennika, wodospad, wyszukiwarka duplikatów i bieżące zawody.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiStateConfig {
    pub log_page_size: usize,
    pub cluster_band: String,
    pub cluster_mode: String,
    pub cluster_status: String,
    /// Filtr statusu spotów w trwających zawodach.
    pub cluster_contest: String,
    pub cluster_source: String,
    pub cluster_pota_sota_only: bool,
    pub waterfall: WaterfallSettings,
    pub duplicates_match_date: bool,
    pub contest_name: String,
    /// Następny numer seryjny w zawodach; nie zaczyna się od 001 po każdym restarcie.
    pub contest_next_serial: u32,
    /// Sesja zawodów trwa także po restarcie programu.
    pub contest_session: Option<crate::core::contest_session::ContestSession>,
}

impl Default for UiStateConfig {
    fn default() -> Self {
        Self {
            log_page_size: 50,
            cluster_band: "ALL".to_string(),
            cluster_mode: "ALL".to_string(),
            cluster_status: "ALL".to_string(),
            cluster_contest: "ALL".to_string(),
            cluster_source: "ALL".to_string(),
            cluster_pota_sota_only: false,
            waterfall: WaterfallSettings::default(),
            duplicates_match_date: true,
            contest_name: "SP DX Contest".to_string(),
            contest_next_serial: 1,
            contest_session: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Opaque identifier of the current keychain entry, never the secret itself.
    #[serde(default)]
    pub secret_store_id: String,
    pub is_configured: bool,
    pub station: StationProfile,
    pub equipment: Vec<EquipmentItem>,
    pub dark_theme: bool,
    /// Identyfikator wybranego predefiniowanego motywu kolorystycznego
    /// (patrz `gui::theme::ThemePreset::id()`). Nadrzędny wobec `dark_theme`.
    #[serde(default = "default_theme_preset")]
    pub theme_preset: String,

    // Konfiguracja Hamlib CAT
    pub cat_host: String,
    pub cat_port: u16,
    pub cat_enabled: bool,
    pub cat_poll_rate_ms: u64,
    pub cat_rig_model: String,
    pub cat_serial_port: String,
    pub cat_baud_rate: u32,
    pub cat_rig_id: u32,
    pub cat_auto_start_rigctld: bool,
    #[serde(default = "default_hamlib_source")]
    pub cat_hamlib_source: String,
    #[serde(default)]
    pub cat_custom_rigctld_path: String,

    // Profile stacji roboczej (Wieloprofilowość)
    #[serde(default)]
    pub station_profiles: Vec<StationProfile>,
    #[serde(default = "default_profile_id")]
    pub active_profile_id: String,

    // Udostępnianie CAT (Hamlib proxy server dla WSJT-X / JTDX)
    #[serde(default)]
    pub cat_sharing_enabled: bool,
    #[serde(default = "default_cat_sharing_port")]
    pub cat_sharing_port: u16,

    // Konfiguracja Rotora
    #[serde(default = "default_rotor_host")]
    pub rotor_host: String,
    #[serde(default = "default_rotor_port")]
    pub rotor_port: u16,

    // Konfiguracja TCI
    #[serde(default = "default_cat_backend")]
    pub cat_backend: String,
    #[serde(default = "default_tci_host")]
    pub tci_host: String,
    #[serde(default = "default_tci_port")]
    pub tci_port: u16,

    /// Nowoczesny kanoniczny model konfiguracji stacji wieloradiowej CAT (NATIVE-6B).
    #[serde(default)]
    pub cat_station: Option<crate::core::cat_config::CatStationConfig>,
    /// Konta sieciowe radiów Kenwood; hasła są w magazynie poświadczeń.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub kenwood_lan_logins: crate::core::cat_config::KnsLogins,

    // Konfiguracja FLDigi
    #[serde(default = "default_fldigi_host")]
    pub fldigi_host: String,
    #[serde(default = "default_fldigi_port")]
    pub fldigi_port: u16,
    /// Praca w tle z FLDigi.
    #[serde(default)]
    pub fldigi: FldigiSettings,

    // Konfiguracja JS8Call (TCP API)
    #[serde(default)]
    pub js8call_enabled: bool,
    #[serde(default = "default_js8call_host")]
    pub js8call_host: String,
    #[serde(default = "default_js8call_port")]
    pub js8call_port: u16,

    // Konfiguracja emisji N1MM Logger+ UDP broadcast (GridTracker, overlay itp.)
    #[serde(default)]
    pub n1mm_broadcast_enabled: bool,
    #[serde(default = "default_n1mm_broadcast_host")]
    pub n1mm_broadcast_host: String,
    #[serde(default = "default_n1mm_broadcast_port")]
    pub n1mm_broadcast_port: u16,

    // Voice keyer (SSB)
    #[serde(default = "default_voice_keyer_messages")]
    pub voice_keyer_messages: Vec<VoiceKeyerMessage>,

    // Profile układu operatorskiego (workspace)
    #[serde(default)]
    pub workspace_profiles: Vec<WorkspaceProfile>,

    // System pluginów użytkownika (Rhai)
    #[serde(default = "default_operator_assistant_enabled")]
    pub plugins_enabled: bool,
    #[serde(default = "default_plugins_dir")]
    pub plugins_dir: String,

    // Zintegrowany pasek asystenta operatora
    #[serde(default = "default_operator_assistant_enabled")]
    pub operator_assistant_enabled: bool,

    // Historia i weryfikacja dokładności prognoz propagacyjnych
    #[serde(default)]
    pub propagation_history: crate::core::propagation_history::PropagationHistory,

    // Konfiguracja Multi-Op LAN
    #[serde(default = "default_lan_sync_port")]
    pub lan_sync_port: u16,
    #[serde(default = "default_lan_sync_server_ip")]
    pub lan_sync_server_ip: String,
    /// Hasło współdzielone wymagane od stacji klienckich łączących się z hostem
    /// Multi-Op LAN. Puste = brak uwierzytelniania (niezalecane poza zaufaną siecią).
    #[serde(default)]
    #[serde(skip_serializing)]
    pub lan_sync_secret: String,

    // Konfiguracja ARRL LoTW
    pub lotw_tqsl_path: String,
    pub lotw_station_name: String,
    pub lotw_username: String,
    #[serde(skip_serializing)]
    pub lotw_password: String,

    // Konfiguracja QRZ.com XML Callbook
    pub qrz_username: String,
    #[serde(skip_serializing)]
    pub qrz_password: String,
    #[serde(skip_serializing)]
    pub qrz_api_key: String,
    pub qrz_auto_lookup: bool,

    // Konfiguracja eQSL.cc
    pub eqsl_username: String,
    #[serde(skip_serializing)]
    pub eqsl_password: String,

    // Konfiguracja Club Log
    pub clublog_callsign: String,
    pub clublog_email: String,
    #[serde(skip_serializing)]
    pub clublog_password: String,
    #[serde(skip_serializing)]
    pub clublog_api_key: String,
    /// Token REST API v1; podany wybiera nową drogę zamiast e-maila, hasła i klucza.
    #[serde(default, skip_serializing)]
    pub clublog_token: String,
    /// Znak konta, do którego należy token. Wychodzi w `User-Agent` i tylko do Club Log.
    #[serde(default)]
    pub clublog_account_callsign: String,

    // Konfiguracja Cloudlog REST API
    pub cloudlog_url: String,
    #[serde(skip_serializing)]
    pub cloudlog_api_key: String,
    #[serde(default = "default_cloudlog_station_id")]
    pub cloudlog_station_id: String,
    /// Sprawdzone „Sprawdź połączenie”: pod adresem jest Wavelog, a nie Cloudlog.
    #[serde(default)]
    pub cloudlog_is_wavelog: bool,
    /// Znak wybranego profilu; pusty, gdy profilu nie wybrano z listy.
    #[serde(default)]
    pub cloudlog_station_callsign: String,

    // Klucz uwierzytelniający i stan dla wbudowanego serwera REST API (menu Narzędzia -> REST API).
    // Generowany losowo przy pierwszym włączeniu serwera; wymagany w nagłówku X-Api-Key.
    #[serde(skip_serializing)]
    pub rest_api_key: String,
    #[serde(default)]
    pub rest_api_enabled: bool,

    // Konfiguracja HRDLog.net
    pub hrdlog_username: String,
    #[serde(skip_serializing)]
    pub hrdlog_upload_code: String,

    // Konfiguracja HamQTH
    pub hamqth_username: String,
    #[serde(skip_serializing)]
    pub hamqth_password: String,

    // Agregacja callbook: kolejność źródeł i cache offline
    #[serde(default = "crate::core::callbook::default_callbook_priority")]
    pub callbook_priority: Vec<crate::core::callbook::CallbookSource>,
    #[serde(default = "default_callbook_cache_enabled")]
    pub callbook_cache_enabled: bool,
    #[serde(default = "default_callbook_cache_ttl_days")]
    pub callbook_cache_ttl_days: u32,

    // Wake-on-LAN
    pub wol_mac: String,
    pub wol_ip: String,
    pub wol_port: u16,

    // Interfejs & Język
    pub current_language: String,
    pub compact_hud_mode: bool,
    #[serde(default = "default_font_scale")]
    pub font_scale: f32,
    #[serde(default = "default_font_family")]
    pub font_family: String,

    // Jednostka odległości używana w całym interfejsie: "km", "mi" lub "nmi"
    #[serde(default = "default_distance_unit")]
    pub distance_unit: String,

    // Mini HUD — preferencje okna operacyjnego
    #[serde(default)]
    pub hud_always_on_top: bool,
    #[serde(default)]
    pub hud_saved_pos: Option<[f32; 2]>,
    #[serde(default)]
    pub hud_saved_size: Option<[f32; 2]>,
    #[serde(default)]
    pub hud_operating_bar: bool,

    // Geometria okna głównego (pozycja/rozmiar/maksymalizacja) — zapisywana
    // przy zamknięciu i przywracana przy starcie (obsługa multi-monitor).
    #[serde(default)]
    pub main_window_pos: Option<[f32; 2]>,
    #[serde(default)]
    pub main_window_size: Option<[f32; 2]>,
    #[serde(default)]
    pub main_window_maximized: bool,

    // Live Auto-Upload
    pub live_auto_upload_clublog: bool,
    pub live_auto_upload_qrz: bool,
    #[serde(default)]
    pub live_auto_upload_lotw: bool,
    #[serde(default)]
    pub live_auto_upload_eqsl: bool,
    #[serde(default)]
    pub live_auto_upload_hamqth: bool,
    #[serde(default)]
    pub live_auto_upload_hrdlog: bool,
    #[serde(default)]
    pub live_auto_upload_cloudlog: bool,
    /// Ile minut zbierać QSO do jednej paczki LoTW.
    #[serde(default = "default_lotw_collect_minutes")]
    pub lotw_collect_minutes: u32,
    /// Dzienniki i serwisy (`dziennik/serwis`), dla których operator zdecydował, co zrobić z QSO
    /// sprzed pierwszej wysyłki.
    #[serde(default)]
    pub upload_history_decided: Vec<String>,
    /// Pobieranie nowych potwierdzeń przy starcie, najwyżej raz na dobę.
    #[serde(default)]
    pub lotw_fetch_daily: bool,
    #[serde(default)]
    pub eqsl_fetch_daily: bool,
    /// Raport LoTW razem z danymi stacji, do uzupełnienia pustych pól.
    #[serde(default)]
    pub lotw_fetch_detail: bool,

    // DX Cluster Telnet
    pub cluster_host: String,
    pub cluster_port: u16,
    pub cluster_callsign: String,
    pub cluster_auto_connect: bool,
    pub cluster_filter_current_band: bool,
    pub cluster_hide_ft8: bool,
    pub cluster_hide_skimmers: bool,
    #[serde(default)]
    pub custom_clusters: Vec<CustomClusterServer>,
    #[serde(default)]
    pub quick_access: QuickAccessConfig,
    /// Operator przy stacji (`OPON`), wpisywany do pola `OPERATOR` nowych QSO; pusty = operator
    /// stacji.
    #[serde(default)]
    pub operator_on_duty: String,
    /// Pliki Call History: identyfikator zawodów → nazwa kopii w katalogu danych programu.
    #[serde(default)]
    pub call_history_files: std::collections::BTreeMap<String, String>,

    // Konfiguracja kafelków i okien widoku
    pub panel_vfo: ViewPanelConfig,
    pub panel_qso: ViewPanelConfig,
    pub panel_log: ViewPanelConfig,
    pub panel_cluster: ViewPanelConfig,
    pub panel_bandmap: ViewPanelConfig,
    pub panel_solar: ViewPanelConfig,
    pub panel_satellites: ViewPanelConfig,
    pub panel_world_map: ViewPanelConfig,
    pub panel_waterfall: ViewPanelConfig,
    /// Okna modułów (kontest, WSJT-X, makra CW, statystyki, dyplomy, ewidencja sprzętu)
    /// według identyfikatora kafelka; brak wpisu oznacza moduł zamknięty, jako okno.
    #[serde(default)]
    pub module_panels: std::collections::BTreeMap<String, ViewPanelConfig>,

    /// Strony pulpitu; pusta lista to jeden pulpit bez paska stron.
    #[serde(default)]
    pub workspace_pages: Vec<WorkspacePage>,
    /// Strona, której układem jest bieżący pulpit.
    #[serde(default)]
    pub active_workspace_page: usize,
    /// Zablokowany układ: kafelków nie da się przeciągać, zamykać ani odpinać.
    #[serde(default)]
    pub workspace_locked: bool,

    /// Zserializowany układ dokowania paneli (egui_dock::DockState<String>).
    /// Zapisany jako surowy JSON, aby nie sprzęgać schematu konfiguracji
    /// z wewnętrzną reprezentacją egui_dock. `None` = brak zapisanego układu
    /// (zostanie zbudowany z kolumn `panel_*`).
    #[serde(default)]
    pub dock_layout: Option<serde_json::Value>,

    #[serde(default = "default_logbook_columns")]
    pub logbook_columns: Vec<LogColumn>,

    #[serde(default)]
    pub logbook_column_presets: Vec<ColumnPreset>,

    #[serde(default)]
    pub custom_contests: Vec<CustomContest>,

    #[serde(default)]
    pub backup: BackupSettings,

    #[serde(default)]
    pub ui_state: UiStateConfig,

    /// Dzienniki, których znak nie jest pewny (`v1.6.0`, [`crate::core::open_calls`]). `None`:
    /// konfigurację zapisała wersja, która tej listy nie znała.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_calls: Option<Vec<crate::core::open_calls::OpenCall>>,

    #[serde(default)]
    pub cw: CwConfig,

    /// Skróty klawiaturowe: tylko zmiany operatora względem wzoru (`v1.6.0`).
    #[serde(default)]
    pub shortcuts: crate::core::shortcuts::ShortcutPrefs,

    /// Ostatnio używane polecenia palety (`v1.6.0`).
    #[serde(default)]
    pub palette: PaletteSettings,

    /// Nazwane zestawy ustawień CAT i CW, które może wskazać profil układu (`v1.6.0`).
    #[serde(default)]
    pub station_sets: crate::core::profile_links::StationSets,

    /// Wyłączone wtyczki. Lista jest pusta w konfiguracji ze starszej wersji, więc działają
    /// wszystkie, jak dotąd.
    #[serde(default)]
    pub disabled_plugins: Vec<String>,
    /// Zgoda operatora na obracanie anteny przez wtyczki.
    #[serde(default)]
    pub plugins_may_rotate: bool,
    /// Zgoda operatora na zmianę pól wpisywanej łączności przez wtyczki.
    #[serde(default)]
    pub plugins_may_edit_qso: bool,

    #[serde(default)]
    pub wsjtx: crate::digital::wsjtx::WsjtxSettings,

    /// `v1.6.0` `4A`: lista stacji słyszanych przez WSJT-X / JTDX.
    #[serde(default)]
    pub callers: crate::digital::callers_view::CallerSettings,

    /// `v1.6.0` `4A`: okno JS8Call; nadawanie domyślnie wyłączone.
    #[serde(default)]
    pub js8: crate::digital::js8_settings::Js8Settings,

    #[serde(default)]
    pub cluster_spots: ClusterSpotSettings,

    /// Plan pasm użytkownika; `None` oznacza wbudowany plan IARU Region 1.
    #[serde(default)]
    pub bandplan: Option<crate::core::bandplan::BandPlan>,

    /// Własny akcent i gęstość interfejsu nakładane na wybrany motyw.
    #[serde(default)]
    pub theme_custom: ThemeCustomization,

    /// Kolory statusów spotów.
    #[serde(default)]
    pub spot_colors: SpotColors,

    /// Które zdarzenia dają dźwięk i komunikat.
    #[serde(default)]
    pub notifications: NotificationSettings,
    /// Widoczne pola referencji formularza QSO (`v1.6.0` `2C`).
    #[serde(default)]
    pub entry_fields: EntryFieldSettings,
    /// Kolumny eksportu CSV w kolejności w pliku ([`crate::core::csv_export::CsvColumn::id`]);
    /// pusta lista to zestaw domyślny.
    #[serde(default)]
    pub csv_columns: Vec<String>,
    /// Naprawa pliku przy wczytaniu, o której operator ma się dowiedzieć.
    #[serde(skip)]
    pub repair: Option<Box<super::config_repair::SettingsRepair>>,
    /// `v1.6.0` `3A`: źródła danych pobierane w tle.
    pub data_sources: DataSourceSettings,
    /// Widok mapy świata.
    #[serde(default)]
    pub world_map: WorldMapSettings,
    /// Porównanie anten i mocy.
    #[serde(default)]
    pub antenna_compare: AntennaCompareSettings,
    /// „Gdzie teraz zawołać?” w oknie asystenta.
    #[serde(default)]
    pub call_advice: CallAdviceSettings,

    /// Reguły i cisza alertów spotów.
    #[serde(default)]
    pub spot_alerts: crate::core::spot_alert::SpotAlertSettings,

    /// Widoczność i kolejność elementów paska stanu.
    #[serde(default)]
    pub status_bar: StatusBarConfig,

    /// Paski panoramy pasma (podgląd kilku pasm naraz); brak pola = jeden pasek „Auto”.
    #[serde(default)]
    pub bandmap: crate::core::bandmap_view::BandmapConfig,
}

impl std::fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppConfig")
            .field("schema_version", &self.schema_version)
            .field("secret_store_id", &self.secret_store_id)
            .field("is_configured", &self.is_configured)
            .field("station", &self.station)
            .field("equipment", &self.equipment)
            .field("dark_theme", &self.dark_theme)
            .field("theme_preset", &self.theme_preset)
            .field("cat_host", &self.cat_host)
            .field("cat_port", &self.cat_port)
            .field("cat_enabled", &self.cat_enabled)
            .field("cat_poll_rate_ms", &self.cat_poll_rate_ms)
            .field("cat_rig_model", &self.cat_rig_model)
            .field("cat_serial_port", &self.cat_serial_port)
            .field("cat_baud_rate", &self.cat_baud_rate)
            .field("cat_rig_id", &self.cat_rig_id)
            .field("cat_auto_start_rigctld", &self.cat_auto_start_rigctld)
            .field("cat_hamlib_source", &self.cat_hamlib_source)
            .field("cat_custom_rigctld_path", &self.cat_custom_rigctld_path)
            .field("station_profiles", &self.station_profiles)
            .field("active_profile_id", &self.active_profile_id)
            .field("cat_sharing_enabled", &self.cat_sharing_enabled)
            .field("cat_sharing_port", &self.cat_sharing_port)
            .field("rotor_host", &self.rotor_host)
            .field("rotor_port", &self.rotor_port)
            .field("cat_backend", &self.cat_backend)
            .field("tci_host", &self.tci_host)
            .field("tci_port", &self.tci_port)
            .field("cat_station", &self.cat_station)
            .field("kenwood_lan_logins", &self.kenwood_lan_logins)
            .field("fldigi_host", &self.fldigi_host)
            .field("fldigi_port", &self.fldigi_port)
            .field("fldigi", &self.fldigi)
            .field("js8call_enabled", &self.js8call_enabled)
            .field("js8call_host", &self.js8call_host)
            .field("js8call_port", &self.js8call_port)
            .field("n1mm_broadcast_enabled", &self.n1mm_broadcast_enabled)
            .field("n1mm_broadcast_host", &self.n1mm_broadcast_host)
            .field("n1mm_broadcast_port", &self.n1mm_broadcast_port)
            .field("voice_keyer_messages", &self.voice_keyer_messages)
            .field("workspace_profiles", &self.workspace_profiles)
            .field("plugins_enabled", &self.plugins_enabled)
            .field("plugins_dir", &self.plugins_dir)
            .field(
                "operator_assistant_enabled",
                &self.operator_assistant_enabled,
            )
            .field("propagation_history", &self.propagation_history)
            .field("lan_sync_port", &self.lan_sync_port)
            .field("lan_sync_server_ip", &self.lan_sync_server_ip)
            .field("lan_sync_secret", &"<redacted>")
            .field("lotw_tqsl_path", &self.lotw_tqsl_path)
            .field("lotw_station_name", &self.lotw_station_name)
            .field("lotw_username", &self.lotw_username)
            .field("lotw_password", &"<redacted>")
            .field("qrz_username", &self.qrz_username)
            .field("qrz_password", &"<redacted>")
            .field("qrz_api_key", &"<redacted>")
            .field("qrz_auto_lookup", &self.qrz_auto_lookup)
            .field("eqsl_username", &self.eqsl_username)
            .field("eqsl_password", &"<redacted>")
            .field("clublog_callsign", &self.clublog_callsign)
            .field("clublog_email", &self.clublog_email)
            .field("clublog_password", &"<redacted>")
            .field("clublog_api_key", &"<redacted>")
            .field("clublog_token", &"<redacted>")
            .field("clublog_account_callsign", &self.clublog_account_callsign)
            .field("cloudlog_url", &self.cloudlog_url)
            .field("cloudlog_api_key", &"<redacted>")
            .field("cloudlog_station_id", &self.cloudlog_station_id)
            .field("cloudlog_is_wavelog", &self.cloudlog_is_wavelog)
            .field("cloudlog_station_callsign", &self.cloudlog_station_callsign)
            .field("rest_api_key", &"<redacted>")
            .field("rest_api_enabled", &self.rest_api_enabled)
            .field("hrdlog_username", &self.hrdlog_username)
            .field("hrdlog_upload_code", &"<redacted>")
            .field("hamqth_username", &self.hamqth_username)
            .field("hamqth_password", &"<redacted>")
            .field("callbook_priority", &self.callbook_priority)
            .field("callbook_cache_enabled", &self.callbook_cache_enabled)
            .field("callbook_cache_ttl_days", &self.callbook_cache_ttl_days)
            .field("wol_mac", &self.wol_mac)
            .field("wol_ip", &self.wol_ip)
            .field("wol_port", &self.wol_port)
            .field("current_language", &self.current_language)
            .field("compact_hud_mode", &self.compact_hud_mode)
            .field("font_scale", &self.font_scale)
            .field("font_family", &self.font_family)
            .field("distance_unit", &self.distance_unit)
            .field("hud_always_on_top", &self.hud_always_on_top)
            .field("hud_saved_pos", &self.hud_saved_pos)
            .field("hud_saved_size", &self.hud_saved_size)
            .field("hud_operating_bar", &self.hud_operating_bar)
            .field("main_window_pos", &self.main_window_pos)
            .field("main_window_size", &self.main_window_size)
            .field("main_window_maximized", &self.main_window_maximized)
            .field("live_auto_upload_clublog", &self.live_auto_upload_clublog)
            .field("live_auto_upload_qrz", &self.live_auto_upload_qrz)
            .field("live_auto_upload_lotw", &self.live_auto_upload_lotw)
            .field("live_auto_upload_eqsl", &self.live_auto_upload_eqsl)
            .field("live_auto_upload_hamqth", &self.live_auto_upload_hamqth)
            .field("live_auto_upload_hrdlog", &self.live_auto_upload_hrdlog)
            .field("live_auto_upload_cloudlog", &self.live_auto_upload_cloudlog)
            .field("lotw_collect_minutes", &self.lotw_collect_minutes)
            .field("upload_history_decided", &self.upload_history_decided)
            .field("lotw_fetch_daily", &self.lotw_fetch_daily)
            .field("eqsl_fetch_daily", &self.eqsl_fetch_daily)
            .field("lotw_fetch_detail", &self.lotw_fetch_detail)
            .field("cluster_host", &self.cluster_host)
            .field("cluster_port", &self.cluster_port)
            .field("cluster_callsign", &self.cluster_callsign)
            .field("cluster_auto_connect", &self.cluster_auto_connect)
            .field(
                "cluster_filter_current_band",
                &self.cluster_filter_current_band,
            )
            .field("cluster_hide_ft8", &self.cluster_hide_ft8)
            .field("cluster_hide_skimmers", &self.cluster_hide_skimmers)
            .field("custom_clusters", &self.custom_clusters)
            .field("quick_access", &self.quick_access)
            .field("operator_on_duty", &self.operator_on_duty)
            .field("call_history_files", &self.call_history_files)
            .field("panel_vfo", &self.panel_vfo)
            .field("panel_qso", &self.panel_qso)
            .field("panel_log", &self.panel_log)
            .field("panel_cluster", &self.panel_cluster)
            .field("panel_bandmap", &self.panel_bandmap)
            .field("panel_solar", &self.panel_solar)
            .field("panel_satellites", &self.panel_satellites)
            .field("panel_world_map", &self.panel_world_map)
            .field("panel_waterfall", &self.panel_waterfall)
            .field("module_panels", &self.module_panels)
            .field("workspace_pages", &self.workspace_pages.len())
            .field("active_workspace_page", &self.active_workspace_page)
            .field("workspace_locked", &self.workspace_locked)
            .field("dock_layout", &self.dock_layout)
            .field("logbook_columns", &self.logbook_columns)
            .field("logbook_column_presets", &self.logbook_column_presets)
            .field("custom_contests", &self.custom_contests)
            .field("backup", &self.backup)
            .field("ui_state", &self.ui_state)
            .field("cw", &self.cw)
            .field("shortcuts", &self.shortcuts)
            .field("palette", &self.palette)
            .field("station_sets", &self.station_sets)
            .field("disabled_plugins", &self.disabled_plugins)
            .field("plugins_may_rotate", &self.plugins_may_rotate)
            .field("plugins_may_edit_qso", &self.plugins_may_edit_qso)
            .field("wsjtx", &self.wsjtx)
            .field("js8", &self.js8)
            .field("callers", &self.callers)
            .field("cluster_spots", &self.cluster_spots)
            .field("bandplan", &self.bandplan.is_some())
            .field("theme_custom", &self.theme_custom)
            .field("spot_colors", &self.spot_colors)
            .field("notifications", &self.notifications)
            .field("entry_fields", &self.entry_fields)
            .field("csv_columns", &self.csv_columns)
            .field("repair", &self.repair)
            .field("data_sources", &self.data_sources)
            .field("world_map", &self.world_map)
            .field("antenna_compare", &self.antenna_compare)
            .field("call_advice", &self.call_advice)
            .field("spot_alerts", &self.spot_alerts)
            .field("status_bar", &self.status_bar)
            .field("bandmap", &self.bandmap)
            .field("open_calls", &self.open_calls)
            .finish()
    }
}

/// Osobne przełączniki dźwięków i komunikatów o zdarzeniach (`v1.6.0` #1, `1D`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    /// Alerty spotów (dzwonek w panelu klastra).
    pub spot_alerts: bool,
    /// Dźwięk po zapisie QSO.
    pub qso_saved_sound: bool,
    /// Dźwięk i komunikat o otwarciu pasma.
    pub band_opening: bool,
    /// `v1.6.0` `3A`: komunikat o burzy geomagnetycznej (od G1) i zaniku radiowym (od R1).
    pub space_weather: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            spot_alerts: true,
            qso_saved_sound: true,
            band_opening: true,
            space_weather: true,
        }
    }
}

/// Pola referencji pokazywane w formularzu QSO; domyślnie wszystkie. Ukryte pole z wartością
/// i tak jest widoczne.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EntryFieldSettings {
    pub pota: bool,
    pub wwff: bool,
    pub sota: bool,
    pub iota: bool,
    pub state: bool,
    pub pga: bool,
    pub my_pota: bool,
    pub my_wwff: bool,
    pub my_sota: bool,
    pub rda: FieldVisibility,
    pub dok: FieldVisibility,
    /// Nazwa i numer innego programu dyplomowego (`SIG`, `SIG_INFO`).
    pub programme: bool,
}

/// Kiedy formularz pokazuje pole, które ma sens tylko dla stacji z niektórych krajów.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldVisibility {
    Always,
    Never,
    /// Gdy stacja jest z takiego kraju; także wartość nieznana w tej wersji programu.
    #[default]
    #[serde(other)]
    Auto,
}

impl FieldVisibility {
    #[must_use]
    pub const fn shows(self, station_fits: bool) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => station_fits,
        }
    }
}

impl Default for EntryFieldSettings {
    fn default() -> Self {
        Self {
            pota: true,
            wwff: true,
            sota: true,
            iota: true,
            state: true,
            pga: true,
            my_pota: true,
            my_wwff: true,
            my_sota: true,
            rda: FieldVisibility::Auto,
            dok: FieldVisibility::Auto,
            programme: true,
        }
    }
}

/// Widok mapy świata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapKind {
    /// Od stacji operatora: kierunek i odległość bez zniekształceń.
    Azimuthal,
    /// Mapa prostokątna; także widok nieznany w tej wersji programu.
    #[default]
    #[serde(other)]
    World,
}

/// Praca w tle z FLDigi; domyślnie wyłączona.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FldigiSettings {
    /// Odczyt stanu przez XML-RPC.
    pub read: bool,
    /// Zapis QSO, które operator zapisał w FLDigi.
    pub log: bool,
    /// Port UDP, na który FLDigi wysyła zapisane QSO.
    pub log_port: u16,
}

impl Default for FldigiSettings {
    fn default() -> Self {
        Self {
            read: false,
            log: false,
            // Wartość domyślna w FLDigi.
            log_port: 9876,
        }
    }
}

/// Warstwa kwadratów lokatora na mapie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SquareLayer {
    /// Kwadraty słyszane teraz.
    Heard,
    /// Kwadraty zrobione i potwierdzone na paśmie, a słyszane i niezrobione z osobnym znakiem.
    Worked,
    /// Wyłączona; także warstwa nieznana w tej wersji programu.
    #[default]
    #[serde(other)]
    Off,
}

/// Stan nadawania do porównania: antena i dopisek (np. moc).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TxState {
    /// Trafia do `MY_ANTENNA`, gdy operator to włączy.
    pub antenna: String,
    pub note: String,
}

impl TxState {
    #[must_use]
    pub fn name(&self) -> String {
        let name = format!("{} {}", self.antenna.trim(), self.note.trim());
        name.trim().to_string()
    }
}

/// Porównanie anten: stany operatora i wpisywanie `MY_ANTENNA`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AntennaCompareSettings {
    pub states: Vec<TxState>,
    /// Najwięcej minut między zgłoszeniami pary.
    pub pair_minutes: u16,
    pub write_my_antenna: bool,
}

impl Default for AntennaCompareSettings {
    fn default() -> Self {
        Self {
            states: Vec::new(),
            pair_minutes: crate::core::antenna_compare::PAIR_MINUTES,
            write_my_antenna: false,
        }
    }
}

/// Lista „Gdzie teraz zawołać?”: wiek spotów oraz pasma i emisje, na których stacja nie nadaje.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CallAdviceSettings {
    pub spot_minutes: u16,
    pub excluded_bands: Vec<String>,
    /// Klasy emisji z [`Self::MODE_IDS`].
    pub excluded_modes: Vec<String>,
}

impl CallAdviceSettings {
    /// Nazwy klas emisji w kolejności [`crate::core::awards::views::mode_class`].
    pub const MODE_IDS: [&'static str; 3] = ["cw", "phone", "digital"];

    /// Czy stacja nadaje na tym paśmie i tą klasą emisji; nieznana emisja nie odpada.
    #[must_use]
    pub fn allows(&self, band: &str, class: Option<usize>) -> bool {
        let mode = class.and_then(|class| Self::MODE_IDS.get(class));
        !self.excluded_bands.iter().any(|excluded| excluded == band)
            && !mode.is_some_and(|mode| self.excluded_modes.iter().any(|excluded| excluded == mode))
    }
}

impl Default for CallAdviceSettings {
    fn default() -> Self {
        Self {
            spot_minutes: crate::core::call_advice::SPOT_MINUTES,
            excluded_bands: Vec::new(),
            excluded_modes: Vec::new(),
        }
    }
}

/// Mapa świata: widok i szerokość wiązki anteny.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct WorldMapSettings {
    pub view: MapKind,
    pub beamwidth_deg: f32,
    /// Warstwa „Kto mnie słyszy”.
    pub heard: bool,
    /// Kwadraty lokatora z WSJT-X / JTDX i z dziennika.
    pub squares: SquareLayer,
    /// Z ilu ostatnich minut są słyszane kwadraty; `0` od startu programu.
    pub squares_minutes: u32,
    /// Pasmo warstwy kwadratów; puste to pasmo wpisu.
    pub squares_band: String,
}

impl WorldMapSettings {
    /// Dozwolone szerokości wiązki w stopniach.
    pub const BEAM_WIDTHS: std::ops::RangeInclusive<f32> = 5.0..=180.0;
    const BEAM_WIDTH: f32 = 50.0;
    /// Okna czasu słyszanych kwadratów w minutach; `0` od startu programu.
    pub const SQUARES_MINUTES: [u32; 3] = [15, 60, 0];

    /// Szerokość wiązki do rysowania, także gdy plik ustawień ma liczbę spoza zakresu.
    #[must_use]
    pub fn beam_width(&self) -> f32 {
        if !self.beamwidth_deg.is_finite() {
            return Self::BEAM_WIDTH;
        }
        let (least, most) = (*Self::BEAM_WIDTHS.start(), *Self::BEAM_WIDTHS.end());
        self.beamwidth_deg.clamp(least, most)
    }
}

impl Default for WorldMapSettings {
    fn default() -> Self {
        Self {
            view: MapKind::World,
            beamwidth_deg: Self::BEAM_WIDTH,
            heard: false,
            squares: SquareLayer::Off,
            squares_minutes: 60,
            squares_band: String::new(),
        }
    }
}

/// Źródła danych pobierane w tle (`v1.6.0` #3, `3A`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct DataSourceSettings {
    /// Pogoda kosmiczna z NOAA SWPC: publiczne pliki, bez danych operatora w zapytaniu.
    pub noaa: bool,
    /// Pytanie PSK Reporter o to, kto słyszy stację: w zapytaniu jest znak operatora, więc
    /// domyślnie wyłączone.
    pub psk_reception: bool,
    /// Zgłaszanie własnych QSO do PSK Reporter.
    pub psk_send: PskSendSettings,
}

/// Zgoda na wysyłanie QSO do PSK Reporter; bez niej nic nie wychodzi.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PskSendSettings {
    pub enabled: bool,
    /// Lokator stacji z sześcioma znakami zamiast czterech.
    pub fine_locator: bool,
    /// FM osobno: większość łączności idzie przez przemiennik, a wtedy słychać przemiennik.
    pub fm: bool,
    /// RTTY i PSK osobno: te emisje może już zgłaszać program dekodujący.
    pub rtty: bool,
    pub psk: bool,
}

impl Default for DataSourceSettings {
    fn default() -> Self {
        Self {
            noaa: true,
            psk_reception: false,
            psk_send: PskSendSettings::default(),
        }
    }
}

/// Spoty klastra: jak długo je trzymać i co robi kliknięcie spotu.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClusterSpotSettings {
    /// Spot starszy niż tyle minut (od ostatniego zgłoszenia) znika z listy.
    pub max_age_minutes: u32,
    /// Najwięcej spotów na liście (najnowsze zostają).
    pub max_spots: usize,
    /// Kliknięcie spotu ustawia emisję z komentarza albo planu pasma.
    pub tune_sets_mode: bool,
    /// Kliknięcie spotu ustawia split z komentarza (`UP 2`, `QSX 14025`).
    pub tune_sets_split: bool,
    /// Kliknięcie spotu obraca antenę na stację (wymaga rotctld).
    pub rotor_follows_spot: bool,
    /// Spoty z bieżącego pasma trafiają na panoramę odbiornika SDR (TCI, FlexRadio).
    pub show_on_sdr: bool,
    /// F-08: spoty aktywacji POTA z publicznego API (domyślnie wyłączone).
    pub pota_spots: bool,
    /// F-08: spoty aktywacji SOTA z SOTAwatch (domyślnie wyłączone).
    pub sota_spots: bool,
    /// `v1.6.0` `3A`: spoty i zapowiedzi aktywacji WWFF (domyślnie wyłączone).
    pub wwff_spots: bool,
    /// F-08: odstęp odpytywania API spotów w sekundach, najmniej 60.
    pub award_poll_secs: u32,
    /// `v1.6.0` `1A.1`: dekody CQ z WSJT-X / JTDX na liście spotów klastra i na panoramie
    /// pasma (domyślnie wyłączone, także dla starych konfiguracji bez tego pola).
    pub wsjtx_cq_spots: bool,
    /// `v1.6.0` `1B`: polecenie włączające spoty skimmerów RBN na węźle klastra (domyślnie
    /// wyłączone; spoty, które węzeł przysyła sam, są przyjmowane zawsze).
    pub rbn_skimmer_spots: bool,
    /// Oprogramowanie węzła, od którego zależy polecenie.
    pub rbn_node_software: crate::cluster::skimmer_node::SkimmerCommandStyle,
    /// `v1.6.0` `1C.2`: co liczy się jako „potrzebne” w ocenie spotów.
    pub need: crate::core::spot_need::NeedRules,
    /// `v1.6.0` `1C.3`: w trwającej sesji zawodów spoty pokazują status zawodów.
    pub contest_status: bool,
    /// Skok w zawodach także do stacji, które nie dają mnożnika.
    pub contest_jump_all: bool,
    /// `v1.6.0` `1D`: lista klastra i panorama pokazują tylko użytkowników LoTW.
    pub lotw_only: bool,
    /// `v1.6.0` `4A`: jak wyżej, tylko stacje z eQSL AG.
    pub eqsl_ag_only: bool,
}

impl Default for ClusterSpotSettings {
    fn default() -> Self {
        Self {
            max_age_minutes: 60,
            max_spots: 500,
            tune_sets_mode: true,
            tune_sets_split: true,
            rotor_follows_spot: false,
            show_on_sdr: false,
            pota_spots: false,
            sota_spots: false,
            wwff_spots: false,
            award_poll_secs: 120,
            wsjtx_cq_spots: false,
            rbn_skimmer_spots: false,
            rbn_node_software: crate::cluster::skimmer_node::SkimmerCommandStyle::Auto,
            need: crate::core::spot_need::NeedRules::default(),
            contest_status: true,
            contest_jump_all: false,
            lotw_only: false,
            eqsl_ag_only: false,
        }
    }
}

impl ClusterSpotSettings {
    pub const AGE_RANGE: std::ops::RangeInclusive<u32> = 5..=360;
    pub const AWARD_POLL_RANGE: std::ops::RangeInclusive<u32> =
        crate::cluster::award_spots::MIN_POLL_INTERVAL_SECS
            ..=crate::cluster::award_spots::MAX_POLL_INTERVAL_SECS;

    /// Ustawienia pobierania spotów POTA, SOTA i WWFF (F-08); odstęp nigdy poniżej minuty.
    pub fn award_spot_config(&self) -> crate::cluster::award_spots::AwardSpotConfig {
        crate::cluster::award_spots::AwardSpotConfig {
            pota: self.pota_spots,
            sota: self.sota_spots,
            wwff: self.wwff_spots,
            interval_secs: self.award_poll_secs.clamp(
                *Self::AWARD_POLL_RANGE.start(),
                *Self::AWARD_POLL_RANGE.end(),
            ),
        }
    }
    pub const COUNT_RANGE: std::ops::RangeInclusive<usize> = 50..=5000;

    /// Wiek spotu w sekundach po przycięciu do dozwolonego zakresu.
    pub fn max_age_secs(&self) -> i64 {
        let minutes = self
            .max_age_minutes
            .clamp(*Self::AGE_RANGE.start(), *Self::AGE_RANGE.end());
        i64::from(minutes) * 60
    }

    pub fn max_count(&self) -> usize {
        self.max_spots
            .clamp(*Self::COUNT_RANGE.start(), *Self::COUNT_RANGE.end())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct CustomContest {
    pub name: String,
    pub exchange_format: String,
    pub bands: Vec<String>,
    pub points_per_qso: u32,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuickAccessConfig {
    #[serde(default = "default_true_field")]
    pub show_journal: bool,
    #[serde(default = "default_true_field")]
    pub show_wsjtx: bool,
    #[serde(default = "default_true_field")]
    pub show_cluster_status: bool,
    #[serde(default = "default_true_field")]
    pub show_vfo: bool,
    #[serde(default = "default_true_field")]
    pub show_qso: bool,
    #[serde(default = "default_true_field")]
    pub show_log: bool,
    #[serde(default = "default_true_field")]
    pub show_cat: bool,
    #[serde(default = "default_true_field")]
    pub show_cluster: bool,
    #[serde(default = "default_true_field")]
    pub show_bandmap: bool,
    #[serde(default = "default_true_field")]
    pub show_solar: bool,
    #[serde(default = "default_true_field")]
    pub show_lotw: bool,
    #[serde(default = "default_true_field")]
    pub show_map: bool,
    #[serde(default = "default_true_field")]
    pub show_awards: bool,
    #[serde(default = "default_true_field")]
    pub show_cw: bool,
    #[serde(default = "default_true_field")]
    pub show_satellites: bool,
    #[serde(default = "default_true_field")]
    pub show_contest: bool,
    #[serde(default = "default_true_field")]
    pub show_equipment: bool,
    #[serde(default = "default_true_field")]
    pub show_eme: bool,
    #[serde(default = "default_true_field")]
    pub show_wol: bool,
    #[serde(default = "default_true_field")]
    pub show_theme: bool,
    /// Przełącznik blokady układu pulpitu na pasku (domyślnie ukryty).
    #[serde(default)]
    pub show_lock: bool,
    /// Kolejność elementów jako identyfikatory; pusta lista to kolejność domyślna.
    #[serde(default)]
    pub order: Vec<String>,
    /// Przyciski pokazują tylko ikonę, a nazwa jest w podpowiedzi.
    #[serde(default)]
    pub icons_only: bool,
}

fn default_true_field() -> bool {
    true
}

impl Default for QuickAccessConfig {
    fn default() -> Self {
        Self {
            show_journal: true,
            show_wsjtx: true,
            show_cluster_status: true,
            show_vfo: true,
            show_qso: true,
            show_log: true,
            show_cat: true,
            show_cluster: true,
            show_bandmap: true,
            show_solar: true,
            show_lotw: true,
            show_map: true,
            show_awards: true,
            show_cw: true,
            show_satellites: true,
            show_contest: true,
            show_equipment: true,
            show_eme: true,
            show_wol: true,
            show_theme: true,
            show_lock: false,
            order: Vec::new(),
            icons_only: false,
        }
    }
}

/// Element paska narzędzi. Kolejność [`ToolbarItem::ALL`] to kolejność domyślna.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolbarItem {
    Journal,
    Wsjtx,
    ClusterStatus,
    Vfo,
    Qso,
    Log,
    Cat,
    Cluster,
    Bandmap,
    Solar,
    Lotw,
    Map,
    Awards,
    Cw,
    Satellites,
    Contest,
    Equipment,
    Eme,
    Wol,
    Theme,
    Lock,
}

impl ToolbarItem {
    pub const ALL: [Self; 21] = [
        Self::Journal,
        Self::Wsjtx,
        Self::ClusterStatus,
        Self::Vfo,
        Self::Qso,
        Self::Log,
        Self::Cat,
        Self::Cluster,
        Self::Bandmap,
        Self::Solar,
        Self::Lotw,
        Self::Map,
        Self::Awards,
        Self::Cw,
        Self::Satellites,
        Self::Contest,
        Self::Equipment,
        Self::Eme,
        Self::Wol,
        Self::Theme,
        Self::Lock,
    ];

    /// Identyfikator zapisywany w konfiguracji.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Journal => "journal",
            Self::Wsjtx => "wsjtx",
            Self::ClusterStatus => "cluster_status",
            Self::Vfo => "vfo",
            Self::Qso => "qso",
            Self::Log => "log",
            Self::Cat => "cat",
            Self::Cluster => "cluster",
            Self::Bandmap => "bandmap",
            Self::Solar => "solar",
            Self::Lotw => "lotw",
            Self::Map => "map",
            Self::Awards => "awards",
            Self::Cw => "cw",
            Self::Satellites => "satellites",
            Self::Contest => "contest",
            Self::Equipment => "equipment",
            Self::Eme => "eme",
            Self::Wol => "wol",
            Self::Theme => "theme",
            Self::Lock => "lock",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.id() == id)
    }

    /// Wskaźniki stanu (dziennik, WSJT-X, klaster) pokazują tekst także w trybie ikon.
    pub const fn is_status(self) -> bool {
        matches!(self, Self::Journal | Self::Wsjtx | Self::ClusterStatus)
    }
}

impl QuickAccessConfig {
    pub fn is_visible(&self, item: ToolbarItem) -> bool {
        match item {
            ToolbarItem::Journal => self.show_journal,
            ToolbarItem::Wsjtx => self.show_wsjtx,
            ToolbarItem::ClusterStatus => self.show_cluster_status,
            ToolbarItem::Vfo => self.show_vfo,
            ToolbarItem::Qso => self.show_qso,
            ToolbarItem::Log => self.show_log,
            ToolbarItem::Cat => self.show_cat,
            ToolbarItem::Cluster => self.show_cluster,
            ToolbarItem::Bandmap => self.show_bandmap,
            ToolbarItem::Solar => self.show_solar,
            ToolbarItem::Lotw => self.show_lotw,
            ToolbarItem::Map => self.show_map,
            ToolbarItem::Awards => self.show_awards,
            ToolbarItem::Cw => self.show_cw,
            ToolbarItem::Satellites => self.show_satellites,
            ToolbarItem::Contest => self.show_contest,
            ToolbarItem::Equipment => self.show_equipment,
            ToolbarItem::Eme => self.show_eme,
            ToolbarItem::Wol => self.show_wol,
            ToolbarItem::Theme => self.show_theme,
            ToolbarItem::Lock => self.show_lock,
        }
    }

    pub fn visibility_mut(&mut self, item: ToolbarItem) -> &mut bool {
        match item {
            ToolbarItem::Journal => &mut self.show_journal,
            ToolbarItem::Wsjtx => &mut self.show_wsjtx,
            ToolbarItem::ClusterStatus => &mut self.show_cluster_status,
            ToolbarItem::Vfo => &mut self.show_vfo,
            ToolbarItem::Qso => &mut self.show_qso,
            ToolbarItem::Log => &mut self.show_log,
            ToolbarItem::Cat => &mut self.show_cat,
            ToolbarItem::Cluster => &mut self.show_cluster,
            ToolbarItem::Bandmap => &mut self.show_bandmap,
            ToolbarItem::Solar => &mut self.show_solar,
            ToolbarItem::Lotw => &mut self.show_lotw,
            ToolbarItem::Map => &mut self.show_map,
            ToolbarItem::Awards => &mut self.show_awards,
            ToolbarItem::Cw => &mut self.show_cw,
            ToolbarItem::Satellites => &mut self.show_satellites,
            ToolbarItem::Contest => &mut self.show_contest,
            ToolbarItem::Equipment => &mut self.show_equipment,
            ToolbarItem::Eme => &mut self.show_eme,
            ToolbarItem::Wol => &mut self.show_wol,
            ToolbarItem::Theme => &mut self.show_theme,
            ToolbarItem::Lock => &mut self.show_lock,
        }
    }

    /// Elementy w kolejności użytkownika; nieznane i powtórzone identyfikatory są
    /// pomijane, brakujące elementy dochodzą na końcu w kolejności domyślnej.
    pub fn ordered(&self) -> Vec<ToolbarItem> {
        let mut items: Vec<ToolbarItem> = Vec::with_capacity(ToolbarItem::ALL.len());
        for item in self.order.iter().filter_map(|id| ToolbarItem::from_id(id)) {
            if !items.contains(&item) {
                items.push(item);
            }
        }
        for item in ToolbarItem::ALL {
            if !items.contains(&item) {
                items.push(item);
            }
        }
        items
    }

    /// Przesuwa element o `step` pozycji (ujemnie: w lewo); na końcach nic nie robi.
    pub fn move_item(&mut self, item: ToolbarItem, step: isize) {
        let mut items = self.ordered();
        let Some(from) = items.iter().position(|i| *i == item) else {
            return;
        };
        let Some(to) = from.checked_add_signed(step).filter(|to| *to < items.len()) else {
            return;
        };
        let moved = items.remove(from);
        items.insert(to, moved);
        self.order = items.iter().map(|i| i.id().to_string()).collect();
    }

    /// Pasek z samymi wskaźnikami stanu, panelami VFO, QSO i dziennika oraz motywem.
    pub fn minimal() -> Self {
        let mut config = Self::default();
        for item in ToolbarItem::ALL {
            *config.visibility_mut(item) = matches!(
                item,
                ToolbarItem::Journal
                    | ToolbarItem::Wsjtx
                    | ToolbarItem::ClusterStatus
                    | ToolbarItem::Vfo
                    | ToolbarItem::Qso
                    | ToolbarItem::Log
                    | ToolbarItem::Theme
            );
        }
        config
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomClusterServer {
    pub name: String,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ViewPanelConfig {
    pub visible: bool,
    pub floating: bool,
    #[serde(default)]
    pub column: usize, // 0 = Lewa, 1 = Srodek, 2 = Prawa
    #[serde(default)]
    pub order: usize, // Kolejnosc pionowa w kolumnie (0, 1, 2...)
    /// Ostatnia zapisana pozycja okna pływającego [x, y]
    #[serde(default)]
    pub saved_pos: Option<[f32; 2]>,
    /// Ostatni zapisany rozmiar okna pływającego [szerokość, wysokość]
    #[serde(default)]
    pub saved_size: Option<[f32; 2]>,
}

impl ViewPanelConfig {
    /// Moduł przed pierwszym otwarciem: zamknięty, jako okno; zadokowany trafia do
    /// środkowej kolumny za dziennikiem.
    pub const MODULE_DEFAULT: Self = Self {
        visible: false,
        floating: true,
        column: 1,
        order: 10,
        saved_pos: None,
        saved_size: None,
    };
}

impl Default for ViewPanelConfig {
    fn default() -> Self {
        Self {
            visible: true,
            floating: false,
            column: 0,
            order: 0,
            saved_pos: None,
            saved_size: None,
        }
    }
}

/// Ostatnio używane polecenia palety, od najnowszego (`v1.6.0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaletteSettings {
    pub remember_recent: bool,
    pub recent: Vec<String>,
}

impl Default for PaletteSettings {
    fn default() -> Self {
        Self {
            remember_recent: true,
            recent: Vec::new(),
        }
    }
}

/// Zapisany profil układu operatorskiego (workspace) — zestaw widoczności,
/// pozycji i rozmiarów paneli głównego okna, motywu kolorystycznego oraz
/// powiązanych profili (CAT / CW) i wtyczek. Pozwala błyskawicznie przełączać
/// się między układami (Logowanie / Kontest / Cyfrowe / Cluster / Ekspedycja).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceProfile {
    /// Stabilny identyfikator (slug) — używany np. przy eksporcie/importie.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Opcjonalny opis przeznaczenia profilu (np. "DX na 20 m po pracy").
    #[serde(default)]
    pub description: String,
    pub panel_vfo: ViewPanelConfig,
    pub panel_qso: ViewPanelConfig,
    pub panel_log: ViewPanelConfig,
    pub panel_cluster: ViewPanelConfig,
    pub panel_solar: ViewPanelConfig,
    pub panel_bandmap: ViewPanelConfig,
    pub panel_satellites: ViewPanelConfig,
    pub panel_world_map: ViewPanelConfig,
    pub panel_waterfall: ViewPanelConfig,
    /// Okna modułów; profil bez wpisu zamyka moduł.
    #[serde(default)]
    pub module_panels: std::collections::BTreeMap<String, ViewPanelConfig>,
    /// Pasek narzędzi profilu; profil bez paska pozostawia bieżący.
    #[serde(default)]
    pub toolbar: Option<QuickAccessConfig>,
    #[serde(default)]
    pub theme_preset: Option<String>,
    /// Wtyczki, które profil zostawia włączone, gdy `switch_plugins`.
    #[serde(default)]
    pub enabled_plugins: Vec<String>,
    /// Profil włącza `enabled_plugins`, a pozostałe wtyczki wyłącza. Bez tego ich nie rusza.
    #[serde(default)]
    pub switch_plugins: bool,
    /// Wskazania pochodzą z pliku i operator ich jeszcze nie potwierdził.
    #[serde(default)]
    pub links_unconfirmed: bool,
    /// Nazwa zestawu ustawień CAT; bez niej radio się nie zmienia.
    #[serde(default)]
    pub cat_profile: Option<String>,
    /// Nazwa zestawu ustawień CW; bez niej klucz się nie zmienia.
    #[serde(default)]
    pub cw_profile: Option<String>,
    /// Filtr spotów DX Cluster do zastosowania razem z profilem.
    #[serde(default)]
    pub cluster_filter: Option<ClusterFilter>,
    /// Zserializowany układ dokowania (egui_dock::DockState<String>) — drzewo
    /// podziałów, kolejność kart, powierzchnie okien i ich geometria.
    /// `None` = odtwórz układ z pól `column`/`order` paneli.
    #[serde(default)]
    pub dock_layout: Option<serde_json::Value>,
}

impl WorkspaceProfile {
    /// Czy profil wskazuje cokolwiek poza układem okien.
    #[must_use]
    pub fn has_links(&self) -> bool {
        self.cat_profile.is_some() || self.cw_profile.is_some() || self.switch_plugins
    }

    /// Generuje brakujący identyfikator (slug) na podstawie nazwy.
    pub fn ensure_id(&mut self) {
        if self.id.trim().is_empty() {
            self.id = slugify(&self.name);
        }
    }
}

/// Strona pulpitu: nazwany układ kafelków przełączany jednym kliknięciem.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspacePage {
    pub name: String,
    pub layout: WorkspaceProfile,
}

/// Gęstość interfejsu: odstępy między elementami i wypełnienie przycisków.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiDensity {
    Compact,
    Comfortable,
    /// Wartość nieznana w tej wersji programu też oznacza gęstość zwykłą.
    #[default]
    #[serde(other)]
    Normal,
}

impl UiDensity {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Normal, Self::Comfortable];
}

/// Element paska stanu, który można ukryć. Częstotliwość i wskaźnik nadawania
/// są widoczne zawsze.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusItem {
    Message,
    Rst,
    Solar,
    Journal,
    Profile,
    Cat,
    Cluster,
    Utc,
    Version,
}

impl StatusItem {
    /// Lewa strona w kolejności domyślnej; kolejność można zmienić.
    pub const LEFT: [Self; 5] = [
        Self::Message,
        Self::Rst,
        Self::Solar,
        Self::Journal,
        Self::Profile,
    ];
    /// Prawa strona (wskaźniki); kolejność stała.
    pub const RIGHT: [Self; 4] = [Self::Cat, Self::Cluster, Self::Utc, Self::Version];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Rst => "rst",
            Self::Solar => "solar",
            Self::Journal => "journal",
            Self::Profile => "profile",
            Self::Cat => "cat",
            Self::Cluster => "cluster",
            Self::Utc => "utc",
            Self::Version => "version",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::LEFT
            .into_iter()
            .chain(Self::RIGHT)
            .find(|item| item.id() == id)
    }
}

/// Personalizacja paska stanu: ukryte elementy i kolejność lewej strony, zapisane jako
/// identyfikatory (nieznane identyfikatory są pomijane).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusBarConfig {
    pub hidden: Vec<String>,
    pub order: Vec<String>,
}

impl StatusBarConfig {
    pub fn is_visible(&self, item: StatusItem) -> bool {
        !self.hidden.iter().any(|id| id == item.id())
    }

    pub fn set_visible(&mut self, item: StatusItem, visible: bool) {
        self.hidden.retain(|id| id != item.id());
        if !visible {
            self.hidden.push(item.id().to_string());
        }
    }

    /// Lewa strona w kolejności użytkownika, brakujące elementy na końcu.
    pub fn left_ordered(&self) -> Vec<StatusItem> {
        let mut items: Vec<StatusItem> = Vec::with_capacity(StatusItem::LEFT.len());
        for item in self.order.iter().filter_map(|id| StatusItem::from_id(id)) {
            if StatusItem::LEFT.contains(&item) && !items.contains(&item) {
                items.push(item);
            }
        }
        for item in StatusItem::LEFT {
            if !items.contains(&item) {
                items.push(item);
            }
        }
        items
    }

    pub fn move_left_item(&mut self, item: StatusItem, step: isize) {
        let mut items = self.left_ordered();
        let Some(from) = items.iter().position(|i| *i == item) else {
            return;
        };
        let Some(to) = from.checked_add_signed(step).filter(|to| *to < items.len()) else {
            return;
        };
        let moved = items.remove(from);
        items.insert(to, moved);
        self.order = items.iter().map(|i| i.id().to_string()).collect();
    }
}

/// Personalizacja motywu nakładana na motyw wbudowany.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeCustomization {
    /// Własny kolor akcentu (sRGB); `None` to akcent motywu.
    pub accent_rgb: Option<[u8; 3]>,
    pub density: UiDensity,
}

/// Gotowy zestaw kolorów statusów spotów.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotColorSet {
    /// Paleta Okabe-Ito, rozróżnialna przy zaburzeniach widzenia barw.
    ColorBlind,
    /// Statusy zawodów w kolorach znanych z N1MM Logger+.
    N1mm,
    /// Kolory motywu; także zestaw nieznany w tej wersji programu.
    #[default]
    #[serde(other)]
    Theme,
}

impl SpotColorSet {
    pub const ALL: [Self; 3] = [Self::Theme, Self::ColorBlind, Self::N1mm];
}

/// Kolory statusów spotów (`v1.6.0` #1): zestaw i własne kolory pojedynczych statusów (nazwa
/// statusu → sRGB). Status bez wpisu ma kolor zestawu, a bez zestawu — motywu.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotColors {
    pub set: SpotColorSet,
    pub own: std::collections::BTreeMap<String, [u8; 3]>,
}

/// Opakowanie pliku eksportu/importu workspace (`*.spws`) z polem wersji
/// umożliwiającym przyszłe migracje schematu.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceFile {
    pub version: u32,
    pub workspace: WorkspaceProfile,
}

impl WorkspaceFile {
    pub const CURRENT_VERSION: u32 = 1;
}

/// Filtr spotów DX Cluster powiązany z profilem workspace.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ClusterFilter {
    /// Pasmo ("ALL" lub np. "20m").
    #[serde(default)]
    pub band: String,
    /// Tryb emisji ("ALL", "CW", "SSB", "FT8", ...).
    #[serde(default)]
    pub mode: String,
    /// Źródło spotów ("ALL", "HUMAN", "RBN").
    #[serde(default)]
    pub source: String,
    /// Tylko spoty POTA/SOTA.
    #[serde(default)]
    pub pota_sota_only: bool,
}

/// Prosty slug z nazwy (małe litery, `a-z0-9-`, bez polskich znaków).
fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_dash = false;
    for ch in name.chars() {
        let lowercased = ch.to_ascii_lowercase();
        let ok = if lowercased.is_ascii_alphanumeric() {
            lowercased
        } else if lowercased == ' ' || lowercased == '_' || lowercased == '-' {
            '-'
        } else {
            continue;
        };
        if ok == '-' {
            if !last_dash && !out.is_empty() {
                out.push('-');
                last_dash = true;
            }
        } else {
            out.push(ok);
            last_dash = false;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "workspace".to_string()
    } else {
        out
    }
}

/// Pomocniczy konstruktor panelu o podanych cechach.
fn panel(visible: bool, floating: bool, column: usize, order: usize) -> ViewPanelConfig {
    ViewPanelConfig {
        visible,
        floating,
        column,
        order,
        saved_pos: None,
        saved_size: None,
    }
}

/// Wbudowane presety układu operatorskiego (nie są zapisywane do konfiguracji).
/// Pokrywają typowe scenariusze pracy: codzienny DX, zawody, tryby cyfrowe,
/// aktywacje terenowe (POTA/SOTA) oraz pracę przez satelity i EME.
pub fn workspace_profile_presets() -> Vec<WorkspaceProfile> {
    vec![
        // Codzienny DX / logowanie
        wp(
            "normal-dx",
            "Normalny DX",
            "Codzienne logowanie: VFO, formularz QSO, dziennik, cluster, bandmapa i warunki solarne.",
            Some("operator_dark"),
            panel(true, false, 0, 0),
            panel(true, false, 0, 1),
            panel(true, false, 1, 0),
            panel(true, false, 1, 1),
            panel(true, false, 2, 0),
            panel(true, false, 2, 1),
            panel(false, false, 2, 2),
            panel(false, false, 2, 3),
            panel(false, false, 2, 4),
        ),
        // Zawody (kontest)
        wp(
            "contest",
            "Kontest",
            "Układ zawodniczy: VFO, QSO, log i bandmapa + motyw wysokiego kontrastu do pracy nocnej.",
            Some("high_contrast"),
            panel(true, false, 0, 0),
            panel(true, false, 0, 1),
            panel(true, false, 1, 0),
            panel(true, false, 2, 0),
            panel(true, false, 2, 1),
            panel(false, false, 2, 2),
            panel(false, false, 2, 3),
            panel(false, false, 2, 4),
            panel(false, false, 2, 5),
        ),
        // Tryby cyfrowe (FT8 / WSJT-X)
        wp(
            "ft8",
            "Cyfrowe (FT8/WSJT-X)",
            "Praca słabymi sygnałami: VFO, QSO, log, cluster, bandmapa i warunki solarne.",
            Some("operator_dark"),
            panel(true, false, 0, 0),
            panel(true, false, 0, 1),
            panel(true, false, 1, 0),
            panel(true, false, 2, 0),
            panel(true, false, 2, 1),
            panel(true, false, 2, 2),
            panel(false, false, 2, 3),
            panel(false, false, 2, 4),
            panel(false, false, 2, 5),
        ),
        // POTA (Parks on the Air)
        wp(
            "pota",
            "POTA",
            "Aktywacja parku: QSO, log, mapa i warunki solarne; jasny motyw do pracy w terenie.",
            Some("daylight"),
            panel(true, false, 0, 0),
            panel(true, false, 0, 1),
            panel(true, false, 1, 0),
            panel(false, false, 1, 1),
            panel(false, false, 2, 0),
            panel(true, false, 2, 0),
            panel(false, false, 2, 1),
            panel(true, false, 1, 2),
            panel(false, false, 2, 3),
        ),
        // SOTA (Summits on the Air)
        wp(
            "sota",
            "SOTA",
            "Aktywacja szczytu: QSO, log, mapa i warunki solarne; jasny motyw do pracy w terenie.",
            Some("daylight"),
            panel(true, false, 0, 0),
            panel(true, false, 0, 1),
            panel(true, false, 1, 0),
            panel(false, false, 1, 1),
            panel(false, false, 2, 0),
            panel(true, false, 2, 0),
            panel(false, false, 2, 1),
            panel(true, false, 1, 2),
            panel(false, false, 2, 3),
        ),
        // Satelity
        wp(
            "satellite",
            "Satelity",
            "Łączności przez satelity: VFO (doppler), QSO, log i tracker satelitarny.",
            Some("operator_dark"),
            panel(true, false, 0, 0),
            panel(true, false, 0, 1),
            panel(true, false, 1, 0),
            panel(false, false, 1, 1),
            panel(false, false, 2, 0),
            panel(false, false, 2, 1),
            panel(true, false, 2, 0),
            panel(false, false, 2, 2),
            panel(false, false, 2, 3),
        ),
        // EME (Moonbounce)
        wp(
            "eme",
            "EME (Księżyc)",
            "Łączności księżycowe: VFO, QSO, log i warunki solarne (położenie Księżyca w oknie astronomii).",
            Some("operator_dark"),
            panel(true, false, 0, 0),
            panel(true, false, 0, 1),
            panel(true, false, 1, 0),
            panel(false, false, 1, 1),
            panel(false, false, 2, 0),
            panel(true, false, 2, 0),
            panel(false, false, 2, 1),
            panel(false, false, 2, 2),
            panel(false, false, 2, 3),
        ),
    ]
}

/// Buduje pojedynczy preset układu z podanymi parametrami paneli.
#[allow(clippy::too_many_arguments)]
fn wp(
    id: &str,
    name: &str,
    description: &str,
    theme: Option<&str>,
    vfo: ViewPanelConfig,
    qso: ViewPanelConfig,
    log: ViewPanelConfig,
    cluster: ViewPanelConfig,
    bandmap: ViewPanelConfig,
    solar: ViewPanelConfig,
    satellites: ViewPanelConfig,
    world_map: ViewPanelConfig,
    waterfall: ViewPanelConfig,
) -> WorkspaceProfile {
    WorkspaceProfile {
        id: id.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        panel_vfo: vfo,
        panel_qso: qso,
        panel_log: log,
        panel_cluster: cluster,
        panel_solar: solar,
        panel_bandmap: bandmap,
        panel_satellites: satellites,
        panel_world_map: world_map,
        panel_waterfall: waterfall,
        module_panels: std::collections::BTreeMap::new(),
        toolbar: None,
        theme_preset: theme.map(std::string::ToString::to_string),
        enabled_plugins: Vec::new(),
        switch_plugins: false,
        links_unconfirmed: false,
        cat_profile: None,
        cw_profile: None,
        cluster_filter: None,
        dock_layout: None,
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            secret_store_id: String::new(),
            is_configured: false,
            station: StationProfile::default(),
            equipment: Vec::new(),
            dark_theme: true,
            theme_preset: default_theme_preset(),
            cat_host: "127.0.0.1".to_string(),
            cat_port: 4532,
            cat_enabled: false,
            cat_poll_rate_ms: 200,
            cat_rig_model: String::new(),
            cat_serial_port: String::new(),
            cat_baud_rate: 19200,
            cat_rig_id: 1,
            cat_auto_start_rigctld: false,
            cat_hamlib_source: "bundled".to_string(),
            cat_custom_rigctld_path: String::new(),

            station_profiles: Vec::new(),
            active_profile_id: "default".to_string(),
            cat_sharing_enabled: false,
            cat_sharing_port: 4534,

            rotor_host: "127.0.0.1".to_string(),
            rotor_port: 4533,

            cat_backend: "hamlib".to_string(),
            tci_host: "127.0.0.1".to_string(),
            tci_port: 40001,
            cat_station: None,
            kenwood_lan_logins: crate::core::cat_config::KnsLogins::new(),

            fldigi_host: "127.0.0.1".to_string(),
            fldigi_port: 7362,
            fldigi: FldigiSettings::default(),

            js8call_enabled: false,
            js8call_host: default_js8call_host(),
            js8call_port: default_js8call_port(),

            n1mm_broadcast_enabled: false,
            n1mm_broadcast_host: "127.0.0.1".to_string(),
            n1mm_broadcast_port: 12060,

            voice_keyer_messages: default_voice_keyer_messages(),

            workspace_profiles: Vec::new(),

            lan_sync_port: 7373,
            lan_sync_server_ip: String::new(),
            lan_sync_secret: String::new(),

            lotw_tqsl_path: "C:\\Program Files (x86)\\Trusted QSL\\tqsl.exe".to_string(),
            lotw_station_name: String::new(),
            lotw_username: String::new(),
            lotw_password: String::new(),

            qrz_username: String::new(),
            qrz_password: String::new(),
            qrz_api_key: String::new(),
            qrz_auto_lookup: true,

            eqsl_username: String::new(),
            eqsl_password: String::new(),

            clublog_callsign: String::new(),
            clublog_email: String::new(),
            clublog_password: String::new(),
            clublog_api_key: String::new(),
            clublog_token: String::new(),
            clublog_account_callsign: String::new(),

            cloudlog_url: String::new(),
            cloudlog_api_key: String::new(),
            cloudlog_station_id: default_cloudlog_station_id(),
            cloudlog_is_wavelog: false,
            cloudlog_station_callsign: String::new(),
            rest_api_key: String::new(),
            rest_api_enabled: false,
            hrdlog_username: String::new(),
            hrdlog_upload_code: String::new(),
            hamqth_username: String::new(),
            hamqth_password: String::new(),

            callbook_priority: crate::core::callbook::default_callbook_priority(),
            callbook_cache_enabled: true,
            callbook_cache_ttl_days: 30,

            wol_mac: String::new(),
            wol_ip: "255.255.255.255".to_string(),
            wol_port: 9,

            current_language: "pl".to_string(),
            compact_hud_mode: false,
            font_scale: 1.0,
            font_family: String::new(),
            distance_unit: "km".to_string(),
            hud_always_on_top: false,
            hud_saved_pos: None,
            hud_saved_size: None,
            hud_operating_bar: false,
            main_window_pos: None,
            main_window_size: None,
            main_window_maximized: false,

            live_auto_upload_clublog: false,
            live_auto_upload_qrz: false,
            live_auto_upload_lotw: false,
            live_auto_upload_eqsl: false,
            live_auto_upload_hamqth: false,
            live_auto_upload_hrdlog: false,
            live_auto_upload_cloudlog: false,
            lotw_collect_minutes: default_lotw_collect_minutes(),
            upload_history_decided: Vec::new(),
            lotw_fetch_daily: false,
            eqsl_fetch_daily: false,
            lotw_fetch_detail: false,

            cluster_host: "dxcluster.pl".to_string(),
            cluster_port: 8000,
            cluster_callsign: String::new(),
            cluster_auto_connect: false,
            cluster_filter_current_band: false,
            cluster_hide_ft8: false,
            cluster_hide_skimmers: false,
            custom_clusters: Vec::new(),
            quick_access: QuickAccessConfig::default(),
            operator_on_duty: String::new(),
            call_history_files: std::collections::BTreeMap::new(),

            // Kolumna 0 (lewa): VFO nad formularzem QSO — oba widoczne jednocześnie
            panel_vfo: ViewPanelConfig {
                visible: true,
                floating: false,
                column: 0,
                order: 0,
                saved_pos: None,
                saved_size: None,
            },
            panel_qso: ViewPanelConfig {
                visible: true,
                floating: false,
                column: 0,
                order: 1,
                saved_pos: None,
                saved_size: None,
            },

            // Kolumna 1 (środkowa, najszersza): Logbook we własnym liściu
            panel_log: ViewPanelConfig {
                visible: true,
                floating: false,
                column: 1,
                order: 0,
                saved_pos: None,
                saved_size: None,
            },

            // Kolumna 2 (prawa): Klaster nad zakładkami narzędzi (Bandmapa, Solar, ...)
            panel_cluster: ViewPanelConfig {
                visible: true,
                floating: false,
                column: 2,
                order: 0,
                saved_pos: None,
                saved_size: None,
            },
            panel_bandmap: ViewPanelConfig {
                visible: true,
                floating: false,
                column: 2,
                order: 1,
                saved_pos: None,
                saved_size: None,
            },
            panel_solar: ViewPanelConfig {
                visible: true,
                floating: false,
                column: 2,
                order: 2,
                saved_pos: None,
                saved_size: None,
            },
            panel_world_map: ViewPanelConfig {
                visible: false,
                floating: false,
                column: 2,
                order: 3,
                saved_pos: None,
                saved_size: None,
            },
            panel_satellites: ViewPanelConfig {
                visible: false,
                floating: false,
                column: 2,
                order: 4,
                saved_pos: None,
                saved_size: None,
            },
            panel_waterfall: ViewPanelConfig {
                visible: false,
                floating: false,
                column: 2,
                order: 5,
                saved_pos: None,
                saved_size: None,
            },
            module_panels: std::collections::BTreeMap::new(),
            workspace_pages: Vec::new(),
            active_workspace_page: 0,
            workspace_locked: false,

            schema_version: default_schema_version(),
            dock_layout: None,
            plugins_enabled: true,
            plugins_dir: default_plugins_dir(),
            operator_assistant_enabled: default_operator_assistant_enabled(),
            propagation_history: crate::core::propagation_history::PropagationHistory::default(),

            logbook_columns: default_logbook_columns(),
            logbook_column_presets: vec![],
            custom_contests: vec![],
            backup: BackupSettings::default(),
            ui_state: UiStateConfig::default(),
            open_calls: None,
            cw: CwConfig::default(),
            shortcuts: crate::core::shortcuts::ShortcutPrefs::default(),
            palette: PaletteSettings::default(),
            station_sets: crate::core::profile_links::StationSets::default(),
            disabled_plugins: Vec::new(),
            plugins_may_rotate: false,
            plugins_may_edit_qso: false,
            wsjtx: crate::digital::wsjtx::WsjtxSettings::default(),
            callers: crate::digital::callers_view::CallerSettings::default(),
            js8: crate::digital::js8_settings::Js8Settings::default(),
            cluster_spots: ClusterSpotSettings::default(),
            bandplan: None,
            theme_custom: ThemeCustomization::default(),
            spot_colors: SpotColors::default(),
            notifications: NotificationSettings::default(),
            entry_fields: EntryFieldSettings::default(),
            csv_columns: Vec::new(),
            repair: None,
            data_sources: DataSourceSettings::default(),
            world_map: WorldMapSettings::default(),
            antenna_compare: AntennaCompareSettings::default(),
            call_advice: CallAdviceSettings::default(),
            spot_alerts: crate::core::spot_alert::SpotAlertSettings::default(),
            status_bar: StatusBarConfig::default(),
            bandmap: crate::core::bandmap_view::BandmapConfig::default(),
        }
    }
}

impl AppConfig {
    /// Plan pasm w użyciu.
    pub fn active_bandplan(&self) -> &crate::core::bandplan::BandPlan {
        self.bandplan
            .as_ref()
            .unwrap_or_else(|| crate::core::bandplan::BandPlan::iaru_region1())
    }

    /// Odrzuca zapisany plan pasm, który nie przechodzi walidacji (np. ręcznie
    /// zmieniony plik); wtedy obowiązuje plan IARU Region 1.
    /// Porządkuje strony pulpitu z pliku: pojedyncza strona to zwykły pulpit, indeks
    /// aktywnej strony mieści się w liście.
    pub fn normalize_workspace_pages(&mut self) {
        if self.workspace_pages.len() < 2 {
            self.workspace_pages.clear();
        }
        if self.active_workspace_page >= self.workspace_pages.len() {
            self.active_workspace_page = 0;
        }
    }

    pub fn discard_invalid_bandplan(&mut self) {
        if let Some(plan) = &self.bandplan
            && let Err(e) = plan.validate()
        {
            log::warn!("band plan in the configuration ignored: {e}");
            self.bandplan = None;
        }
    }

    /// Usuwa białe znaki z brzegów klucza REST API. Klucz złożony z samych białych znaków jest
    /// pusty, więc start serwera generuje nowy (`ensure_rest_api_key`).
    pub fn normalize_rest_api_key(&mut self) {
        let trimmed = self.rest_api_key.trim();
        if trimmed.len() != self.rest_api_key.len() {
            self.rest_api_key = trimmed.to_string();
        }
    }

    pub fn load_from_file(
        path: &std::path::Path,
    ) -> Result<Self, super::credentials::ConfigLoadError> {
        Self::load_with_store(path, &super::credentials::SystemCredentialStore)
    }

    /// Wczytuje konfigurację bez poświadczeń z systemowego magazynu (np. po przeniesieniu
    /// instalacji Portable na nowy komputer), nie nadpisując pliku na dysku.
    pub fn validate(&self) -> Result<(), ConfigValidationError> {
        if self.schema_version > CURRENT_CONFIG_SCHEMA_VERSION {
            return Err(ConfigValidationError::UnsupportedSchemaVersion(
                self.schema_version,
            ));
        }
        if self.cat_sharing_enabled && self.cat_sharing_port == REST_PORT {
            return Err(ConfigValidationError::PortConflict {
                port: REST_PORT,
                reason: "port proxy Hamlib koliduje z portem REST API (8420)",
            });
        }
        if let Some(ref cat_station) = self.cat_station {
            cat_station
                .validate()
                .map_err(|e| ConfigValidationError::CatValidation(e.to_string()))?;
        }
        Ok(())
    }

    /// Język interfejsu zapisany w pliku konfiguracji, odczytany bez ładowania całej
    /// konfiguracji (także uszkodzonej) — dla okien błędów przy starcie programu.
    /// Brak pliku, pola albo nieczytelny JSON daje język domyślny.
    pub fn peek_language(path: &std::path::Path) -> crate::core::i18n::Language {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|data| serde_json::from_str::<serde_json::Value>(&data).ok())
            .and_then(|value| {
                value
                    .get("current_language")?
                    .as_str()
                    .map(crate::core::i18n::Language::from_code)
            })
            .unwrap_or_default()
    }

    /// Język przy starcie: zapisany w ustawieniach, a przy pierwszym uruchomieniu (nie ma jeszcze
    /// pliku ustawień) język systemu.
    pub fn startup_language(
        path: &std::path::Path,
        system: impl FnOnce() -> crate::core::i18n::Language,
    ) -> crate::core::i18n::Language {
        if matches!(path.try_exists(), Ok(false)) {
            system()
        } else {
            Self::peek_language(path)
        }
    }

    pub fn load_without_secrets(path: &std::path::Path) -> Result<Self, std::io::Error> {
        let data = match std::fs::read_to_string(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut config = super::config_repair::load(&data, path).map_err(std::io::Error::other)?;
        if config.schema_version > CURRENT_CONFIG_SCHEMA_VERSION {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Nieobsługiwana wersja schematu konfiguracji: {}",
                    config.schema_version
                ),
            ));
        }
        let _ = crate::core::cat_config::migrate_legacy_cat_config(&mut config);
        config.bandmap.normalize();
        config.normalize_rest_api_key();
        config
            .validate()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        config.secret_store_id.clear();
        Ok(config)
    }

    /// Zapisuje konfigurację w sposób atomowy: najpierw do pliku tymczasowego w tym
    /// samym katalogu, a następnie przez `rename()` (atomowe na większości systemów
    /// plików) nad docelową ścieżką. Zapobiega uszkodzeniu/obcięciu
    /// `station_config.json` w razie awarii zasilania lub awaryjnego zamknięcia
    /// aplikacji w trakcie zapisu.
    pub fn save_to_file(&mut self, path: &std::path::Path) -> Result<(), std::io::Error> {
        self.save_with_store(path, &super::credentials::SystemCredentialStore)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_config_roundtrip() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config.json");

        let mut cfg = AppConfig::default();
        cfg.is_configured = true;
        cfg.station.callsign = "SP6INA".to_string();
        cfg.station.operator = "Mariusz Woźniak".to_string();
        cfg.dark_theme = true;

        cfg.save_to_file(&config_file).unwrap();

        let loaded = AppConfig::load_from_file(&config_file).unwrap();
        assert!(loaded.is_configured);
        assert_eq!(loaded.station.callsign, "SP6INA");
        assert_eq!(loaded.station.operator, "Mariusz Woźniak");
        assert_eq!(loaded.equipment.len(), 0);
        assert!(loaded.dark_theme);
    }

    #[test]
    fn test_station_profiles_and_cat_sharing() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config_profiles.json");

        let mut cfg = AppConfig::default();
        cfg.cat_sharing_enabled = true;
        cfg.cat_sharing_port = 4534;

        let mut p1 = StationProfile::default();
        p1.id = "p1".to_string();
        p1.name = "Home QTH".to_string();
        p1.callsign = "SP6INA".to_string();

        let mut p2 = StationProfile::default();
        p2.id = "p2".to_string();
        p2.name = "Portable SOTA".to_string();
        p2.callsign = "SP6INA/P".to_string();
        p2.sota_ref = Some("SP/BZ-001".to_string());

        cfg.station_profiles = vec![p1, p2];
        cfg.active_profile_id = "p2".to_string();

        cfg.save_to_file(&config_file).unwrap();

        let loaded = AppConfig::load_from_file(&config_file).unwrap();
        assert!(loaded.cat_sharing_enabled);
        assert_eq!(loaded.cat_sharing_port, 4534);
        assert_eq!(loaded.station_profiles.len(), 2);
        assert_eq!(loaded.active_profile_id, "p2");
        assert_eq!(loaded.station_profiles[1].callsign, "SP6INA/P");
        assert_eq!(
            loaded.station_profiles[1].sota_ref.as_deref(),
            Some("SP/BZ-001")
        );
    }

    #[test]
    fn config_with_legacy_auto_start_field_loads() {
        let legacy_json = r#"{
            "lan_sync_auto_start": true,
            "lan_sync_port": 7373,
            "lan_sync_server_ip": "192.168.1.100"
        }"#;
        let cfg: AppConfig =
            serde_json::from_str(legacy_json).expect("Legacy config with auto_start must load");
        assert_eq!(cfg.lan_sync_port, 7373);
        assert_eq!(cfg.lan_sync_server_ip, "192.168.1.100");
    }

    #[test]
    fn default_lan_sync_server_ip_is_empty() {
        assert_eq!(default_lan_sync_server_ip(), "");
        let cfg = AppConfig::default();
        assert_eq!(cfg.lan_sync_server_ip, "");
    }

    #[test]
    fn config_roundtrip_preserves_sync_host_and_port() {
        let mut cfg = AppConfig::default();
        cfg.lan_sync_server_ip = "192.168.1.42".to_string();
        cfg.lan_sync_port = 7380;
        let serialized = serde_json::to_string(&cfg).expect("Serialization failed");
        let deserialized: AppConfig =
            serde_json::from_str(&serialized).expect("Deserialization failed");
        assert_eq!(deserialized.lan_sync_server_ip, "192.168.1.42");
        assert_eq!(deserialized.lan_sync_port, 7380);
    }

    #[test]
    fn config_does_not_silently_default_peer_host() {
        let empty_json = "{}";
        let cfg: AppConfig =
            serde_json::from_str(empty_json).expect("Empty JSON must load defaults");
        assert_ne!(cfg.lan_sync_server_ip, "127.0.0.1");
        assert_eq!(cfg.lan_sync_server_ip, "");
    }

    #[test]
    fn legacy_config_with_removed_column_width_fields_still_loads() {
        // Stare pliki ustawień zawierały martwe pola szerokości kolumn — muszą się wczytać.
        let legacy = r#"{"left_column_width": 350.0, "right_column_width": 360.0}"#;
        let cfg: AppConfig = serde_json::from_str(legacy).expect("legacy JSON must load");
        assert_eq!(cfg.panel_log.column, 1);
        assert!(cfg.panel_vfo.visible && cfg.panel_qso.visible);
    }

    #[test]
    fn default_panels_match_new_dock_layout_contract() {
        let cfg = AppConfig::default();
        assert_eq!((cfg.panel_vfo.column, cfg.panel_vfo.order), (0, 0));
        assert_eq!((cfg.panel_qso.column, cfg.panel_qso.order), (0, 1));
        assert_eq!(cfg.panel_log.column, 1);
        assert_eq!(cfg.panel_cluster.column, 2);
        assert!(cfg.panel_bandmap.visible && cfg.panel_bandmap.column == 2);
        assert!(!cfg.panel_world_map.visible && !cfg.panel_satellites.visible);
    }

    #[test]
    fn removed_lan_sync_types_are_not_exported() {
        // MultiOpServer / MultiOpClient from cluster::lan_sync are completely removed.
        // The cluster module only contains telnet.
        // We verify that the default configuration exposes only modern sync fields.
        let cfg = AppConfig::default();
        assert_eq!(cfg.lan_sync_port, 7373);
        assert_eq!(cfg.lan_sync_server_ip, "");
    }

    #[test]
    fn app_config_debug_redacts_all_secrets() {
        let mut cfg = AppConfig::default();
        cfg.lan_sync_secret = "TEST_SECRET_DO_NOT_USE_LAN_1".into();
        cfg.lotw_password = "TEST_SECRET_DO_NOT_USE_LOTW_2".into();
        cfg.qrz_password = "TEST_SECRET_DO_NOT_USE_QRZ_3".into();
        cfg.qrz_api_key = "TEST_SECRET_DO_NOT_USE_QRZKEY_4".into();
        cfg.eqsl_password = "TEST_SECRET_DO_NOT_USE_EQSL_5".into();
        cfg.clublog_password = "TEST_SECRET_DO_NOT_USE_CLUBLOG_6".into();
        cfg.clublog_api_key = "TEST_SECRET_DO_NOT_USE_CLUBKEY_7".into();
        cfg.cloudlog_api_key = "TEST_SECRET_DO_NOT_USE_CLOUDLOG_8".into();
        cfg.rest_api_key = "TEST_SECRET_DO_NOT_USE_REST_9".into();
        cfg.hrdlog_upload_code = "TEST_SECRET_DO_NOT_USE_HRD_10".into();
        cfg.hamqth_password = "TEST_SECRET_DO_NOT_USE_HAMQTH_11".into();
        cfg.clublog_token = "TEST_SECRET_DO_NOT_USE_CLUBTOKEN_12".into();

        let debug_out = format!("{cfg:?}");

        for _ in 1..=11 {
            assert!(
                !debug_out.contains("TEST_SECRET_DO_NOT_USE"),
                "Secret must never appear in Debug output"
            );
        }
        assert!(debug_out.contains("<redacted>"));
        assert!(debug_out.contains("is_configured"));
        assert!(debug_out.contains("cat_host"));
    }

    #[test]
    fn config_save_does_not_modify_original_on_serialization_failure() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config.json");

        let mut original = AppConfig::default();
        original.station.callsign = "SP6ORIG".to_string();
        original
            .save_to_file(&config_file)
            .expect("Initial save must succeed");

        let original_data = std::fs::read_to_string(&config_file).unwrap();

        // Próba zapisu nieprawidłowej konfiguracji (przyszła wersja schematu lub konflikt portów)
        let mut invalid_cfg = AppConfig::default();
        invalid_cfg.schema_version = 999;
        let res = invalid_cfg.save_to_file(&config_file);
        assert!(res.is_err(), "Saving invalid config must fail");

        let current_data = std::fs::read_to_string(&config_file).unwrap();
        assert_eq!(
            original_data, current_data,
            "Original config file must remain completely unmodified on save failure"
        );
    }

    #[test]
    fn config_save_does_not_modify_original_on_write_failure() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config.json");

        let mut original = AppConfig::default();
        original.station.callsign = "SP6ORIG".to_string();
        original
            .save_to_file(&config_file)
            .expect("Initial save must succeed");
        let original_data = std::fs::read_to_string(&config_file).unwrap();

        // Próba zapisu pod ścieżkę będącą katalogiem (wymuszenie błędu I/O zapisu)
        let dir_target = temp_dir.path().join("sub_dir_target");
        std::fs::create_dir_all(&dir_target).unwrap();
        let mut test_cfg = AppConfig::default();
        let res = test_cfg.save_to_file(&dir_target);
        assert!(res.is_err(), "Saving to a directory path must fail");

        let current_data = std::fs::read_to_string(&config_file).unwrap();
        assert_eq!(
            original_data, current_data,
            "Original file must not be modified when another save fails"
        );
    }

    #[test]
    fn config_atomic_replace_preserves_valid_file() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config.json");

        let mut cfg1 = AppConfig::default();
        cfg1.station.callsign = "SP6AAA".to_string();
        cfg1.save_to_file(&config_file).unwrap();

        let mut cfg2 = AppConfig::default();
        cfg2.station.callsign = "SP6BBB".to_string();
        cfg2.save_to_file(&config_file).unwrap();

        let loaded = AppConfig::load_from_file(&config_file).unwrap();
        assert_eq!(loaded.station.callsign, "SP6BBB");
    }

    #[test]
    fn config_temp_file_is_not_used_as_active_config() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config.json");

        let mut cfg = AppConfig::default();
        cfg.station.callsign = "SP6TMP".to_string();
        cfg.save_to_file(&config_file).unwrap();

        // Sprawdź czy po pomyślnym zapisie żaden plik tymczasowy (*.tmp*) nie pozostał w katalogu
        let entries = std::fs::read_dir(temp_dir.path()).unwrap();
        for entry in entries {
            let entry = entry.unwrap();
            let name = entry.file_name().to_string_lossy().to_string();
            assert!(
                !name.contains(".tmp"),
                "No temporary file should remain in directory: {name}"
            );
        }
    }

    #[test]
    fn config_reload_after_save_matches_source() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config.json");

        let mut source = AppConfig::default();
        source.station.callsign = "SP6MATCH".to_string();
        source.station.gridsquare = "JO81".to_string();
        source.theme_preset = "daylight".to_string();
        source.operator_assistant_enabled = false;
        source.distance_unit = "nmi".to_string();
        source.lan_sync_port = 7399;

        source.save_to_file(&config_file).unwrap();
        let reloaded = AppConfig::load_from_file(&config_file).unwrap();

        assert_eq!(reloaded.station.callsign, source.station.callsign);
        assert_eq!(reloaded.station.gridsquare, source.station.gridsquare);
        assert_eq!(reloaded.theme_preset, source.theme_preset);
        assert_eq!(
            reloaded.operator_assistant_enabled,
            source.operator_assistant_enabled
        );
        assert_eq!(reloaded.distance_unit, source.distance_unit);
        assert_eq!(reloaded.lan_sync_port, source.lan_sync_port);
    }

    #[test]
    fn theme_customization_loads_unknown_density_and_old_configs() {
        let custom: ThemeCustomization =
            serde_json::from_str(r#"{"accent_rgb":[1,2,3],"density":"ultra_dense"}"#).unwrap();
        assert_eq!(custom.density, UiDensity::Normal);
        assert_eq!(custom.accent_rgb, Some([1, 2, 3]));
        let back: ThemeCustomization =
            serde_json::from_str(&serde_json::to_string(&custom).unwrap()).unwrap();
        assert_eq!(back, custom);
        let compact: ThemeCustomization = serde_json::from_str(r#"{"density":"compact"}"#).unwrap();
        assert_eq!(compact.density, UiDensity::Compact);
        assert_eq!(compact.accent_rgb, None);
        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(old.theme_custom, ThemeCustomization::default());
    }

    #[test]
    fn v160_1c3_spot_colours_load_from_old_and_newer_configs() {
        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(old.spot_colors, SpotColors::default());
        let newer: SpotColors =
            serde_json::from_str(r#"{"set":"neon","own":{"mult":[1,2,3],"future":[4,5,6]}}"#)
                .unwrap();
        assert_eq!(newer.set, SpotColorSet::Theme);
        assert_eq!(newer.own["mult"], [1, 2, 3]);
        for set in SpotColorSet::ALL {
            let colors = SpotColors {
                set,
                ..newer.clone()
            };
            let text = serde_json::to_string(&colors).unwrap();
            assert_eq!(serde_json::from_str::<SpotColors>(&text).unwrap(), colors);
        }
    }

    /// Miejsca wszystkich tekstów w zapisie JSON.
    fn text_paths(value: &serde_json::Value, path: &str, out: &mut Vec<String>) {
        match value {
            serde_json::Value::String(_) => out.push(path.to_string()),
            serde_json::Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    text_paths(item, &format!("{path}/{index}"), out);
                }
            }
            serde_json::Value::Object(fields) => {
                for (name, field) in fields {
                    text_paths(field, &format!("{path}/{name}"), out);
                }
            }
            _ => {}
        }
    }

    /// `C-LOW-03`: wartość z nowszej wersji w ustawieniach dodanych w `v1.6.0` nie unieważnia
    /// pliku, a w regule alertu wyłącza najwyżej tę regułę.
    #[test]
    fn v160_1d1_c_low_03_an_unknown_value_does_not_reject_the_settings() {
        use crate::cluster::aggregator::SpotSource;
        use crate::cluster::award_spots::AwardProgram;
        use crate::cluster::skimmer_node::SkimmerCommandStyle;
        use crate::cluster::spot_info::SpotCategory;
        use crate::core::contest_spot::ContestNeed;
        use crate::core::spot_alert::{Continent, StarterRule};
        use crate::core::spot_need::{SpotConfirmation, SpotNeed};

        let mut config = AppConfig::default();
        config.station.callsign = "SP6INA".to_string();
        config.cluster_spots.rbn_node_software = SkimmerCommandStyle::CcCluster;
        config.cluster_spots.need.confirmation = SpotConfirmation::Lotw;
        config.spot_colors.set = SpotColorSet::N1mm;
        let mut full = StarterRule::NewCountry.rule();
        full.when.needs = vec![SpotNeed::NewBand];
        full.when.contest = vec![ContestNeed::Mult];
        full.when.modes = vec![SpotCategory::Cw];
        full.when.continents = vec![Continent::Eu];
        full.when.spotter_continents = vec![Continent::Na];
        full.when.sources = vec![SpotSource::Rbn];
        full.when.awards = vec![AwardProgram::Wwff];
        config.spot_alerts.rules[0] = full.into();

        let stored = serde_json::to_value(&config).unwrap();
        let mut paths = Vec::new();
        for section in [
            "cluster_spots",
            "spot_colors",
            "notifications",
            "spot_alerts",
        ] {
            text_paths(&stored[section], &format!("/{section}"), &mut paths);
        }
        assert!(paths.len() > 25, "{paths:?}");
        let mut wrong = Vec::new();
        for path in &paths {
            let mut newer = stored.clone();
            *newer.pointer_mut(path).unwrap() = "from_the_future".into();
            let Ok(loaded) = serde_json::from_value::<AppConfig>(newer) else {
                wrong.push(path.clone());
                continue;
            };
            assert_eq!(loaded.station.callsign, "SP6INA");
            let rules = loaded.spot_alerts.rules.iter();
            let changed = rules
                .zip(&config.spot_alerts.rules)
                .filter(|(now, before)| now != before)
                .count();
            let in_rule = path.starts_with("/spot_alerts/rules/");
            assert_eq!(changed, usize::from(in_rule), "{path}");
        }
        assert_eq!(wrong, Vec::<String>::new());
        let newer = r#"{"cluster_spots":{"rbn_node_software":"x","need":{"confirmation":"x"}}}"#;
        let loaded: AppConfig = serde_json::from_str(newer).unwrap();
        assert_eq!(loaded.cluster_spots, ClusterSpotSettings::default());
    }

    #[test]
    fn status_bar_settings_keep_order_and_skip_unknown_ids() {
        let mut bar = StatusBarConfig::default();
        assert_eq!(bar.left_ordered(), StatusItem::LEFT.to_vec());
        assert!(
            StatusItem::LEFT
                .into_iter()
                .chain(StatusItem::RIGHT)
                .all(|i| bar.is_visible(i))
        );
        bar.set_visible(StatusItem::Utc, false);
        bar.set_visible(StatusItem::Utc, false);
        assert_eq!(bar.hidden, ["utc"]);
        bar.set_visible(StatusItem::Utc, true);
        assert_eq!(bar.hidden, Vec::<String>::new());

        bar.move_left_item(StatusItem::Profile, -4);
        assert_eq!(bar.left_ordered()[0], StatusItem::Profile);
        bar.move_left_item(StatusItem::Profile, -1);
        assert_eq!(bar.left_ordered()[0], StatusItem::Profile);

        let stored: StatusBarConfig = serde_json::from_str(
            r#"{"hidden":["future"],"order":["journal","cat","journal","nope"]}"#,
        )
        .unwrap();
        // Prawej strony nie da się przenieść na lewą; nieznane identyfikatory znikają.
        assert_eq!(stored.left_ordered()[0], StatusItem::Journal);
        assert_eq!(stored.left_ordered().len(), StatusItem::LEFT.len());
        assert!(stored.is_visible(StatusItem::Cat));
        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(old.status_bar, StatusBarConfig::default());
    }

    #[test]
    fn toolbar_order_ignores_unknown_and_repeated_ids() {
        let mut qa = QuickAccessConfig::default();
        assert_eq!(qa.ordered(), ToolbarItem::ALL.to_vec());
        qa.order = vec![
            "log".to_string(),
            "future_button".to_string(),
            "log".to_string(),
            "vfo".to_string(),
        ];
        let ordered = qa.ordered();
        assert_eq!(ordered[..2], [ToolbarItem::Log, ToolbarItem::Vfo]);
        assert_eq!(ordered.len(), ToolbarItem::ALL.len());
        for item in ToolbarItem::ALL {
            assert_eq!(ToolbarItem::from_id(item.id()), Some(item));
        }
    }

    #[test]
    fn toolbar_items_move_and_stop_at_the_ends() {
        let mut qa = QuickAccessConfig::default();
        qa.move_item(ToolbarItem::Theme, -1);
        let ordered = qa.ordered();
        let theme = ordered
            .iter()
            .position(|i| *i == ToolbarItem::Theme)
            .unwrap();
        assert_eq!(ordered[theme + 1], ToolbarItem::Wol);
        qa.move_item(ToolbarItem::Journal, -1);
        assert_eq!(qa.ordered()[0], ToolbarItem::Journal);
        qa.move_item(ToolbarItem::Lock, 1);
        assert_eq!(qa.ordered().last(), Some(&ToolbarItem::Lock));
    }

    #[test]
    fn toolbar_visibility_covers_every_item_and_minimal_keeps_the_basics() {
        let mut qa = QuickAccessConfig::default();
        for item in ToolbarItem::ALL {
            *qa.visibility_mut(item) = false;
            assert!(!qa.is_visible(item), "{item:?}");
        }
        assert!(!QuickAccessConfig::default().is_visible(ToolbarItem::Lock));
        let minimal = QuickAccessConfig::minimal();
        assert!(minimal.is_visible(ToolbarItem::Log));
        assert!(minimal.is_visible(ToolbarItem::Theme));
        assert!(!minimal.is_visible(ToolbarItem::Contest));
    }

    #[test]
    fn toolbar_settings_from_v13_load_with_the_default_order() {
        let old = r#"{"show_journal":true,"show_cat":false}"#;
        let qa: QuickAccessConfig = serde_json::from_str(old).unwrap();
        assert!(!qa.show_cat);
        assert!(!qa.icons_only);
        assert_eq!(qa.order, Vec::<String>::new());
        assert_eq!(qa.ordered(), ToolbarItem::ALL.to_vec());
    }

    #[test]
    fn stored_band_plan_survives_reload_and_an_invalid_one_is_dropped() {
        use crate::core::bandplan::BandPlan;
        let temp_dir = tempfile::tempdir().unwrap();
        let config_file = temp_dir.path().join("station_config.json");
        let mut plan = BandPlan::iaru_region1().clone();
        plan.band_mut("20m").unwrap().segments.truncate(1);
        let mut source = AppConfig {
            bandplan: Some(plan.clone()),
            ..AppConfig::default()
        };
        source.save_to_file(&config_file).unwrap();
        let reloaded = AppConfig::load_from_file(&config_file).unwrap();
        assert_eq!(reloaded.bandplan.as_ref(), Some(&plan));
        assert_eq!(reloaded.active_bandplan(), &plan);

        // Ręcznie zepsuty plik: wycinek 20 m sięga 99 MHz.
        plan.band_mut("20m").unwrap().segments[0].end_hz = 99_000_000;
        source.bandplan = Some(plan);
        source.save_to_file(&config_file).unwrap();
        let reloaded = AppConfig::load_from_file(&config_file).unwrap();
        assert_eq!(reloaded.bandplan, None);
        assert_eq!(reloaded.active_bandplan(), BandPlan::iaru_region1());
    }

    /// Język systemu liczy się tylko bez pliku ustawień; istniejące ustawienia, także stare
    /// i uszkodzone, nie zmieniają języka.
    #[test]
    fn v160_6_only_the_first_run_takes_the_system_language() {
        use crate::core::i18n::Language;
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("station_config.json");
        let start = |system: Language| AppConfig::startup_language(&path, || system);
        assert_eq!(start(Language::Es), Language::Es);
        assert_eq!(start(Language::Pl), Language::Pl);
        for (saved, expected) in [
            (r#"{"current_language": "de"}"#, Language::De),
            (r#"{"current_language": "xx"}"#, Language::En),
            (r#"{"current_language": ""}"#, Language::default()),
            ("{}", Language::default()),
            ("{ not json", Language::default()),
        ] {
            std::fs::write(&path, saved).unwrap();
            let system = || panic!("{saved}: język systemu nie powinien być czytany");
            assert_eq!(
                AppConfig::startup_language(&path, system),
                expected,
                "{saved}"
            );
        }
    }

    #[test]
    fn startup_language_is_read_even_from_a_broken_config() {
        use crate::core::i18n::Language;
        let temp_dir = tempfile::tempdir().unwrap();
        let path = temp_dir.path().join("station_config.json");
        assert_eq!(AppConfig::peek_language(&path), Language::default());

        // Konfiguracja nie przechodzi walidacji (zły schemat), ale język jest czytelny.
        std::fs::write(
            &path,
            r#"{"schema_version": 99999, "current_language": "de", "secret_store_id": 7}"#,
        )
        .unwrap();
        assert!(AppConfig::load_without_secrets(&path).is_err());
        assert_eq!(AppConfig::peek_language(&path), Language::De);

        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(AppConfig::peek_language(&path), Language::default());
    }
}
