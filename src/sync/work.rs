// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Uzupełnianie braków poza pętlą sesji (`v1.6.0` 7B, `G-07-MED-04`).
//!
//! Dwie stacje, które naraz wysyłają sobie duże dzienniki, muszą w tym czasie czytać. Dlatego
//! wysyłanie ma osobne zadanie i nigdy nie zatrzymuje odbioru. Zapis odebranych QSO i propozycji
//! ma drugie: gdy nie nadąża, sesja nie czyta następnych, a TCP spowalnia nadawcę. Podtrzymanie
//! połączenia działa wtedy dalej. Trzecie przekazuje QSO pozostałym stacjom.

use super::catchup::{CatchUpHandler, MAX_CATCHUP_IDENTITIES};
use super::error::SyncError;
use super::host::RecordRelay;
use super::protocol::{Message, ProposedChange};
use super::session::SessionSender;
use super::shared::SessionLink;
use super::store::SyncStore;
use crate::core::qso::QsoRecord;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Ile odebranych porcji czeka na zapis, zanim sesja przestanie czytać następne.
const WAITING_RECORDS: usize = 2;
/// Ile porcji czeka na przekazanie pozostałym stacjom. Wolna stacja jest rozłączana po limicie
/// czasu wysyłania, więc dobra nie czeka dłużej.
const WAITING_RELAYS: usize = 8;
/// Najwięcej miejsca w kolejce `talk`: dwie pełne serie spisów z zapasem na puste porcje.
const MAX_WAITING: usize = 3 * MAX_CATCHUP_IDENTITIES;

/// Odebrana porcja, która czeka na bazę.
enum Incoming {
    Records(Vec<QsoRecord>),
    Proposals(Vec<ProposedChange>),
}

pub(super) struct CatchUpWork {
    talk: mpsc::UnboundedSender<Message>,
    /// Zajęte miejsce w kolejce `talk` według [`room_for`]; kolejka nie ma własnej granicy.
    waiting: Arc<AtomicUsize>,
    incoming: mpsc::Sender<Incoming>,
    /// Porcja, na którą w `incoming` nie ma miejsca.
    blocked: Option<Incoming>,
    failed: mpsc::Receiver<SyncError>,
    tasks: Vec<JoinHandle<()>>,
}

/// Miejsce, które zajmuje wiadomość: tożsamości i ona sama, także pusta.
fn room_for(msg: &Message) -> usize {
    const MESSAGE: usize = 64;
    match msg {
        Message::Inventory { identities, .. } | Message::Request { identities, .. } => {
            identities.len() + MESSAGE
        }
        _ => MESSAGE,
    }
}

impl CatchUpWork {
    /// Wysyła spis QSO własnego dziennika i czeka na wiadomości z [`Self::take`].
    pub(super) fn start(
        link: SessionLink,
        store: Arc<dyn SyncStore>,
        sender: SessionSender,
        relay: Option<RecordRelay>,
    ) -> Self {
        let (talk, mut talk_rx) = mpsc::unbounded_channel::<Message>();
        let (incoming, mut incoming_rx) = mpsc::channel::<Incoming>(WAITING_RECORDS);
        let (relayed, mut relayed_rx) = mpsc::channel::<Vec<QsoRecord>>(WAITING_RELAYS);
        let (failed_tx, failed) = mpsc::channel(2);
        let waiting = Arc::new(AtomicUsize::new(0));

        let mut talker = CatchUpHandler::for_session(link, store);
        let mut importer = talker.importer();
        let (failed_talk, done) = (failed_tx.clone(), Arc::clone(&waiting));
        let talking = tokio::spawn(async move {
            let work = async {
                talker.send_inventory(&sender).await?;
                while let Some(msg) = talk_rx.recv().await {
                    let room = room_for(&msg);
                    talker.answer(msg, &sender).await?;
                    done.fetch_sub(room, Ordering::Relaxed);
                }
                Ok(())
            };
            if let Err(e) = work.await {
                let _ = failed_talk.send(e).await;
            }
        });
        let relays = relay.is_some();
        let importing = tokio::spawn(async move {
            while let Some(part) = incoming_rx.recv().await {
                let handled = match part {
                    Incoming::Records(qsos) => importer.take_records(qsos).await.map(Some),
                    Incoming::Proposals(changes) => {
                        importer.handle_proposals(changes).await.map(|()| None)
                    }
                };
                match handled {
                    Ok(Some(taken)) if relays && taken.inserted > 0 => {
                        let _ = relayed.send(taken.accepted).await;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        let _ = failed_tx.send(e).await;
                        break;
                    }
                }
            }
        });
        let mut tasks = vec![talking, importing];
        if let Some(relay) = relay {
            tasks.push(tokio::spawn(async move {
                while let Some(qsos) = relayed_rx.recv().await {
                    relay.pass_on(qsos).await;
                }
            }));
        }
        Self {
            talk,
            waiting,
            incoming,
            blocked: None,
            failed,
            tasks,
        }
    }

    /// Oddaje wiadomość do obsługi. Koniec zadania zgłasza [`Self::event`]. Gdy baza nie
    /// nadąża, wiadomość zostaje w [`Self::is_blocked`].
    pub(super) fn take(&mut self, msg: Message) -> Result<(), SyncError> {
        let part = match msg {
            Message::Records { qsos, .. } => Incoming::Records(qsos),
            Message::Proposal { changes } => Incoming::Proposals(changes),
            msg => {
                let room = room_for(&msg);
                let waiting = self.waiting.fetch_add(room, Ordering::Relaxed) + room;
                if waiting > MAX_WAITING {
                    return Err(SyncError::Deserialization(
                        "catch-up: too many messages are waiting".to_string(),
                    ));
                }
                let _ = self.talk.send(msg);
                return Ok(());
            }
        };
        if let Err(mpsc::error::TrySendError::Full(part)) = self.incoming.try_send(part) {
            self.blocked = Some(part);
        }
        Ok(())
    }

    /// Czy sesja ma na razie nie czytać następnych wiadomości.
    pub(super) const fn is_blocked(&self) -> bool {
        self.blocked.is_some()
    }

    /// Czeka na błąd uzupełniania; kończy on sesję (`F-HIGH-15`). `None`: odłożona porcja
    /// zmieściła się w kolejce. Przerwane czekanie niczego nie gubi.
    pub(super) async fn event(&mut self) -> Option<SyncError> {
        let blocked = &mut self.blocked;
        tokio::select! {
            biased;
            Some(error) = self.failed.recv() => Some(error),
            Ok(room) = self.incoming.reserve(), if blocked.is_some() => {
                if let Some(part) = blocked.take() {
                    room.send(part);
                }
                None
            }
            else => std::future::pending().await,
        }
    }
}

impl Drop for CatchUpWork {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// [`CatchUpWork::event`] sesji, która może nie uzupełniać braków.
pub(super) async fn event_of(work: &mut Option<CatchUpWork>) -> Option<SyncError> {
    match work {
        Some(work) => work.event().await,
        None => std::future::pending().await,
    }
}
