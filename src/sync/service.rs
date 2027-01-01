// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Typy usług synchronizacji, stanu i zdarzeń (`src/sync/service.rs`).

use super::catchup::HeldQso;
use super::error::SyncError;
use super::protocol::{JournalTag, ProposedChange};
use crate::core::i18n::Msg;
use crate::core::qso::{QsoIdentity, QsoRecord};

/// Rola węzła w synchronizacji Multi-Op (Host lub Peer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncRole {
    Host { port: u16 },
    Peer { host: String, port: u16 },
}

/// Konfiguracja usługi synchronizacji.
#[derive(Clone, PartialEq, Eq)]
pub struct SyncConfig {
    pub role: SyncRole,
    pub secret: String,
    pub station: String,
    pub journal: String,
}

impl std::fmt::Debug for SyncConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SyncConfig")
            .field("role", &self.role)
            .field("secret", &"<redacted>")
            .field("station", &self.station)
            .field("journal", &self.journal)
            .finish()
    }
}

/// Stan maszyny stanów synchronizacji.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncState {
    Starting,
    Listening,
    Connected,
    Reconnecting,
    Failed,
}

/// Status operacyjny synchronizacji przekazywany do GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatus {
    pub state: SyncState,
    pub peers: usize,
}

/// Zdarzenie podsystemu synchronizacji odbierane przez pętlę zdarzeń aplikacji.
#[derive(Debug)]
pub enum SyncEvent {
    Status(SyncStatus),
    IncomingQso(Box<QsoRecord>),
    CatchUpApplied {
        inserted: usize,
    },
    /// Pobrane QSO, na które operator ma spojrzeć: zapisane mimo podobnego i niezapisane.
    CatchUpDoubts {
        similar: usize,
        rejected: usize,
    },
    /// Stacja ma QSO, które tu usunięto albo zmieniono. Bez decyzji operatora nic nie wraca.
    Held {
        station: String,
        items: Vec<HeldQso>,
    },
    /// Stacja poprawiła albo usunęła QSO; liczba to `id` własnego QSO.
    Proposed {
        station: String,
        items: Vec<(i64, ProposedChange)>,
    },
    /// Stacja cofnęła usunięcie tych QSO: jej wcześniejsze propozycje usunięcia są nieaktualne.
    Restored {
        station: String,
        identities: Vec<QsoIdentity>,
    },
    /// Stacja pracuje w tym samym dzienniku, także gdy wcześniej pracowała w innym.
    SameJournal {
        station: String,
    },
    /// Stacja pracuje w innym dzienniku i jej QSO nie są zapisywane.
    OtherJournal {
        station: String,
        theirs: JournalTag,
        ours: JournalTag,
    },
    Log(Msg),
    Error(SyncError),
}

use super::host::SyncHost;
use super::peer::SyncPeer;
use super::shared::SyncShared;
use super::store::SyncStore;
use std::net::SocketAddr;
use std::sync::Arc;

enum ServiceBackend {
    Host(SyncHost),
    Peer(SyncPeer),
}

/// Usługa zarządzająca cyklem życia węzła synchronizacji Multi-Op (Host lub Peer).
pub struct SyncService {
    backend: Option<ServiceBackend>,
    shared: Arc<SyncShared>,
    _runtime: Option<Arc<tokio::runtime::Runtime>>,
}

impl SyncService {
    /// Uruchamia usługę synchronizacji zgodnie z przekazaną konfiguracją.
    pub fn start(
        config: SyncConfig,
        store: Arc<dyn SyncStore>,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Result<Self, SyncError> {
        let journal = JournalTag::unnamed(&config.journal);
        Self::start_in(journal, config, store, events)
    }

    /// Jak [`Self::start`], z nazwą dziennika, którą zobaczy operator drugiej stacji.
    pub fn start_in(
        journal: JournalTag,
        config: SyncConfig,
        store: Arc<dyn SyncStore>,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Result<Self, SyncError> {
        if config.secret.trim().is_empty() {
            return Err(SyncError::SecretRequired);
        }
        if journal.id.trim().is_empty() {
            return Err(SyncError::JournalRequired);
        }

        let station = if config.station.trim().is_empty() {
            "UNKNOWN".to_string()
        } else {
            config.station.trim().to_uppercase()
        };

        let shared = SyncShared::new(journal);

        let runtime_holder = if tokio::runtime::Handle::try_current().is_err() {
            Some(Arc::new(
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| SyncError::Io(e.to_string()))?,
            ))
        } else {
            None
        };
        let _guard = runtime_holder.as_ref().map(|rt| rt.enter());

        let backend = match config.role {
            SyncRole::Host { port } => {
                let std_listener = std::net::TcpListener::bind(format!("0.0.0.0:{port}"))
                    .map_err(|e| SyncError::Io(e.to_string()))?;
                std_listener
                    .set_nonblocking(true)
                    .map_err(|e| SyncError::Io(e.to_string()))?;
                let host = SyncHost::from_std_listener(
                    std_listener,
                    station,
                    config.secret,
                    Some(shared.clone()),
                    Some(store),
                    events,
                )?;
                ServiceBackend::Host(host)
            }
            SyncRole::Peer { host, port } => {
                if host.trim().is_empty() {
                    return Err(SyncError::HostRequired);
                }
                let target = format!("{}:{port}", host.trim());
                let peer = SyncPeer::start_with_target(
                    target,
                    station,
                    config.secret,
                    Some(shared.clone()),
                    Some(store),
                    events,
                );
                ServiceBackend::Peer(peer)
            }
        };

        Ok(Self {
            backend: Some(backend),
            shared,
            _runtime: runtime_holder,
        })
    }

    /// Retransmituje lokalne QSO do sieci Multi-Op.
    pub fn broadcast(&self, qso: &QsoRecord) {
        match &self.backend {
            Some(ServiceBackend::Host(h)) => {
                h.broadcast_qso(qso.clone());
            }
            Some(ServiceBackend::Peer(p)) => {
                let _ = p.broadcast_qso(qso.clone());
            }
            None => {}
        }
    }

    /// Operator zmienił aktywny dziennik: stacje łączą się od nowa i synchronizują nowy.
    pub fn set_journal(&self, journal: JournalTag) {
        self.shared.set_journal(journal);
    }

    /// Synchronizowany dziennik.
    #[must_use]
    pub fn journal(&self) -> JournalTag {
        self.shared.journal()
    }

    /// Operator zapisuje QSO z dziennika `theirs` innych stacji w swoim aktywnym.
    pub fn join_journal(&self, theirs: &str) {
        self.shared.join(theirs);
    }

    /// Proponuje innym stacjom poprawkę albo usunięcie QSO.
    pub fn propose(&self, changes: Vec<ProposedChange>) {
        match &self.backend {
            Some(ServiceBackend::Host(h)) => h.propose(changes),
            Some(ServiceBackend::Peer(p)) => p.propose(changes),
            None => {}
        }
    }

    /// Pobiera ze stacji QSO usunięte albo zmienione u siebie. Gdy stacja jest rozłączona,
    /// przyjdą po jej powrocie, a gdy próśb jest za dużo naraz, po ponownym połączeniu.
    pub fn fetch(&self, station: &str, identities: &[QsoIdentity]) {
        self.shared.approve(identities);
        let asked = match &self.backend {
            Some(ServiceBackend::Host(h)) => h.request(station, identities),
            Some(ServiceBackend::Peer(p)) => p.request(identities),
            None => true,
        };
        if !asked {
            self.shared.restart();
        }
    }

    /// Zatrzymuje działanie usługi synchronizacji i zwalnia zasoby (idempotentne).
    pub fn stop(&mut self) {
        if let Some(backend) = self.backend.take() {
            match backend {
                ServiceBackend::Host(mut h) => h.stop(),
                ServiceBackend::Peer(mut p) => p.stop(),
            }
        }
    }

    /// Zwraca lokalny adres gniazda TCP (gdy usługa działa w roli Hosta).
    pub fn local_addr(&self) -> Option<SocketAddr> {
        match &self.backend {
            Some(ServiceBackend::Host(h)) => Some(h.local_addr()),
            _ => None,
        }
    }
}

impl Drop for SyncService {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_services_debug_redacts_all_secrets() {
        let cfg = SyncConfig {
            role: SyncRole::Peer {
                host: "127.0.0.1".into(),
                port: 7373,
            },
            secret: "TEST_SECRET_DO_NOT_USE_SYNC".into(),
            station: "SP6INA".into(),
            journal: "DEFAULT".into(),
        };

        let debug_out = format!("{cfg:?}");
        assert!(!debug_out.contains("TEST_SECRET_DO_NOT_USE_SYNC"));
        assert!(debug_out.contains("<redacted>"));
        assert!(debug_out.contains("SP6INA"));
        assert!(debug_out.contains("DEFAULT"));
    }
}
