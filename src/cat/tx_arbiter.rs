// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Bezpieczny programowy arbiter nadawania TX dla stacji wieloradiowej (NATIVE-6A).
//!
//! Gwarantuje maksymalnie jednego lokalnego właściciela nadajnika ([`TxArbiterState::Owned`])
//! w całej stacji. Zapobiega współbieżnemu kluczowaniu dwóch radii, realizuje dwufazowy
//! protokół PTT oraz wymusza bezpieczny stan awaryjny [`TxArbiterState::Unknown`]
//! w przypadku niejednoznaczności, zerwania transportu lub przekroczenia limitu czasu (timeout).
//!
//! # Ograniczenie odpowiedzialności (Safety Notice)
//! Niniejszy arbiter programowy stanowi logiczną blokadę w warstwie aplikacji SPLogbook.
//! Nie zastępuje fizycznego, sprzętowego interlocku PTT (np. mikroprocesorowej lub przekaźnikowej
//! blokady sprzętowej na liniach PTT/Inhibit), wymaganego w instalacjach dużej mocy lub SO2R.

use std::collections::BTreeSet;
use std::fmt;

use crate::cat::routing::{RigCommandId, RigId};

/// Zastępuje wrażliwe dane w komunikatach diagnostycznych (hasła, tokeny, tajemnice).
///
/// Implementacja żyje w [`crate::core::redact`] (wspólna z raportem awarii, D-36).
pub use crate::core::redact::redact_sensitive_info;

/// Wynik wykonania polecenia PTT przez backend CAT (ETAP 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttCommandOutcome {
    /// Fizycznie potwierdzony stan nadawania (TX).
    ConfirmedTx,
    /// Fizycznie potwierdzony stan odbioru (RX).
    ConfirmedRx,
    /// Polecenie zostało odrzucone przez urządzenie lub backend.
    Rejected,
    /// Polecenie zostało wysłane lub przyjęte, ale stan fizyczny TX/RX nie jest jeszcze potwierdzony.
    Unconfirmed,
}

/// Przyczyny przejścia arbitra do stanu niejednoznaczności [`TxArbiterState::Unknown`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxUnknownReason {
    /// Przekroczono limit czasu oczekiwania na potwierdzenie załączenia PTT.
    Timeout,
    /// Przekroczono limit czasu komendy PTT (synonim [`Self::Timeout`]).
    CommandTimeout,
    /// Utrata transportu (zamknięcie gniazda TCP, zerwanie portu COM) w trakcie żądania lub nadawania.
    TransportLoss,
    /// Błąd transportu komunikacyjnego (synonim [`Self::TransportLoss`]).
    TransportError,
    /// Zamknięcie kanału komunikacyjnego z aktorem sesji.
    ChannelClosed,
    /// Przekroczono limit czasu podczas próby wyłączenia nadawania (release timeout).
    ReleaseTimeout,
    /// Backend radiowy zwrócił błąd protokołu podczas operacji PTT.
    BackendError(String),
    /// Stan telemetrii radia nie potwierdza jednoznacznie odbioru (RX).
    UnconfirmedState,
    /// Wymagana ręczna lub programowa resynchronizacja po awarii.
    ManualResyncRequired,
}

impl fmt::Display for TxUnknownReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout | Self::CommandTimeout => {
                write!(
                    f,
                    "przekroczono limit czasu oczekiwania na potwierdzenie TX"
                )
            }
            Self::TransportLoss | Self::TransportError => {
                write!(f, "utrata transportu podczas operacji nadawczej")
            }
            Self::ChannelClosed => write!(f, "zamknięto kanał aktora sesji"),
            Self::ReleaseTimeout => {
                write!(
                    f,
                    "przekroczono limit czasu podczas wyłączania PTT (release)"
                )
            }
            Self::BackendError(msg) => {
                write!(f, "błąd backendu radiowego: {}", redact_sensitive_info(msg))
            }
            Self::UnconfirmedState => {
                write!(f, "telemetria radia nie potwierdza jednoznacznie stanu RX")
            }
            Self::ManualResyncRequired => write!(f, "wymagana jawna resynchronizacja"),
        }
    }
}

/// Stany maszyny arbitrażu nadawania TX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxArbiterState {
    /// Żadne radio nie nadaje ani nie oczekuje na autoryzację TX. Dopuszczalne nowe żądania.
    Idle,
    /// Zgłoszono żądanie `SetPtt(true)` dla wskazanego radia. Oczekiwanie na potwierdzenie backendu.
    Requesting {
        /// Radio żądające prawa do nadawania.
        rig_id: RigId,
        /// Identyfikator polecenia PTT.
        command_id: RigCommandId,
    },
    /// Radio uzyskało potwierdzenie nadawania i jest jedynym lokalnym właścicielem TX.
    Owned {
        /// Radio posiadające wyłączność na nadawanie.
        rig_id: RigId,
        /// Identyfikator polecenia, które przyznało stan Owned.
        command_id: RigCommandId,
    },
    /// Właściciel zgłosił `SetPtt(false)`. Oczekiwanie na potwierdzenie przejścia radia w stan RX.
    Releasing {
        /// Radio zwalniające nadawanie.
        rig_id: RigId,
        /// Identyfikator polecenia zwalniającego.
        command_id: RigCommandId,
    },
    /// Stan niejednoznaczny (np. po timeout, utracie transportu). Nowe żądania TX są bezwzględnie zablokowane.
    Unknown {
        /// Opcjonalne radio powiązane z niejednoznacznością stanu.
        rig_id: Option<RigId>,
        /// Przyczyna wejścia w stan Unknown.
        reason: TxUnknownReason,
    },
}

impl fmt::Display for TxArbiterState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => write!(f, "Idle"),
            Self::Requesting { rig_id, command_id } => {
                write!(f, "Requesting({rig_id}, {command_id})")
            }
            Self::Owned { rig_id, command_id } => write!(f, "Owned({rig_id}, {command_id})"),
            Self::Releasing { rig_id, command_id } => {
                write!(f, "Releasing({rig_id}, {command_id})")
            }
            Self::Unknown { rig_id, reason } => {
                if let Some(id) = rig_id {
                    write!(f, "Unknown({id}: {reason})")
                } else {
                    write!(f, "Unknown({reason})")
                }
            }
        }
    }
}

/// Błędy operacji arbitrażu nadawania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxArbiterError {
    /// Inne radio oczekuje obecnie na autoryzację nadawania lub nadaje.
    Busy { current_owner: RigId },
    /// Inne radio oczekuje obecnie na autoryzację nadawania.
    AlreadyRequesting { current_rig: RigId },
    /// Inne radio jest już właścicielem nadajnika.
    AlreadyOwned { owner: RigId },
    /// Radio próbujące wykonać operację nie jest aktualnym właścicielem TX.
    NotOwner { rig_id: RigId, owner: Option<RigId> },
    /// Niezgodność właściciela nadajnika.
    OwnerMismatch {
        expected: RigId,
        actual: Option<RigId>,
    },
    /// Arbiter znajduje się w stanie Unknown – wymagana resynchronizacja.
    TxStateUnknown {
        rig_id: Option<RigId>,
        reason: TxUnknownReason,
    },
    /// Arbiter znajduje się w stanie Unknown.
    StateUnknown { reason: TxUnknownReason },
    /// Wykryto aktywny zewnętrzny nadajnik (External TX) na wskazanym radiu.
    ExternalTransmitActive { rig_id: RigId },
    /// Stan PTT sprzętu nie jest potwierdzony jako bezpieczny RX.
    PttStateUnknown { rig_id: RigId },
    /// Niedozwolone przejście maszyny stanów.
    InvalidTransition { from: String, to: String },
    /// Resynchronizacja nie powiodła się.
    ResyncFailed(String),
    /// Radio nie ma nadajnika (odbiornik RX-only) i nie może kluczować ani załączać PTT.
    TxNotSupported { rig_id: RigId },
    /// Tekst CW razem z tym, co radio ma jeszcze do nadania, trwałby dłużej niż
    /// [`CW_KEYING_MAX`].
    CwTooLong { rig_id: RigId },
}

impl fmt::Display for TxArbiterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy { current_owner } => {
                write!(f, "nadajnik jest zajęty przez radio '{current_owner}'")
            }
            Self::AlreadyRequesting { current_rig } => {
                write!(f, "radio '{current_rig}' oczekuje na autoryzację TX")
            }
            Self::AlreadyOwned { owner } => {
                write!(f, "nadajnik jest już zablokowany przez radio '{owner}'")
            }
            Self::NotOwner { rig_id, owner } => write!(
                f,
                "radio '{rig_id}' nie jest właścicielem TX (aktualny właściciel: {owner:?})"
            ),
            Self::OwnerMismatch { expected, actual } => write!(
                f,
                "niezgodność właściciela TX: oczekiwano '{expected}', aktualny '{actual:?}'"
            ),
            Self::TxStateUnknown { rig_id, reason } => write!(
                f,
                "stan TX jest nieznany (Unknown, radio: {rig_id:?}, przyczyna: {reason})"
            ),
            Self::StateUnknown { reason } => {
                write!(f, "stan TX jest nieznany (Unknown: {reason})")
            }
            Self::ExternalTransmitActive { rig_id } => {
                write!(
                    f,
                    "radio '{rig_id}' ma aktywny zewnętrzny nadajnik (External TX)"
                )
            }
            Self::PttStateUnknown { rig_id } => {
                write!(
                    f,
                    "stan PTT radia '{rig_id}' nie jest potwierdzony jako bezpieczny RX"
                )
            }
            Self::InvalidTransition { from, to } => {
                write!(f, "niedozwolone przejście stanu arbitra: {from} -> {to}")
            }
            Self::ResyncFailed(msg) => write!(f, "resynchronizacja TX nie powiodła się: {msg}"),
            Self::TxNotSupported { rig_id } => {
                write!(f, "radio '{rig_id}' nie ma nadajnika (odbiornik RX-only)")
            }
            Self::CwTooLong { rig_id } => write!(
                f,
                "tekst CW dla radia '{rig_id}' jest dłuższy niż dozwolone {} min nadawania",
                CW_KEYING_MAX.as_secs() / 60
            ),
        }
    }
}

impl std::error::Error for TxArbiterError {}

/// Decyzja operatora, który sprawdził radio i potwierdza, że ono odbiera (`3.14`).
///
/// Powstaje tylko w oknie stanu TX (strażnik `v160_only_the_tx_window_confirms_receive`).
/// Dotyczy jednego pobytu w `Unknown`, wskazanego przez `generation`, i działa jeden raz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorRxConfirmation {
    /// Radia, które operator sprawdził.
    pub rigs: BTreeSet<RigId>,
    /// Numer generacji arbitra ([`TxArbiter::generation`]), który operator widział w oknie.
    pub generation: u64,
}

/// Główny arbiter nadawania TX dla stacji wieloradiowej.
#[derive(Debug, Clone)]
pub struct TxArbiter {
    state: TxArbiterState,
    unknown_since: Option<tokio::time::Instant>,
    generation: u64,
    /// Dzierżawa kluczowania CW: radio może nadawać tekstem, choć arbiter nie jest w `Owned`.
    cw_lease: Option<CwLease>,
}

/// Najdłuższe nadawanie CW, na które arbiter daje dzierżawę: awaria klucza nie blokuje stacji
/// dłużej niż ten czas. Tekst, który się w nim nie mieści, jest odrzucany.
pub const CW_KEYING_MAX: std::time::Duration = std::time::Duration::from_mins(15);

/// Dzierżawa kluczowania CW z automatycznym wygaśnięciem.
#[derive(Debug, Clone)]
struct CwLease {
    rig_id: RigId,
    until: tokio::time::Instant,
}

impl Default for TxArbiter {
    fn default() -> Self {
        Self::new()
    }
}

impl TxArbiter {
    /// Tworzy nowy arbiter w bezpiecznym stanie początkowym [`TxArbiterState::Idle`].
    pub fn new() -> Self {
        Self {
            state: TxArbiterState::Idle,
            unknown_since: None,
            generation: 0,
            cw_lease: None,
        }
    }

    /// Monotoniczny znacznik czasu wejścia w stan Unknown, o ile arbiter aktualnie w nim przebywa.
    pub fn unknown_since(&self) -> Option<tokio::time::Instant> {
        self.unknown_since
    }

    /// Monotoniczny numer generacji stanu arbitra.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Aktualny stan maszyny arbitra.
    pub fn state(&self) -> &TxArbiterState {
        &self.state
    }

    /// Identyfikator aktualnego właściciela nadajnika, jeśli stan to [`TxArbiterState::Owned`].
    pub fn current_owner(&self) -> Option<&RigId> {
        match &self.state {
            TxArbiterState::Owned { rig_id, .. } => Some(rig_id),
            _ => None,
        }
    }

    /// Identyfikator radia zaangażowanego w operację nadawania (`Requesting`, `Owned`, `Releasing`).
    pub fn active_target(&self) -> Option<&RigId> {
        match &self.state {
            TxArbiterState::Requesting { rig_id, .. }
            | TxArbiterState::Owned { rig_id, .. }
            | TxArbiterState::Releasing { rig_id, .. } => Some(rig_id),
            _ => None,
        }
    }

    /// Sprawdza, czy arbiter znajduje się w stanie spoczynku ([`TxArbiterState::Idle`]).
    pub fn is_idle(&self) -> bool {
        matches!(self.state, TxArbiterState::Idle)
    }

    /// Sprawdza, czy wskazane radio jest aktualnym właścicielem TX.
    pub fn is_owned_by(&self, rig_id: &RigId) -> bool {
        match &self.state {
            TxArbiterState::Owned { rig_id: owner, .. } => owner == rig_id,
            _ => false,
        }
    }

    /// Aktywna (niewygasła) dzierżawa CW.
    fn active_cw_lease(&self) -> Option<&CwLease> {
        self.cw_lease
            .as_ref()
            .filter(|lease| lease.until > tokio::time::Instant::now())
    }

    /// Radio aktualnie kluczujące CW, jeśli dzierżawa jest aktywna.
    pub fn cw_lease_rig(&self) -> Option<&RigId> {
        self.active_cw_lease().map(|lease| &lease.rig_id)
    }

    /// Czas pozostały do wygaśnięcia aktywnej dzierżawy CW.
    pub fn cw_lease_remaining(&self) -> Option<std::time::Duration> {
        self.active_cw_lease().map(|lease| {
            lease
                .until
                .saturating_duration_since(tokio::time::Instant::now())
        })
    }

    /// Rozpoczyna dzierżawę kluczowania CW dla wskazanego radia.
    ///
    /// Dzierżawa nie zmienia stanu maszyny (`Idle`/`Owned`), lecz blokuje jednocześnie
    /// żądania PTT oraz kluczowanie z innego radia. Wygasa po `duration`, więc awaria
    /// klucza nie blokuje stacji na stałe. Kolejny tekst tego samego radia czeka w buforze,
    /// aż skończy się poprzedni, więc czasy się sumują, najwyżej do [`CW_KEYING_MAX`].
    pub fn begin_cw(
        &mut self,
        rig_id: &RigId,
        duration: std::time::Duration,
    ) -> Result<(), TxArbiterError> {
        if let Some(other) = self.active_cw_lease().map(|lease| lease.rig_id.clone())
            && &other != rig_id
        {
            return Err(TxArbiterError::Busy {
                current_owner: other,
            });
        }
        match &self.state {
            TxArbiterState::Idle => {}
            TxArbiterState::Owned { rig_id: owner, .. } => {
                if owner != rig_id {
                    return Err(TxArbiterError::Busy {
                        current_owner: owner.clone(),
                    });
                }
            }
            TxArbiterState::Unknown { reason, .. } => {
                return Err(TxArbiterError::StateUnknown {
                    reason: reason.clone(),
                });
            }
            TxArbiterState::Requesting { rig_id: other, .. }
            | TxArbiterState::Releasing { rig_id: other, .. } => {
                return Err(TxArbiterError::Busy {
                    current_owner: other.clone(),
                });
            }
        }
        let total = self.cw_lease_remaining().unwrap_or_default() + duration;
        if total > CW_KEYING_MAX {
            return Err(TxArbiterError::CwTooLong {
                rig_id: rig_id.clone(),
            });
        }
        self.cw_lease = Some(CwLease {
            rig_id: rig_id.clone(),
            until: tokio::time::Instant::now() + total,
        });
        Ok(())
    }

    /// Cofa [`Self::begin_cw`] tekstu, który na pewno nie trafił do radia. Dzierżawa
    /// wcześniejszych tekstów zostaje.
    pub fn undo_cw(&mut self, rig_id: &RigId, duration: std::time::Duration) {
        if let Some(lease) = self
            .cw_lease
            .as_mut()
            .filter(|lease| &lease.rig_id == rig_id)
        {
            match lease.until.checked_sub(duration) {
                Some(until) if until > tokio::time::Instant::now() => lease.until = until,
                _ => self.cw_lease = None,
            }
        }
    }

    /// Wydłuża trwającą dzierżawę, gdy radio nada resztę tekstu wolniej. Nigdy jej nie skraca.
    pub fn stretch_cw(&mut self, rig_id: &RigId, remaining: std::time::Duration) {
        let until = tokio::time::Instant::now() + remaining.min(CW_KEYING_MAX);
        if self.cw_lease_rig() == Some(rig_id)
            && let Some(lease) = &mut self.cw_lease
        {
            lease.until = lease.until.max(until);
        }
    }

    /// Kończy dzierżawę CW wskazanego radia (np. po `StopCw` albo błędzie wysyłki).
    pub fn end_cw(&mut self, rig_id: &RigId) {
        if self
            .cw_lease
            .as_ref()
            .is_some_and(|lease| &lease.rig_id == rig_id)
        {
            self.cw_lease = None;
        }
    }

    /// Sprawdza, czy wskazane radio może ubiegać się o nadawanie.
    pub fn can_request(&self, rig_id: &RigId) -> Result<(), TxArbiterError> {
        if let Some(owner) = self.active_cw_lease().map(|lease| lease.rig_id.clone())
            && &owner != rig_id
        {
            return Err(TxArbiterError::Busy {
                current_owner: owner,
            });
        }
        match &self.state {
            TxArbiterState::Idle => Ok(()),
            TxArbiterState::Requesting {
                rig_id: current, ..
            }
            | TxArbiterState::Releasing {
                rig_id: current, ..
            } => Err(TxArbiterError::Busy {
                current_owner: current.clone(),
            }),
            TxArbiterState::Owned { rig_id: owner, .. } => {
                if owner == rig_id {
                    // Już jest właścicielem
                    Ok(())
                } else {
                    Err(TxArbiterError::Busy {
                        current_owner: owner.clone(),
                    })
                }
            }
            TxArbiterState::Unknown { reason, .. } => Err(TxArbiterError::StateUnknown {
                reason: reason.clone(),
            }),
        }
    }

    /// Rozpoczyna procedurę żądania nadawania: przejście `Idle -> Requesting`.
    ///
    /// # Błędy
    /// Zwraca błąd, jeżeli arbiter nie znajduje się w stanie `Idle`.
    pub fn begin_request(
        &mut self,
        rig_id: RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        if let Some(owner) = self.active_cw_lease().map(|lease| lease.rig_id.clone())
            && owner != rig_id
        {
            return Err(TxArbiterError::Busy {
                current_owner: owner,
            });
        }
        match &self.state {
            TxArbiterState::Idle => {
                self.state = TxArbiterState::Requesting { rig_id, command_id };
                Ok(())
            }
            TxArbiterState::Requesting {
                rig_id: current, ..
            }
            | TxArbiterState::Owned {
                rig_id: current, ..
            }
            | TxArbiterState::Releasing {
                rig_id: current, ..
            } => Err(TxArbiterError::Busy {
                current_owner: current.clone(),
            }),
            TxArbiterState::Unknown { reason, .. } => Err(TxArbiterError::StateUnknown {
                reason: reason.clone(),
            }),
        }
    }

    /// Pomocnicza metoda żądania nadawania (synonim [`Self::begin_request`]).
    pub fn request_tx(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        self.begin_request(rig_id.clone(), command_id)
    }

    /// Potwierdza pomyślne załączenie PTT przez backend: przejście `Requesting -> Owned`.
    ///
    /// Wymaga, aby potwierdzenie dotyczyło dokładnie tego samego radia i tego samego polecenia.
    pub fn confirm_owned(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        match &self.state {
            TxArbiterState::Requesting {
                rig_id: req_rig,
                command_id: req_cmd,
            } if req_rig == rig_id && *req_cmd == command_id => {
                self.state = TxArbiterState::Owned {
                    rig_id: rig_id.clone(),
                    command_id,
                };
                Ok(())
            }
            other => Err(TxArbiterError::InvalidTransition {
                from: other.to_string(),
                to: format!("Owned({rig_id}, {command_id})"),
            }),
        }
    }

    /// Pomocnicza metoda potwierdzenia nadawania (synonim [`Self::confirm_owned`]).
    pub fn confirm_tx(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        self.confirm_owned(rig_id, command_id)
    }

    /// Odrzuca żądanie nadawania (np. odmowa backendu): przejście `Requesting -> Idle`.
    pub fn reject_request(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        match &self.state {
            TxArbiterState::Requesting {
                rig_id: req_rig,
                command_id: req_cmd,
            } if req_rig == rig_id && *req_cmd == command_id => {
                self.state = TxArbiterState::Idle;
                Ok(())
            }
            other => Err(TxArbiterError::InvalidTransition {
                from: other.to_string(),
                to: "Idle".to_string(),
            }),
        }
    }

    /// Rozpoczyna zwalnianie nadawania przez właściciela: przejście `Owned -> Releasing`.
    pub fn begin_release(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        match &self.state {
            TxArbiterState::Owned { rig_id: owner, .. } if owner == rig_id => {
                self.state = TxArbiterState::Releasing {
                    rig_id: rig_id.clone(),
                    command_id,
                };
                Ok(())
            }
            TxArbiterState::Owned { rig_id: owner, .. } => Err(TxArbiterError::OwnerMismatch {
                expected: owner.clone(),
                actual: Some(rig_id.clone()),
            }),
            other => Err(TxArbiterError::OwnerMismatch {
                expected: match other {
                    TxArbiterState::Requesting { rig_id: r, .. }
                    | TxArbiterState::Releasing { rig_id: r, .. } => r.clone(),
                    _ => rig_id.clone(),
                },
                actual: Some(rig_id.clone()),
            }),
        }
    }

    /// Pomocnicza metoda rozpoczęcia zwalniania nadawania (synonim [`Self::begin_release`]).
    pub fn request_release(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        self.begin_release(rig_id, command_id)
    }

    /// Potwierdza zakończenie nadawania i powrót radia do stanu RX: przejście `Releasing -> Idle`.
    pub fn confirm_release(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
    ) -> Result<(), TxArbiterError> {
        match &self.state {
            TxArbiterState::Releasing {
                rig_id: rel_rig,
                command_id: rel_cmd,
            } if rel_rig == rig_id && *rel_cmd == command_id => {
                self.state = TxArbiterState::Idle;
                Ok(())
            }
            other => Err(TxArbiterError::InvalidTransition {
                from: other.to_string(),
                to: "Idle".to_string(),
            }),
        }
    }

    /// Aplikuje wynik polecenia PTT z zachowaniem rygorów bezpieczeństwa (ETAP 5).
    pub fn apply_ptt_outcome(
        &mut self,
        rig_id: &RigId,
        command_id: RigCommandId,
        outcome: PttCommandOutcome,
    ) -> Result<(), TxArbiterError> {
        match (&self.state, outcome) {
            (
                TxArbiterState::Requesting {
                    rig_id: req_rig,
                    command_id: req_cmd,
                },
                PttCommandOutcome::ConfirmedTx,
            ) if req_rig == rig_id && *req_cmd == command_id => {
                self.state = TxArbiterState::Owned {
                    rig_id: rig_id.clone(),
                    command_id,
                };
                self.generation += 1;
                Ok(())
            }
            (
                TxArbiterState::Requesting {
                    rig_id: req_rig,
                    command_id: req_cmd,
                },
                PttCommandOutcome::Rejected,
            ) if req_rig == rig_id && *req_cmd == command_id => {
                self.state = TxArbiterState::Idle;
                self.generation += 1;
                Ok(())
            }
            (
                TxArbiterState::Requesting {
                    rig_id: req_rig,
                    command_id: req_cmd,
                },
                PttCommandOutcome::Unconfirmed,
            ) if req_rig == rig_id && *req_cmd == command_id => {
                self.set_unknown(Some(rig_id.clone()), TxUnknownReason::UnconfirmedState);
                Err(TxArbiterError::StateUnknown {
                    reason: TxUnknownReason::UnconfirmedState,
                })
            }
            (
                TxArbiterState::Releasing {
                    rig_id: rel_rig,
                    command_id: rel_cmd,
                },
                PttCommandOutcome::ConfirmedRx,
            ) if rel_rig == rig_id && *rel_cmd == command_id => {
                self.state = TxArbiterState::Idle;
                self.generation += 1;
                Ok(())
            }
            (
                TxArbiterState::Releasing {
                    rig_id: rel_rig,
                    command_id: rel_cmd,
                },
                PttCommandOutcome::Unconfirmed,
            ) if rel_rig == rig_id && *rel_cmd == command_id => {
                self.set_unknown(Some(rig_id.clone()), TxUnknownReason::UnconfirmedState);
                Err(TxArbiterError::StateUnknown {
                    reason: TxUnknownReason::UnconfirmedState,
                })
            }
            (other, _) => Err(TxArbiterError::InvalidTransition {
                from: other.to_string(),
                to: format!("Outcome({outcome:?})"),
            }),
        }
    }

    /// Wymusza przejście do stanu `Unknown` w przypadku timeoutu, zerwania transportu lub błędu I/O.
    pub fn set_unknown(&mut self, rig_id: Option<RigId>, reason: TxUnknownReason) {
        let redacted_reason = match reason {
            TxUnknownReason::BackendError(msg) => {
                TxUnknownReason::BackendError(redact_sensitive_info(&msg))
            }
            other => other,
        };
        self.state = TxArbiterState::Unknown {
            rig_id,
            reason: redacted_reason,
        };
        self.unknown_since = Some(tokio::time::Instant::now());
        self.generation += 1;
    }

    /// Oznacza stan jako nieznany (synonim [`Self::set_unknown`]).
    pub fn mark_unknown(&mut self, rig_id: Option<RigId>, reason: TxUnknownReason) {
        self.set_unknown(rig_id, reason);
    }

    /// Sprawdza, czy arbiter znajduje się w stanie Unknown.
    pub fn is_unknown(&self) -> bool {
        matches!(self.state, TxArbiterState::Unknown { .. })
    }

    /// Obsługuje awarię lub rozłączenie sesji wskazanego radia.
    ///
    /// Jeżeli uszkodzona sesja brała udział w procedurze TX (`Requesting`, `Owned`, `Releasing`),
    /// arbiter natychmiast przechodzi w stan `Unknown`, blokując pozostałe sesje do czasu resynchronizacji.
    pub fn handle_session_failure(&mut self, failed_rig_id: &RigId, reason_desc: &str) {
        let involved = match &self.state {
            TxArbiterState::Requesting { rig_id, .. }
            | TxArbiterState::Owned { rig_id, .. }
            | TxArbiterState::Releasing { rig_id, .. }
            | TxArbiterState::Unknown {
                rig_id: Some(rig_id),
                ..
            } => rig_id == failed_rig_id,
            _ => false,
        };

        if involved {
            self.set_unknown(
                Some(failed_rig_id.clone()),
                TxUnknownReason::BackendError(reason_desc.to_string()),
            );
        }
    }

    /// Resynchronizuje arbiter bezpośrednio do stanu Idle.
    pub fn resync_to_idle(&mut self) {
        self.state = TxArbiterState::Idle;
        self.unknown_since = None;
        self.generation += 1;
    }

    /// Zdejmuje `Unknown` decyzją operatora: jedyne wyjście bez odczytu RX z radia (`3.14`).
    ///
    /// Potwierdzone muszą być dokładnie te radia, których dotyczy stan: wskazane radio albo,
    /// gdy żadne nie jest wskazane, każdy nadajnik stacji (`transmitters`). Zmiana stanu od
    /// chwili, którą operator widział, unieważnia potwierdzenie. Warunki zależne od radia
    /// (próba OFF, świeży odczyt TX) sprawdza `RigHub::confirm_receive_by_operator`.
    pub fn confirm_receive_by_operator(
        &mut self,
        confirmation: &OperatorRxConfirmation,
        transmitters: &BTreeSet<RigId>,
    ) -> Result<(), TxArbiterError> {
        let TxArbiterState::Unknown { rig_id, .. } = &self.state else {
            return Err(TxArbiterError::InvalidTransition {
                from: self.state.to_string(),
                to: "Idle (operator)".to_string(),
            });
        };
        if confirmation.generation != self.generation {
            return Err(TxArbiterError::ResyncFailed(
                "stan TX zmienił się od chwili, którą widział operator".to_string(),
            ));
        }
        let suspects = rig_id.as_ref().map_or_else(
            || transmitters.clone(),
            |rig_id| BTreeSet::from([rig_id.clone()]),
        );
        if suspects.is_empty() || confirmation.rigs != suspects {
            return Err(TxArbiterError::ResyncFailed(
                "potwierdzenie nie dotyczy dokładnie tych radii, których stan jest nieznany"
                    .to_string(),
            ));
        }
        self.state = TxArbiterState::Idle;
        self.unknown_since = None;
        self.generation += 1;
        Ok(())
    }

    /// Resynchronizuje arbiter ze stanu `Unknown` do `Idle` z weryfikacją świeżości pomiaru RX (ETAP 6).
    ///
    /// Przejście jest dozwolone wyłącznie wtedy, gdy:
    /// 1. Radio jest osiągalne i dostarczyło świeży, jednoznaczny stan RX (`rx_confirmed == true`),
    /// 2. Jeżeli stan `Unknown` wskazywał konkretne radio, `confirmed_rig_id` musi odpowiadać temu radiu,
    /// 3. Pomiar RX (`observation_time`) nastąpił PO wejściu w stan `Unknown` (brak stale cache),
    /// 4. Brak potwierdzonego stanu TX na którymkolwiek radiu.
    ///
    /// W przypadku niespełnienia kryteriów stan `Unknown` pozostaje nienaruszony.
    pub fn resync_with_fresh_audit(
        &mut self,
        confirmed_rig_id: &RigId,
        rx_confirmed: bool,
        observation_time: Option<tokio::time::Instant>,
    ) -> Result<(), TxArbiterError> {
        match &self.state {
            TxArbiterState::Idle => Ok(()),
            TxArbiterState::Unknown {
                rig_id: maybe_target,
                ..
            } => {
                if let Some(target) = maybe_target
                    && target != confirmed_rig_id
                {
                    return Err(TxArbiterError::ResyncFailed(format!(
                        "resynchronizacja dotyczy radia '{confirmed_rig_id}', a stan Unknown zarejestrowano dla '{target}'"
                    )));
                }

                if !rx_confirmed {
                    return Err(TxArbiterError::ResyncFailed(
                        "brak jednoznacznego potwierdzenia stanu RX dla radia".to_string(),
                    ));
                }

                // Weryfikacja świeżości pomiaru: observation_time musi być PO wejściu w Unknown
                if let (Some(unknown_t), Some(obs_t)) = (self.unknown_since, observation_time) {
                    if obs_t < unknown_t {
                        return Err(TxArbiterError::ResyncFailed(
                            "pomiar RX wykonany przed wejściem w stan Unknown (nieświeży stan)"
                                .to_string(),
                        ));
                    }
                } else if self.unknown_since.is_some() && observation_time.is_none() {
                    return Err(TxArbiterError::ResyncFailed(
                        "brak znacznika czasu pomiaru RX po wejściu w stan Unknown".to_string(),
                    ));
                }

                self.state = TxArbiterState::Idle;
                self.unknown_since = None;
                self.generation += 1;
                Ok(())
            }
            other => Err(TxArbiterError::ResyncFailed(format!(
                "resynchronizacja ze stanu '{other}' nie jest dozwolona (dozwolona wyłącznie z Unknown)"
            ))),
        }
    }

    /// Resynchronizuje arbiter ze stanu `Unknown` do `Idle` z weryfikacją stanu RX.
    pub fn resync_with_audit(
        &mut self,
        confirmed_rig_id: &RigId,
        rx_confirmed: bool,
    ) -> Result<(), TxArbiterError> {
        self.resync_with_fresh_audit(
            confirmed_rig_id,
            rx_confirmed,
            Some(tokio::time::Instant::now()),
        )
    }

    /// Sprawdza, czy wskazanemu radiu wolno wysłać awaryjne PTT OFF bez własności TX.
    ///
    /// Awaryjne zwolnienie jest dozwolone, gdy arbiter nie ma potwierdzonego właściciela
    /// innego radia: w stanie `Requesting`/`Releasing` dla tego samego radia oraz w stanie
    /// `Unknown` (także bez wskazanego radia). W stanach `Idle` i `Owned` innego radia
    /// zwolnienie nie jest wysyłane, aby nie odkluczyć nadajnika innego radia.
    pub fn allows_emergency_release(&self, rig_id: &RigId) -> bool {
        match &self.state {
            TxArbiterState::Requesting { rig_id: target, .. }
            | TxArbiterState::Releasing { rig_id: target, .. } => target == rig_id,
            TxArbiterState::Unknown { rig_id: target, .. } => {
                target.as_ref().is_none_or(|current| current == rig_id)
            }
            TxArbiterState::Idle | TxArbiterState::Owned { .. } => false,
        }
    }

    /// Anuluje bieżące żądanie PTT (`Requesting`) dla wskazanego radia po potwierdzonym RX.
    pub fn cancel_requesting(&mut self, rig_id: &RigId) -> Result<(), TxArbiterError> {
        match &self.state {
            TxArbiterState::Requesting {
                rig_id: req_rig, ..
            } if req_rig == rig_id => {
                self.state = TxArbiterState::Idle;
                self.generation += 1;
                Ok(())
            }
            other => Err(TxArbiterError::InvalidTransition {
                from: other.to_string(),
                to: "Idle (cancel_requesting)".to_string(),
            }),
        }
    }

    /// Zwraca radio, które należy bezpiecznie odkluczyć w trakcie procedury shutdown.
    ///
    /// Obejmuje `Owned`, `Requesting`, `Releasing` oraz `Unknown` ze wskazanym radiem,
    /// ponieważ w tych stanach nadajnik może być załączony. Dla `Unknown` bez wskazanego
    /// radia należy sprawdzić [`Self::requires_broadcast_emergency_release`].
    pub fn emergency_release_target(&self) -> Option<RigId> {
        let from_state = match &self.state {
            TxArbiterState::Owned { rig_id, .. }
            | TxArbiterState::Requesting { rig_id, .. }
            | TxArbiterState::Releasing { rig_id, .. } => Some(rig_id.clone()),
            TxArbiterState::Unknown { rig_id, .. } => rig_id.clone(),
            TxArbiterState::Idle => None,
        };
        from_state.or_else(|| self.active_cw_lease().map(|lease| lease.rig_id.clone()))
    }

    /// Czy stan arbitra wymaga awaryjnego PTT OFF na wszystkich podłączonych nadajnikach
    /// (`Unknown` bez wskazanego konkretnego radia).
    pub fn requires_broadcast_emergency_release(&self) -> bool {
        matches!(self.state, TxArbiterState::Unknown { rig_id: None, .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f18_redact_sensitive_info_never_panics_on_length_expanding_utf8() {
        // U+0130 ('İ', 2 bytes) lowercases to "i\u{307}" (3 bytes);
        // U+023A ('Ⱥ', 2 bytes) lowercases to 'ⱥ' (3 bytes).
        let msg = "İİİȺȺȺ Zażółć gęślą jaźń Привет 🛰️ PASSWORD=TajneHaslo123&TOKEN:sekret_İ_Ⱥ_🚀 api_key=klucz999 Bearer SuperToken_żółć";
        let redacted = redact_sensitive_info(msg);
        assert!(
            !redacted.contains("TajneHaslo123"),
            "password must be redacted: {redacted}"
        );
        assert!(
            !redacted.contains("sekret_İ_Ⱥ_🚀"),
            "token with multibyte UTF-8 must be redacted: {redacted}"
        );
        assert!(
            !redacted.contains("klucz999"),
            "api_key must be redacted: {redacted}"
        );
        assert!(
            !redacted.contains("SuperToken_żółć"),
            "bearer token must be redacted: {redacted}"
        );
        assert_eq!(
            redacted,
            "İİİȺȺȺ Zażółć gęślą jaźń Привет 🛰️ PASSWORD=[REDACTED]&TOKEN:[REDACTED] api_key=[REDACTED] Bearer [REDACTED]"
        );
    }

    #[test]
    fn f18_redact_sensitive_info_handles_multibyte_secrets_at_boundaries() {
        for input in [
            "İpassword=ąćęłńóśźż",
            "ȺTOKEN:приветмир;dalej=İ",
            "🚀Bearer 🛰️📡📻\nkoniec",
            "İȺİapi_key=żółć\"po",
            "password=",
            "İİİpassword=",
        ] {
            let out = redact_sensitive_info(input);
            assert!(out.contains("[REDACTED]"), "missing redaction for {input}");
        }
    }

    #[test]
    fn emergency_release_is_limited_to_unowned_states() {
        let rig = RigId::new("RIG_A").unwrap();
        let other = RigId::new("RIG_B").unwrap();
        let mut arbiter = TxArbiter::new();

        assert!(!arbiter.allows_emergency_release(&rig));
        assert_eq!(arbiter.emergency_release_target(), None);

        arbiter.request_tx(&rig, RigCommandId::new(1)).unwrap();
        assert!(arbiter.allows_emergency_release(&rig));
        assert!(!arbiter.allows_emergency_release(&other));
        assert_eq!(arbiter.emergency_release_target().as_ref(), Some(&rig));

        arbiter.confirm_tx(&rig, RigCommandId::new(1)).unwrap();
        assert!(!arbiter.allows_emergency_release(&rig));
        assert_eq!(arbiter.emergency_release_target().as_ref(), Some(&rig));

        arbiter.begin_release(&rig, RigCommandId::new(2)).unwrap();
        assert!(arbiter.allows_emergency_release(&rig));
        assert_eq!(arbiter.emergency_release_target().as_ref(), Some(&rig));

        arbiter.set_unknown(Some(other.clone()), TxUnknownReason::Timeout);
        assert!(arbiter.allows_emergency_release(&other));
        assert!(!arbiter.allows_emergency_release(&rig));
        assert_eq!(arbiter.emergency_release_target().as_ref(), Some(&other));

        arbiter.set_unknown(None, TxUnknownReason::Timeout);
        assert!(arbiter.allows_emergency_release(&rig));
        assert!(arbiter.allows_emergency_release(&other));
        assert_eq!(arbiter.emergency_release_target(), None);
        assert!(arbiter.requires_broadcast_emergency_release());

        arbiter.resync_to_idle();
        assert!(!arbiter.requires_broadcast_emergency_release());

        arbiter
            .begin_request(rig.clone(), RigCommandId::new(10))
            .unwrap();
        assert!(arbiter.cancel_requesting(&other).is_err());
        assert!(arbiter.cancel_requesting(&rig).is_ok());
        assert_eq!(arbiter.state(), &TxArbiterState::Idle);
    }

    #[test]
    fn cw_lease_blocks_ptt_and_other_rigs() {
        let rig = RigId::new("RIG_CW").unwrap();
        let other = RigId::new("RIG_OTHER").unwrap();
        let mut arbiter = TxArbiter::new();

        arbiter
            .begin_cw(&rig, std::time::Duration::from_secs(30))
            .unwrap();
        assert_eq!(arbiter.cw_lease_rig(), Some(&rig));
        assert!(
            arbiter
                .begin_request(other.clone(), RigCommandId::new(1))
                .is_err()
        );
        assert!(
            arbiter
                .begin_cw(&other, std::time::Duration::from_secs(5))
                .is_err()
        );
        assert_eq!(arbiter.emergency_release_target().as_ref(), Some(&rig));

        arbiter.end_cw(&rig);
        assert_eq!(arbiter.cw_lease_rig(), None);
        assert!(arbiter.begin_request(other, RigCommandId::new(2)).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn cw_lease_expires_without_stop() {
        let rig = RigId::new("RIG_CW_EXPIRY").unwrap();
        let other = RigId::new("RIG_CW_OTHER").unwrap();
        let mut arbiter = TxArbiter::new();

        arbiter
            .begin_cw(&rig, std::time::Duration::from_secs(5))
            .unwrap();
        tokio::time::advance(std::time::Duration::from_secs(6)).await;

        assert_eq!(arbiter.cw_lease_rig(), None);
        assert!(arbiter.begin_request(other, RigCommandId::new(3)).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn next_cw_texts_of_the_same_rig_add_up_in_the_lease() {
        let rig = RigId::new("RIG_CW_EXTEND").unwrap();
        let other = RigId::new("RIG_CW_EXTEND_OTHER").unwrap();
        let mut arbiter = TxArbiter::new();

        arbiter
            .begin_cw(&rig, std::time::Duration::from_secs(60))
            .unwrap();
        arbiter
            .begin_cw(&rig, std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            arbiter.cw_lease_remaining(),
            Some(std::time::Duration::from_secs(62))
        );

        tokio::time::advance(std::time::Duration::from_secs(61)).await;
        assert_eq!(arbiter.cw_lease_rig(), Some(&rig));
        assert!(
            arbiter
                .begin_request(other.clone(), RigCommandId::new(4))
                .is_err()
        );

        arbiter
            .begin_cw(&rig, std::time::Duration::from_secs(120))
            .unwrap();
        assert_eq!(
            arbiter.cw_lease_remaining(),
            Some(std::time::Duration::from_secs(121))
        );

        // Tekst, który nie mieści się w dozwolonym czasie, nie zmienia dzierżawy.
        let refused = arbiter.begin_cw(&rig, CW_KEYING_MAX);
        assert_eq!(
            refused,
            Err(TxArbiterError::CwTooLong {
                rig_id: rig.clone()
            })
        );
        // Tekst, który nie doszedł do radia, zabiera tylko swój czas.
        arbiter.undo_cw(&rig, std::time::Duration::from_secs(120));
        assert_eq!(
            arbiter.cw_lease_remaining(),
            Some(std::time::Duration::from_secs(1))
        );
        // Wolniejsze nadawanie wydłuża dzierżawę, a szybsze jej nie skraca.
        arbiter.stretch_cw(&rig, std::time::Duration::from_secs(9));
        arbiter.stretch_cw(&rig, std::time::Duration::from_secs(3));
        assert_eq!(
            arbiter.cw_lease_remaining(),
            Some(std::time::Duration::from_secs(9))
        );
        arbiter.undo_cw(&rig, std::time::Duration::from_secs(20));
        assert_eq!(arbiter.cw_lease_rig(), None);
    }
}
