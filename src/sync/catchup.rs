// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Mechanizm wyrównywania brakujących łączności Catch-Up (`src/sync/catchup.rs`).

use super::error::SyncError;
use super::protocol::{JournalTag, Message, ProposedChange};
use super::service::SyncEvent;
use super::session::SessionSender;
use super::shared::{SessionLink, SharedRemote, SyncShared};
use super::store::SyncStore;
use crate::core::database::departed::Departed;
use crate::core::i18n::{Msg, key};
use crate::core::qso::{QsoIdentity, QsoRecord};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

/// Docelowy maksymalny rozmiar porcji wiadomości w formacie JSON: 1 MiB (1 048 576 B).
/// Steruje grupowaniem wielu elementów (identyfikatorów QSO lub standardowych rekordów) w pojedynczą wiadomość.
pub const MAX_CHUNK_BYTES: usize = 1024 * 1024; // 1 MiB

/// Bezwzględny maksymalny dopuszczalny rozmiar pojedynczego rekordu QSO w formacie JSON: 6 MiB (6 291 456 B).
/// Rekord o rozmiarze powyżej 1 MiB i do 6 MiB jest legalnie przesyłany jako dedykowany, pojedynczy chunk
/// (\SINGLE_RECORD_EXCEPTION_IS_VALID\), ponieważ wraz z narzutem ramkowania (77-78 B) mieści się z dużym
/// zapasem w twardym limicie transportowym \MAX_FRAME_BYTES\ (8 MiB).
/// Rekordy przekraczające ten limit są odrzucane ze statusem \RecordTooLarge\ bez przerywania sesji.
pub const MAX_RECORD_BYTES: usize = 6 * 1024 * 1024; // 6 MiB

/// Najwięcej tożsamości QSO zbieranych z jednej serii `Inventory` albo `Request` (`10B.1h`,
/// `F-HIGH-15`). Ponad dwa razy więcej niż największy mierzony dziennik (500 tys. QSO).
pub const MAX_CATCHUP_IDENTITIES: usize = 1_000_000;

/// Najdłuższe oczekiwanie na miejsce w kolejce sesji dla jednej porcji Catch-Up.
pub const CATCHUP_SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Ile rekordów czyta z bazy jedno zapytanie przed wysłaniem; cały dziennik naraz zajmowałby
/// pamięć w kilku kopiach.
const RECORDS_BATCH: usize = 20_000;

/// Wysyła porcję, czekając na miejsce w kolejce sesji (z limitem czasu) zamiast ją gubić.
pub(super) async fn send_chunk(sender: &SessionSender, chunk: Message) -> Result<(), SyncError> {
    let sent = async {
        sender.has_room().await;
        sender.send(chunk).await
    };
    tokio::time::timeout(CATCHUP_SEND_TIMEOUT, sent)
        .await
        .map_err(|_| SyncError::Timeout)?
}

/// Dokłada porcję tożsamości do zbioru. Przekroczenie limitu czyści zbiór i jest błędem
/// protokołu: druga strona przysłała więcej, niż może mieć jeden dziennik.
fn accumulate(
    accum: &mut HashSet<QsoIdentity>,
    identities: Vec<QsoIdentity>,
    limit: usize,
) -> Result<(), SyncError> {
    if accum.len().saturating_add(identities.len()) > limit {
        accum.clear();
        accum.shrink_to_fit();
        return Err(SyncError::Deserialization(format!(
            "catch-up: more than {limit} QSO identities from the other station"
        )));
    }
    accum.extend(identities);
    Ok(())
}

#[cfg(test)]
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperationCounts {
    pub item_serializations: usize,
    pub empty_envelope_serializations: usize,
    pub final_chunk_serializations: usize,
    pub frame_encodings: usize,
    pub frame_encryptions: usize,
    pub validation_serializations: usize,
}

#[cfg(test)]
thread_local! {
    pub static OP_COUNTS: std::cell::Cell<OperationCounts> = const {
        std::cell::Cell::new(OperationCounts {
            item_serializations: 0,
            empty_envelope_serializations: 0,
            final_chunk_serializations: 0,
            frame_encodings: 0,
            frame_encryptions: 0,
            validation_serializations: 0,
        })
    };
}

#[cfg(test)]
pub fn reset_operation_counts() {
    OP_COUNTS.with(|c| c.set(OperationCounts::default()));
}

#[cfg(test)]
pub fn get_operation_counts() -> OperationCounts {
    OP_COUNTS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub fn inc_item_serialization() {
    OP_COUNTS.with(|c| {
        let mut v = c.get();
        v.item_serializations += 1;
        c.set(v);
    });
}

#[cfg(test)]
pub fn inc_empty_envelope_serialization() {
    OP_COUNTS.with(|c| {
        let mut v = c.get();
        v.empty_envelope_serializations += 1;
        c.set(v);
    });
}

#[cfg(test)]
pub fn inc_final_chunk_serialization() {
    OP_COUNTS.with(|c| {
        let mut v = c.get();
        v.final_chunk_serializations += 1;
        c.set(v);
    });
}

#[cfg(test)]
pub fn inc_frame_encoding() {
    OP_COUNTS.with(|c| {
        let mut v = c.get();
        v.frame_encodings += 1;
        c.set(v);
    });
}

#[cfg(test)]
pub fn inc_frame_encryption() {
    OP_COUNTS.with(|c| {
        let mut v = c.get();
        v.frame_encryptions += 1;
        c.set(v);
    });
}

#[cfg(test)]
pub fn inc_validation_serialization() {
    OP_COUNTS.with(|c| {
        let mut v = c.get();
        v.validation_serializations += 1;
        c.set(v);
    });
}

#[cfg(test)]
pub fn reset_serialization_count() {
    reset_operation_counts();
}

#[cfg(test)]
pub fn get_serialization_count() -> usize {
    let counts = get_operation_counts();
    counts.item_serializations + counts.empty_envelope_serializations
}

/// Dzieli listę tożsamości `QsoIdentity` na porcje `Message::Inventory` o rozmiarze <= 1 MiB JSON.
pub fn chunk_inventory(journal: &str, identities: &[QsoIdentity]) -> Vec<Message> {
    if identities.is_empty() {
        return vec![Message::Inventory {
            journal: journal.to_string(),
            identities: Vec::new(),
            last: true,
        }];
    }

    let empty_msg = Message::Inventory {
        journal: journal.to_string(),
        identities: Vec::new(),
        last: false,
    };
    let empty_size = {
        #[cfg(test)]
        inc_empty_envelope_serialization();
        serde_json::to_vec(&empty_msg).map_or(0, |v| v.len())
    };

    let mut chunks = Vec::new();
    let mut current = Vec::new();
    let mut current_size = empty_size;

    for id in identities {
        let id_size = {
            #[cfg(test)]
            inc_item_serialization();
            serde_json::to_vec(id).map_or(0, |v| v.len())
        };

        let added_size = if current.is_empty() {
            id_size
        } else {
            1 + id_size
        };

        if !current.is_empty() && current_size + added_size > MAX_CHUNK_BYTES {
            chunks.push(Message::Inventory {
                journal: journal.to_string(),
                identities: std::mem::take(&mut current),
                last: false,
            });
            current_size = empty_size;
        }

        let added_size = if current.is_empty() {
            id_size
        } else {
            1 + id_size
        };
        current.push(id.clone());
        current_size += added_size;

        if current_size > MAX_CHUNK_BYTES {
            chunks.push(Message::Inventory {
                journal: journal.to_string(),
                identities: std::mem::take(&mut current),
                last: false,
            });
            current_size = empty_size;
        }
    }

    if !current.is_empty() {
        chunks.push(Message::Inventory {
            journal: journal.to_string(),
            identities: current,
            last: true,
        });
    } else if let Some(Message::Inventory { last, .. }) = chunks.last_mut() {
        *last = true;
    }

    chunks
}

/// Dzieli listę tożsamości `QsoIdentity` na porcje `Message::Request` o rozmiarze <= 1 MiB JSON.
pub fn chunk_requests(identities: &[QsoIdentity]) -> Vec<Message> {
    if identities.is_empty() {
        return vec![Message::Request {
            identities: Vec::new(),
            last: true,
        }];
    }

    let empty_msg = Message::Request {
        identities: Vec::new(),
        last: false,
    };
    let empty_size = {
        #[cfg(test)]
        inc_empty_envelope_serialization();
        serde_json::to_vec(&empty_msg).map_or(0, |v| v.len())
    };

    let mut chunks = Vec::new();
    let mut current = Vec::new();
    let mut current_size = empty_size;

    for id in identities {
        let id_size = {
            #[cfg(test)]
            inc_item_serialization();
            serde_json::to_vec(id).map_or(0, |v| v.len())
        };

        let added_size = if current.is_empty() {
            id_size
        } else {
            1 + id_size
        };

        if !current.is_empty() && current_size + added_size > MAX_CHUNK_BYTES {
            chunks.push(Message::Request {
                identities: std::mem::take(&mut current),
                last: false,
            });
            current_size = empty_size;
        }

        let added_size = if current.is_empty() {
            id_size
        } else {
            1 + id_size
        };
        current.push(id.clone());
        current_size += added_size;

        if current_size > MAX_CHUNK_BYTES {
            chunks.push(Message::Request {
                identities: std::mem::take(&mut current),
                last: false,
            });
            current_size = empty_size;
        }
    }

    if !current.is_empty() {
        chunks.push(Message::Request {
            identities: current,
            last: true,
        });
    } else if let Some(Message::Request { last, .. }) = chunks.last_mut() {
        *last = true;
    }

    chunks
}

/// Dzieli listę rekordów `QsoRecord` na porcje `Message::Records` o rozmiarze <= 1 MiB JSON.
/// Rekordy przekraczające limit 6 MiB są pomijane i generują błąd/log bez przerywania synchronizacji.
pub fn chunk_records(
    records: &[QsoRecord],
    events: Option<&std::sync::mpsc::Sender<SyncEvent>>,
) -> Vec<Message> {
    if records.is_empty() {
        return vec![Message::Records {
            qsos: Vec::new(),
            last: true,
        }];
    }

    let empty_msg = Message::Records {
        qsos: Vec::new(),
        last: false,
    };
    let empty_size = {
        #[cfg(test)]
        inc_empty_envelope_serialization();
        serde_json::to_vec(&empty_msg).map_or(0, |v| v.len())
    };

    let mut chunks = Vec::new();
    let mut current = Vec::new();
    let mut current_size = empty_size;

    for rec in records {
        let rec_size = {
            #[cfg(test)]
            inc_item_serialization();
            serde_json::to_vec(rec).map_or(0, |v| v.len())
        };

        if rec_size > MAX_RECORD_BYTES {
            if let Some(tx) = events {
                let _ = tx.send(SyncEvent::Error(SyncError::RecordTooLarge {
                    size: rec_size,
                    limit: MAX_RECORD_BYTES,
                }));
                let _ = tx.send(SyncEvent::Log(Msg::new(
                    key::MULTIOP_ERROR_RECORD_TOO_LARGE,
                )));
            }
            continue;
        }

        let added_size = if current.is_empty() {
            rec_size
        } else {
            1 + rec_size
        };

        if !current.is_empty() && current_size + added_size > MAX_CHUNK_BYTES {
            chunks.push(Message::Records {
                qsos: std::mem::take(&mut current),
                last: false,
            });
            current_size = empty_size;
        }

        let added_size = if current.is_empty() {
            rec_size
        } else {
            1 + rec_size
        };
        current.push(rec.clone());
        current_size += added_size;

        if current_size > MAX_CHUNK_BYTES {
            chunks.push(Message::Records {
                qsos: std::mem::take(&mut current),
                last: false,
            });
            current_size = empty_size;
        }
    }

    if !current.is_empty() {
        chunks.push(Message::Records {
            qsos: current,
            last: true,
        });
    } else if let Some(Message::Records { last, .. }) = chunks.last_mut() {
        *last = true;
    } else {
        chunks.push(Message::Records {
            qsos: Vec::new(),
            last: true,
        });
    }

    chunks
}

#[cfg(test)]
pub fn chunk_inventory_reference(journal: &str, identities: &[QsoIdentity]) -> Vec<Message> {
    if identities.is_empty() {
        return vec![Message::Inventory {
            journal: journal.to_string(),
            identities: Vec::new(),
            last: true,
        }];
    }

    let mut chunks = Vec::new();
    let mut current = Vec::new();

    for id in identities {
        current.push(id.clone());
        let msg = Message::Inventory {
            journal: journal.to_string(),
            identities: current.clone(),
            last: false,
        };
        if serde_json::to_vec(&msg).map_or(0, |v| v.len()) > MAX_CHUNK_BYTES {
            current.pop();
            if !current.is_empty() {
                chunks.push(Message::Inventory {
                    journal: journal.to_string(),
                    identities: std::mem::take(&mut current),
                    last: false,
                });
            }
            current.push(id.clone());
        }
    }

    if !current.is_empty() {
        chunks.push(Message::Inventory {
            journal: journal.to_string(),
            identities: current,
            last: true,
        });
    } else if let Some(Message::Inventory { last, .. }) = chunks.last_mut() {
        *last = true;
    }

    chunks
}

#[cfg(test)]
pub fn chunk_requests_reference(identities: &[QsoIdentity]) -> Vec<Message> {
    if identities.is_empty() {
        return vec![Message::Request {
            identities: Vec::new(),
            last: true,
        }];
    }

    let mut chunks = Vec::new();
    let mut current = Vec::new();

    for id in identities {
        current.push(id.clone());
        let msg = Message::Request {
            identities: current.clone(),
            last: false,
        };
        if serde_json::to_vec(&msg).map_or(0, |v| v.len()) > MAX_CHUNK_BYTES {
            current.pop();
            if !current.is_empty() {
                chunks.push(Message::Request {
                    identities: std::mem::take(&mut current),
                    last: false,
                });
            }
            current.push(id.clone());
        }
    }

    if !current.is_empty() {
        chunks.push(Message::Request {
            identities: current,
            last: true,
        });
    } else if let Some(Message::Request { last, .. }) = chunks.last_mut() {
        *last = true;
    }

    chunks
}

#[cfg(test)]
pub fn chunk_records_reference(
    records: &[QsoRecord],
    events: Option<&std::sync::mpsc::Sender<SyncEvent>>,
) -> Vec<Message> {
    if records.is_empty() {
        return vec![Message::Records {
            qsos: Vec::new(),
            last: true,
        }];
    }

    let mut chunks = Vec::new();
    let mut current = Vec::new();

    for rec in records {
        let rec_size = serde_json::to_vec(rec).map_or(0, |v| v.len());
        if rec_size > MAX_RECORD_BYTES {
            if let Some(tx) = events {
                let _ = tx.send(SyncEvent::Error(SyncError::RecordTooLarge {
                    size: rec_size,
                    limit: MAX_RECORD_BYTES,
                }));
                let _ = tx.send(SyncEvent::Log(Msg::new(
                    key::MULTIOP_ERROR_RECORD_TOO_LARGE,
                )));
            }
            continue;
        }

        current.push(rec.clone());
        let msg = Message::Records {
            qsos: current.clone(),
            last: false,
        };
        if serde_json::to_vec(&msg).map_or(0, |v| v.len()) > MAX_CHUNK_BYTES {
            current.pop();
            if !current.is_empty() {
                chunks.push(Message::Records {
                    qsos: std::mem::take(&mut current),
                    last: false,
                });
            }
            current.push(rec.clone());
        }
    }

    if !current.is_empty() {
        chunks.push(Message::Records {
            qsos: current,
            last: true,
        });
    } else if let Some(Message::Records { last, .. }) = chunks.last_mut() {
        *last = true;
    } else {
        chunks.push(Message::Records {
            qsos: Vec::new(),
            last: true,
        });
    }

    chunks
}

/// Porcje propozycji zmian; propozycja większa niż rekord, który można wysłać, jest pomijana.
pub fn chunk_proposals(changes: Vec<ProposedChange>) -> Vec<Message> {
    let mut chunks = Vec::new();
    let mut current = Vec::new();
    let mut current_size = 0;
    for change in changes {
        let size = serde_json::to_vec(&change).map_or(usize::MAX, |json| json.len());
        if size > MAX_RECORD_BYTES {
            continue;
        }
        if current_size + size > MAX_CHUNK_BYTES && !current.is_empty() {
            chunks.push(Message::Proposal {
                changes: std::mem::take(&mut current),
            });
            current_size = 0;
        }
        current_size += size;
        current.push(change);
    }
    if !current.is_empty() {
        chunks.push(Message::Proposal { changes: current });
    }
    chunks
}

/// QSO innej stacji, którego program nie pobrał, bo operator je u siebie usunął albo zmienił.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldQso {
    pub identity: QsoIdentity,
    pub why: Departed,
}

/// Zapisana porcja QSO.
pub struct TakenRecords {
    pub inserted: usize,
    /// QSO bez tych, które czekają na decyzję.
    pub accepted: Vec<QsoRecord>,
}

/// Zarządca stanu procedury Catch-Up dla pojedynczej sesji połączenia.
pub struct CatchUpHandler {
    link: SessionLink,
    store: Arc<dyn SyncStore>,
    peer_inventory_accum: HashSet<QsoIdentity>,
    peer_inventory_complete: bool,
    peer_requests_accum: HashSet<QsoIdentity>,
    peer_requests_complete: bool,
    identity_limit: usize,
    /// QSO, o które ta stacja poprosiła; reszta przychodzi od innych stacji przez Hosta.
    requested: Arc<Mutex<HashSet<QsoIdentity>>>,
    /// Nowe wersje QSO, które druga stacja dostała jako propozycje: wysłane jako zwykłe QSO
    /// stałyby się u niej drugim wpisem.
    proposed: HashSet<QsoIdentity>,
}

impl CatchUpHandler {
    /// Tworzy nowy CatchUpHandler dla wskazanego aktywnego dziennika i magazynu.
    pub fn new(
        journal: &str,
        store: Arc<dyn SyncStore>,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Self {
        let shared = SyncShared::new(JournalTag::unnamed(journal));
        let link = SessionLink::new(shared, SharedRemote::default(), events);
        Self::for_session(link, store)
    }

    /// Uzupełnianie braków w sesji `link`.
    #[must_use]
    pub fn for_session(link: SessionLink, store: Arc<dyn SyncStore>) -> Self {
        Self {
            link,
            store,
            peer_inventory_accum: HashSet::new(),
            peer_inventory_complete: false,
            peer_requests_accum: HashSet::new(),
            peer_requests_complete: false,
            identity_limit: MAX_CATCHUP_IDENTITIES,
            requested: Arc::default(),
            proposed: HashSet::new(),
        }
    }

    /// Ta sama sesja dla zadania, które zapisuje odebrane QSO.
    #[must_use]
    pub fn importer(&self) -> Self {
        let mut importer = Self::for_session(self.link.clone(), Arc::clone(&self.store));
        importer.requested = Arc::clone(&self.requested);
        importer
    }

    /// Inny limit tożsamości w jednej serii (testy).
    #[must_use]
    pub fn with_identity_limit(mut self, limit: usize) -> Self {
        self.identity_limit = limit;
        self
    }

    /// Zwraca aktywny dziennik synchronizacji.
    pub fn journal(&self) -> &str {
        self.link.ours()
    }

    /// Inicjuje wysłanie lokalnego inwentarza aktywnego dziennika do peera.
    pub async fn send_inventory(&self, sender: &SessionSender) -> Result<(), SyncError> {
        let local_inv = self.store.inventory(self.journal()).await?;
        let identities: Vec<QsoIdentity> = local_inv.into_iter().collect();
        let chunks = chunk_inventory(self.journal(), &identities);
        for chunk in chunks {
            send_chunk(sender, chunk).await?;
        }
        Ok(())
    }

    /// Obsługuje wiadomość, która może wymagać odpowiedzi.
    pub async fn answer(&mut self, msg: Message, sender: &SessionSender) -> Result<(), SyncError> {
        match msg {
            Message::Inventory {
                journal,
                identities,
                last,
            } => {
                self.handle_inventory(&journal, identities, last, sender)
                    .await
            }
            Message::Request { identities, last } => {
                self.handle_request(identities, last, sender).await
            }
            Message::Proposal { changes } => self.handle_proposals(changes).await,
            _ => Ok(()),
        }
    }

    /// Obsługuje odebraną porcję `Message::Inventory`.
    /// Po odebraniu ostatniej porcji (`last: true`) wylicza brakujące lokalnie rekordy i wysyła `Request`.
    /// QSO, które operator tu usunął albo zmienił, nie są pobierane, tylko zgłaszane do decyzji.
    pub async fn handle_inventory(
        &mut self,
        journal: &str,
        identities: Vec<QsoIdentity>,
        last: bool,
        sender: &SessionSender,
    ) -> Result<(), SyncError> {
        // Spis innego dziennika czeka na decyzję operatora.
        for qso in self.link.learn_journal(journal) {
            send_chunk(sender, qso).await?;
        }
        if !self.link.admits(journal) {
            return Ok(());
        }

        accumulate(
            &mut self.peer_inventory_accum,
            identities,
            self.identity_limit,
        )?;

        if last {
            self.peer_inventory_complete = true;
            // Seria zakończona: następna zaczyna się od pustego zbioru (`F-HIGH-15`).
            let peer_inventory = std::mem::take(&mut self.peer_inventory_accum);
            let local_inv = self.store.inventory(self.journal()).await?;
            let missing: HashSet<QsoIdentity> =
                peer_inventory.difference(&local_inv).cloned().collect();
            let mut departed = self.store.departed(self.journal(), &missing).await?;
            let mut wanted = Vec::with_capacity(missing.len());
            let mut held = Vec::new();
            for identity in missing {
                match departed.remove(&identity) {
                    Some(why) if !self.link.shared().is_approved(&identity) => {
                        held.push(HeldQso { identity, why });
                    }
                    _ => wanted.push(identity),
                }
            }
            let corrections = self.corrections(&held);
            self.requests().extend(wanted.iter().cloned());

            let chunks = chunk_requests(&wanted);
            for chunk in chunks {
                send_chunk(sender, chunk).await?;
            }
            for chunk in chunk_proposals(corrections) {
                send_chunk(sender, chunk).await?;
            }
            self.report_held(held);
        }

        Ok(())
    }

    /// Propozycje dla drugiej stacji: ma QSO, które tu usunięto albo zmieniono.
    fn corrections(&mut self, held: &[HeldQso]) -> Vec<ProposedChange> {
        if !self.link.remote().proposals {
            return Vec::new();
        }
        let mut changes = Vec::new();
        for item in held {
            let (before, after) = match &item.why {
                Departed::Deleted { before } => (before, None),
                Departed::Changed { before, now } => {
                    self.proposed.insert(now.identity());
                    (before, Some(now.clone()))
                }
                Departed::Unknown => continue,
            };
            changes.push(ProposedChange {
                journal: self.journal().to_string(),
                before: before.clone(),
                after,
            });
        }
        changes
    }

    fn requests(&self) -> std::sync::MutexGuard<'_, HashSet<QsoIdentity>> {
        self.requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn report_held(&self, items: Vec<HeldQso>) {
        if !items.is_empty() {
            let _ = self.link.events().send(SyncEvent::Held {
                station: self.link.remote().station,
                items,
            });
        }
    }

    /// Obsługuje odebraną porcję `Message::Request`.
    /// Po odebraniu ostatniej porcji (`last: true`) pobiera żądane rekordy z magazynu i wysyła je w porcjach `Records`.
    pub async fn handle_request(
        &mut self,
        identities: Vec<QsoIdentity>,
        last: bool,
        sender: &SessionSender,
    ) -> Result<(), SyncError> {
        accumulate(
            &mut self.peer_requests_accum,
            identities,
            self.identity_limit,
        )?;

        if last {
            self.peer_requests_complete = true;
            let mut requested = std::mem::take(&mut self.peer_requests_accum);
            requested.retain(|identity| !self.proposed.contains(identity));
            let requested: Vec<QsoIdentity> = requested.into_iter().collect();
            let batches = requested.len().div_ceil(RECORDS_BATCH).max(1);
            for batch in 0..batches {
                let from = batch * RECORDS_BATCH;
                let to = requested.len().min(from + RECORDS_BATCH);
                let part: HashSet<QsoIdentity> = requested[from..to].iter().cloned().collect();
                let records = self.store.records_for(self.journal(), &part).await?;
                for mut chunk in chunk_records(&records, Some(self.link.events())) {
                    if let Message::Records { last, .. } = &mut chunk {
                        *last &= batch + 1 == batches;
                    }
                    send_chunk(sender, chunk).await?;
                }
            }
        }

        Ok(())
    }

    /// Obsługuje odebraną porcję `Message::Records` i importuje ją do magazynu aktywnego dziennika.
    pub async fn handle_records(&mut self, qsos: Vec<QsoRecord>) -> Result<usize, SyncError> {
        Ok(self.take_records(qsos).await?.inserted)
    }

    /// Jak [`Self::handle_records`]; oddaje też przyjęte QSO.
    pub async fn take_records(
        &mut self,
        mut qsos: Vec<QsoRecord>,
    ) -> Result<TakenRecords, SyncError> {
        if qsos.is_empty() {
            return Ok(TakenRecords {
                inserted: 0,
                accepted: qsos,
            });
        }
        let unasked: HashSet<QsoIdentity> = {
            let mut requested = self.requests();
            qsos.iter()
                .map(QsoRecord::identity)
                .filter(|identity| !requested.remove(identity))
                .collect()
        };
        if !unasked.is_empty() {
            let shared = self.link.shared();
            let mut departed = self.store.departed(self.journal(), &unasked).await?;
            departed.retain(|identity, _| !shared.is_approved(identity));
            if !departed.is_empty() {
                qsos.retain(|qso| !departed.contains_key(&qso.identity()));
                let held = departed
                    .into_iter()
                    .map(|(identity, why)| HeldQso { identity, why });
                self.report_held(held.collect());
            }
        }
        let accepted = qsos.clone();
        let imported = self.store.import_counted(self.journal(), qsos).await?;
        let stored: Vec<QsoIdentity> = accepted.iter().map(QsoRecord::identity).collect();
        self.link.shared().fetched(stored.iter());
        let events = self.link.events();
        if imported.inserted > 0 {
            let _ = events.send(SyncEvent::CatchUpApplied {
                inserted: imported.inserted,
            });
        }
        if imported.similar > 0 || imported.rejected > 0 {
            let _ = events.send(SyncEvent::CatchUpDoubts {
                similar: imported.similar,
                rejected: imported.rejected,
            });
        }
        Ok(TakenRecords {
            inserted: imported.inserted,
            accepted,
        })
    }

    /// Inna stacja cofnęła usunięcie. QSO, które usunięto też tutaj, wraca za zgodą operatora.
    async fn offer_restored(&self, restored: &[ProposedChange]) -> Result<(), SyncError> {
        if restored.is_empty() {
            return Ok(());
        }
        let identities: HashSet<QsoIdentity> = restored
            .iter()
            .map(|change| change.before.identity())
            .collect();
        let departed = self.store.departed(self.journal(), &identities).await?;
        let _ = self.link.events().send(SyncEvent::Restored {
            station: self.link.remote().station,
            identities: identities.into_iter().collect(),
        });
        let held = departed
            .into_iter()
            .map(|(identity, why)| HeldQso { identity, why });
        self.report_held(held.collect());
        Ok(())
    }

    /// Poprawki i usunięcia z innej stacji: operator dostaje tylko te, które coś tu zmienią.
    pub(super) async fn handle_proposals(
        &mut self,
        mut changes: Vec<ProposedChange>,
    ) -> Result<(), SyncError> {
        changes.retain(|change| self.link.admits(&change.journal));
        let (restored, changes): (Vec<_>, Vec<_>) =
            changes.into_iter().partition(ProposedChange::is_restored);
        self.offer_restored(&restored).await?;
        let items = self.store.answerable(self.journal(), changes).await?;
        if !items.is_empty() {
            let _ = self.link.events().send(SyncEvent::Proposed {
                station: self.link.remote().station,
                items,
            });
        }
        Ok(())
    }

    /// Sprawdza, czy odebrano kompletny inwentarz od peera.
    pub fn is_peer_inventory_complete(&self) -> bool {
        self.peer_inventory_complete
    }

    /// Sprawdza, czy odebrano kompletne żądanie od peera.
    pub fn is_peer_requests_complete(&self) -> bool {
        self.peer_requests_complete
    }
}
