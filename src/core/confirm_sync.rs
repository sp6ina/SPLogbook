// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pobór potwierdzeń z LoTW, eQSL i QRZ (`v1.6.0` #4, `4B`): znacznik „od kiedy”,
//! potwierdzenia bez pary i plik, w którym czekają.
//!
//! Znacznik jest wartością z serwisu, nigdy z zegara komputera, i przesuwa się dopiero wtedy,
//! gdy cały raport jest w bazie. Plik leży obok konfiguracji, poza schematem bazy, więc każdy
//! znacznik pamięta też ślad bazy ([`Witness`]): po przywróceniu starszej kopii ślad się nie
//! zgadza i potrzebny jest pełny pobór.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Początek pełnego poboru LoTW. Bez daty LoTW oddaje tylko nowsze niż w poprzednim zapytaniu.
pub const EVERYTHING_SINCE: &str = "1900-01-01";

/// Najwięcej potwierdzeń bez pary na jeden znacznik.
pub const MAX_PENDING: usize = 5_000;

/// `MarkerKey::query` znacznika „nowe QSO z Wavelog”; to nie jest pobór potwierdzeń.
pub const NEW_QSOS: &str = "new_qsos";

/// Najwięcej znaczników w pliku; najdawniej używany ustępuje miejsca.
const MAX_MARKERS: usize = 64;

/// Najwięcej obcych znaków własnych zapamiętanych z nazwy.
const MAX_OTHER_CALLS: usize = 100;

/// Serwis z potwierdzeniami, które liczą się w dzienniku.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmService {
    Lotw,
    Eqsl,
    /// Potwierdzenie z QRZ.com jest osobnym rodzajem i nie liczy się do dyplomów.
    Qrz,
    /// Trafienie w Club Log: QSO jest w logu drugiej stacji. To nie jest potwierdzenie.
    ClubLog,
    /// Własny serwer Wavelog: sam jest źródłem tylko dla kart papierowych, a potwierdzenia LoTW,
    /// eQSL i QRZ, które przechowuje, trafiają do swoich pól.
    Wavelog,
}

impl ConfirmService {
    pub const ALL: [Self; 5] = [
        Self::Lotw,
        Self::Eqsl,
        Self::Qrz,
        Self::ClubLog,
        Self::Wavelog,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Lotw => "LoTW",
            Self::Eqsl => "eQSL",
            Self::Qrz => "QRZ.com",
            Self::ClubLog => "Club Log",
            Self::Wavelog => "Wavelog",
        }
    }

    /// Czy serwis umie oddać tylko nowe potwierdzenia. QRZ i Club Log nie mają na to pewnego
    /// sposobu, więc każdy pobór obejmuje wszystko. Club Log może przerwać w połowie z powodu
    /// limitu; wtedy znacznikiem jest miejsce, od którego trzeba dokończyć.
    #[must_use]
    pub const fn is_incremental(self) -> bool {
        matches!(self, Self::Lotw | Self::Eqsl)
    }
}

/// Jedno potwierdzenie z serwisu.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConfirmation {
    pub callsign: String,
    pub band: String,
    pub mode: String,
    pub qso_date: String,
    /// UTC `TIME_ON`; `None`, gdy serwis go nie podał.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_on: Option<String>,
    /// Data otrzymania (`RRRRMMDD`); nigdy wymyślona.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rdate: Option<String>,
    /// Własny znak, którego dotyczy potwierdzenie (`STATION_CALLSIGN`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_call: Option<String>,
    /// Dane z karty drugiej stacji: nazwa pola QSO i wartość.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<(String, String)>,
    /// `CREDIT_GRANTED`: zaliczenia przyznane przez ARRL. Tylko do pokazania.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
}

/// Dlaczego potwierdzenie nie ma pary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingReason {
    /// Nie ma podobnego QSO z tą stacją.
    NoQso,
    OtherTime,
    OtherBand,
    OtherMode,
    /// Kilka QSO tego dnia, a potwierdzenie jest bez godziny.
    Ambiguous,
}

/// Najbliższe podobne QSO: co operator może poprawić.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NearQso {
    pub qso_id: i64,
    pub band: String,
    pub mode: String,
    pub qso_date: String,
    pub time_on: String,
}

/// Potwierdzenie, które czeka na swoje QSO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub confirmation: RemoteConfirmation,
    pub reason: PendingReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near: Option<NearQso>,
}

/// Ślad bazy w chwili zapisania znacznika.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Witness {
    /// Ostatni wiersz `qso_history` i jego czas.
    pub history_seq: i64,
    pub history_at: i64,
    /// Ile QSO dziennika jest potwierdzonych w tym serwisie. Mniej niż wtedy: potwierdzone QSO
    /// usunięto, a dopisane ponownie nie dostałoby potwierdzenia z samego przyrostu.
    pub confirmed: usize,
}

/// Czego dotyczy znacznik: to samo zapytanie o ten sam znak do tego samego dziennika.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerKey {
    pub service: ConfirmService,
    pub journal: String,
    pub login: String,
    pub own_call: String,
    /// Treść zapytania poza datą.
    pub query: String,
}

/// Stan poboru dla jednego klucza.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchState {
    pub key: MarkerKey,
    /// Od kiedy pytać następnym razem; `None`, gdy serwis nie podał żadnej daty.
    pub marker: Option<String>,
    pub witness: Witness,
    /// Kiedy pobrano, według komputera. Tylko do pokazania i do „raz na dobę”.
    pub fetched_at: u64,
    /// Ile nowych potwierdzeń dał ostatni pobór.
    #[serde(default)]
    pub last_new: usize,
    #[serde(default)]
    pub pending: Vec<Pending>,
    /// Lista bez pary się nie zmieściła: reszta wróci tylko z pełnym poborem.
    #[serde(default)]
    pub overflow: bool,
    /// Potwierdzenia dla własnych znaków, których w dzienniku nie ma.
    #[serde(default)]
    pub other_calls: BTreeMap<String, usize>,
}

/// Dlaczego pobierane jest wszystko.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullReason {
    First,
    Asked,
    OtherLogin,
    OtherQuery,
    /// Baza jest starsza niż znacznik, podmieniona albo ubyło w niej potwierdzonych QSO.
    OtherDatabase,
    Overflow,
    /// W dzienniku są teraz QSO własnego znaku, którego potwierdzenia były wcześniej pominięte.
    NewOwnCall,
    /// Poprzedni raport nie miał daty, od której można pytać.
    NoMarker,
}

/// Od kiedy pytać serwis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Since {
    Marker(String),
    Everything(FullReason),
}

/// Co wiadomo o bazie w chwili pytania.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatabaseCheck {
    /// Wiersz historii ze śladu nadal istnieje i ma ten sam czas.
    pub history_holds: bool,
    pub confirmed: usize,
    /// Któryś z pominiętych znaków własnych jest już w dzienniku.
    pub other_call_used: bool,
}

/// Wybiera zakres poboru. Każda wątpliwość daje pełny pobór, bo jest bezpieczny: powtórzone
/// potwierdzenie niczego nie zmienia.
#[must_use]
pub fn choose_since(
    states: &[FetchState],
    key: &MarkerKey,
    check: Option<DatabaseCheck>,
    asked_for_everything: bool,
) -> Since {
    if asked_for_everything {
        return Since::Everything(FullReason::Asked);
    }
    let Some(state) = states.iter().find(|state| state.key == *key) else {
        let mut same = states
            .iter()
            .filter(|state| state.key.service == key.service && state.key.journal == key.journal)
            .peekable();
        return Since::Everything(if same.peek().is_none() {
            FullReason::First
        } else if same.any(|s| s.key.login == key.login && s.key.own_call == key.own_call) {
            FullReason::OtherQuery
        } else {
            FullReason::OtherLogin
        });
    };
    let holds = check
        .is_some_and(|check| check.history_holds && check.confirmed >= state.witness.confirmed);
    if !holds {
        return Since::Everything(FullReason::OtherDatabase);
    }
    if state.overflow {
        return Since::Everything(FullReason::Overflow);
    }
    if check.is_some_and(|check| check.other_call_used) {
        return Since::Everything(FullReason::NewOwnCall);
    }
    state
        .marker
        .clone()
        .map_or(Since::Everything(FullReason::NoMarker), Since::Marker)
}

/// Dokłada nowe potwierdzenia bez pary do czekających. Powtórzone zastępuje starsze.
/// Zwraca `true`, gdy lista się nie zmieściła.
#[must_use]
pub fn merge_pending(pending: &mut Vec<Pending>, new: Vec<Pending>) -> bool {
    let mut index: std::collections::HashMap<_, usize> = pending
        .iter()
        .enumerate()
        .map(|(at, item)| (identity(&item.confirmation), at))
        .collect();
    let mut overflow = false;
    for item in new {
        let id = identity(&item.confirmation);
        if let Some(at) = index.get(&id) {
            pending[*at] = item;
        } else if pending.len() < MAX_PENDING {
            index.insert(id, pending.len());
            pending.push(item);
        } else {
            overflow = true;
        }
    }
    overflow
}

type Identity = (String, String, String, String, String, String);

/// Po czym poznać to samo potwierdzenie w dwóch raportach.
fn identity(c: &RemoteConfirmation) -> Identity {
    let upper = |text: &str| text.trim().to_uppercase();
    (
        upper(&c.callsign),
        upper(&c.band),
        upper(&c.mode),
        c.qso_date.clone(),
        c.time_on.clone().unwrap_or_default(),
        upper(c.own_call.as_deref().unwrap_or_default()),
    )
}

/// Zapamiętuje obce znaki własne; nadmiar jest liczony pod pustą nazwą.
pub fn merge_other_calls(known: &mut BTreeMap<String, usize>, new: BTreeMap<String, usize>) {
    for (call, count) in new {
        let name = if known.contains_key(&call) || known.len() < MAX_OTHER_CALLS {
            call
        } else {
            String::new()
        };
        *known.entry(name).or_default() += count;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    fetches: Vec<FetchState>,
    /// Kiedy ostatnio próbowano poboru przy starcie: `serwis/dziennik` i czas komputera.
    #[serde(default)]
    daily: BTreeMap<String, u64>,
}

const DAY_SECS: u64 = 86_400;

/// Plik ze znacznikami i potwierdzeniami bez pary, wspólny dla wszystkich zadań w tle.
#[derive(Debug)]
pub struct ConfirmStore {
    path: PathBuf,
    /// Trzymana krótko: czyta ją także okno programu.
    state: Mutex<StateFile>,
    /// Kolejność zapisów; trzymana na czas zapisu pliku.
    writer: Mutex<()>,
}

impl ConfirmStore {
    /// Wczytuje plik. Uszkodzony zostaje pod nazwą z końcówką `.damaged`, a pobór zaczyna się od
    /// początku.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let state = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                log::warn!("{}: {error}", path.display());
                let kept = path.with_extension("json.damaged");
                if let Err(error) = std::fs::rename(path, &kept) {
                    log::warn!("{}: {error}", kept.display());
                }
                StateFile::default()
            }),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("{}: {error}", path.display());
                }
                StateFile::default()
            }
        };
        Self {
            path: path.to_path_buf(),
            state: Mutex::new(state),
            writer: Mutex::new(()),
        }
    }

    fn state(&self) -> MutexGuard<'_, StateFile> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stany poboru dziennika `journal`.
    #[must_use]
    pub fn of_journal(&self, journal: &str) -> Vec<FetchState> {
        let state = self.state();
        let mine = state.fetches.iter().filter(|f| f.key.journal == journal);
        mine.cloned().collect()
    }

    #[must_use]
    pub fn get(&self, key: &MarkerKey) -> Option<FetchState> {
        let state = self.state();
        state.fetches.iter().find(|f| f.key == *key).cloned()
    }

    /// Zapisuje stan jednego poboru i dopiero wtedy go podmienia w pamięci. Nieudany zapis
    /// zostawia poprzedni znacznik.
    pub fn put(&self, fetch: FetchState) -> std::io::Result<()> {
        self.change(|StateFile { fetches, .. }| {
            fetches.retain(|f| f.key != fetch.key);
            if fetches.len() >= MAX_MARKERS {
                let oldest = (0..fetches.len()).min_by_key(|at| fetches[*at].fetched_at);
                if let Some(oldest) = oldest {
                    fetches.remove(oldest);
                }
            }
            fetches.push(fetch);
        })
    }

    /// Zmienia listę bez pary jednego poboru, jeżeli od `fetched_at` nie było nowszego. Ślad
    /// bazy zostaje: mówi, co było w chwili poboru.
    pub fn update_pending(
        &self,
        key: &MarkerKey,
        fetched_at: u64,
        pending: Vec<Pending>,
    ) -> std::io::Result<()> {
        self.change(|StateFile { fetches, .. }| {
            let state = fetches
                .iter_mut()
                .find(|f| f.key == *key && f.fetched_at == fetched_at);
            if let Some(state) = state {
                state.pending = pending;
            }
        })
    }

    /// `true` najwyżej raz na dobę; próba liczy się także wtedy, gdy pobór się nie uda. Cofnięty
    /// zegar komputera nie blokuje poboru.
    pub fn claim_daily(
        &self,
        service: ConfirmService,
        journal: &str,
        now: u64,
    ) -> std::io::Result<bool> {
        let name = format!("{}/{journal}", service.label());
        let mut due = false;
        self.change(|state| {
            state
                .daily
                .retain(|_, at| *at <= now && now - *at < DAY_SECS);
            due = !state.daily.contains_key(&name);
            state.daily.entry(name).or_insert(now);
        })?;
        Ok(due)
    }

    fn change(&self, change: impl FnOnce(&mut StateFile)) -> std::io::Result<()> {
        let _writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = self.state().clone();
        change(&mut next);
        if next == *self.state() {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&next).map_err(std::io::Error::other)?;
        crate::core::feed::write_durable(&self.path, &bytes)?;
        *self.state() = next;
        Ok(())
    }
}

#[cfg(test)]
#[path = "confirm_sync_tests.rs"]
mod tests;
