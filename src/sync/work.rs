// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Uzupełnianie braków poza pętlą sesji (`v1.6.0` 7B, `G-07-MED-04`).
//!
//! Dwie stacje, które naraz wysyłają sobie duże dzienniki, muszą w tym czasie czytać. Dlatego
//! wysyłanie ma osobne zadanie i nigdy nie zatrzymuje odbioru. Zapis odebranych QSO ma drugie:
//! gdy nie nadąża, pętla czeka na niego, a TCP spowalnia nadawcę.

use super::catchup::{CatchUpHandler, MAX_CATCHUP_IDENTITIES};
use super::error::SyncError;
use super::host::RecordRelay;
use super::protocol::Message;
use super::session::SessionSender;
use super::shared::SessionLink;
use super::store::SyncStore;
use crate::core::qso::QsoRecord;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Ile odebranych porcji QSO czeka na zapis, zanim sesja przestanie czytać następne.
const WAITING_RECORDS: usize = 2;

pub(super) struct CatchUpWork {
    talk: mpsc::UnboundedSender<Message>,
    /// Tożsamości w kolejce `talk`; kolejka nie ma własnej granicy.
    waiting: Arc<AtomicUsize>,
    records: mpsc::Sender<Vec<QsoRecord>>,
    failed: mpsc::Receiver<SyncError>,
    tasks: [JoinHandle<()>; 2],
}

fn identities_in(msg: &Message) -> usize {
    match msg {
        Message::Inventory { identities, .. } | Message::Request { identities, .. } => {
            identities.len()
        }
        _ => 0,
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
        let (records, mut records_rx) = mpsc::channel::<Vec<QsoRecord>>(WAITING_RECORDS);
        let (failed_tx, failed) = mpsc::channel(2);
        let waiting = Arc::new(AtomicUsize::new(0));

        let mut talker = CatchUpHandler::for_session(link, store);
        let mut importer = talker.importer();
        let (failed_talk, done) = (failed_tx.clone(), Arc::clone(&waiting));
        let talking = tokio::spawn(async move {
            let work = async {
                talker.send_inventory(&sender).await?;
                while let Some(msg) = talk_rx.recv().await {
                    let count = identities_in(&msg);
                    talker.answer(msg, &sender).await?;
                    done.fetch_sub(count, Ordering::Relaxed);
                }
                Ok(())
            };
            if let Err(e) = work.await {
                let _ = failed_talk.send(e).await;
            }
        });
        let importing = tokio::spawn(async move {
            while let Some(qsos) = records_rx.recv().await {
                match importer.take_records(qsos).await {
                    Ok(taken) => {
                        if let Some(relay) = &relay
                            && taken.inserted > 0
                        {
                            relay.pass_on(taken.accepted).await;
                        }
                    }
                    Err(e) => {
                        let _ = failed_tx.send(e).await;
                        break;
                    }
                }
            }
        });
        Self {
            talk,
            waiting,
            records,
            failed,
            tasks: [talking, importing],
        }
    }

    /// Oddaje wiadomość do obsługi. Koniec zadania zgłasza [`Self::failure`].
    pub(super) async fn take(&self, msg: Message) -> Result<(), SyncError> {
        if let Message::Records { qsos, .. } = msg {
            let _ = self.records.send(qsos).await;
            return Ok(());
        }
        let count = identities_in(&msg);
        let waiting = self.waiting.fetch_add(count, Ordering::Relaxed) + count;
        if waiting > 2 * MAX_CATCHUP_IDENTITIES {
            return Err(SyncError::Deserialization(format!(
                "catch-up: {waiting} QSO identities are waiting"
            )));
        }
        let _ = self.talk.send(msg);
        Ok(())
    }

    /// Czeka na błąd uzupełniania; kończy on sesję (`F-HIGH-15`).
    pub(super) async fn failure(&mut self) -> SyncError {
        match self.failed.recv().await {
            Some(error) => error,
            None => std::future::pending().await,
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

/// [`CatchUpWork::failure`] sesji, która może nie uzupełniać braków.
pub(super) async fn failure_of(work: &mut Option<CatchUpWork>) -> SyncError {
    match work {
        Some(work) => work.failure().await,
        None => std::future::pending().await,
    }
}
