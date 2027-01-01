// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kolejki między gniazdem WSJT-X / JTDX a programem, obie z limitem.
//!
//! * [`inbox`]: odebrane pakiety. Przy zatorze giną wyłącznie najstarsze **dekody**, a nowszy
//!   stan instancji zastępuje jej starszy, nieodczytany stan. `QSO Logged`, `Close` i `Clear`
//!   nie giną nigdy: gdy nie ma miejsca, odbiór z gniazda czeka.
//! * [`commands`]: polecenia do wysłania. `HaltTx` ma osobną kolejkę i idzie przed wszystkim.

use super::wsjtx::{WsjtxMessage, WsjtxOutgoing};
use std::collections::VecDeque;
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::Notify;

/// Najwięcej nieodczytanych dekodów (kilka minut pełnego pasma z kilku instancji).
pub const MAX_WAITING_DECODES: usize = 2_000;
/// Najwięcej nieodczytanych pozostałych pakietów.
pub const MAX_WAITING_OTHER: usize = 1_000;
/// Najwięcej poleceń czekających na wysłanie.
pub const MAX_COMMANDS: usize = 2_000;
/// Najwięcej czekających poleceń zatrzymania nadawania.
pub const MAX_HALTS: usize = 256;

#[derive(Debug, Default)]
struct Queue {
    messages: VecDeque<WsjtxMessage>,
    decodes: usize,
    lost_decodes: u64,
    closed: bool,
}

impl Queue {
    fn others(&self) -> usize {
        self.messages.len() - self.decodes
    }

    /// Usuwa najstarszy stan, po którym czeka już nowszy stan tej samej instancji.
    fn drop_superseded_status(&mut self) -> bool {
        let is_state = |m: &WsjtxMessage| {
            matches!(m, WsjtxMessage::Status(_) | WsjtxMessage::Heartbeat { .. })
        };
        let superseded = self
            .messages
            .iter()
            .enumerate()
            .position(|(index, message)| {
                is_state(message)
                    && self.messages.iter().skip(index + 1).any(|later| {
                        matches!(later, WsjtxMessage::Status(_))
                            && later.client_id() == message.client_id()
                    })
            });
        superseded.is_some_and(|index| self.messages.remove(index).is_some())
    }
}

/// Dlaczego pakiet nie wszedł do kolejki; oddaje go z powrotem.
#[derive(Debug)]
pub enum InboxError {
    /// Program nie czyta już kolejki.
    Closed(WsjtxMessage),
    /// Nie ma miejsca na pakiet, którego nie wolno zgubić.
    Full(WsjtxMessage),
}

#[derive(Debug, Clone)]
pub struct InboxSender(Arc<Mutex<Queue>>);

#[derive(Debug)]
pub struct InboxReceiver(Arc<Mutex<Queue>>);

/// Kolejka odebranych pakietów.
pub fn inbox() -> (InboxSender, InboxReceiver) {
    let queue = Arc::new(Mutex::new(Queue::default()));
    (InboxSender(Arc::clone(&queue)), InboxReceiver(queue))
}

fn locked(queue: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    queue.lock().unwrap_or_else(PoisonError::into_inner)
}

impl InboxSender {
    // Pakiet wraca w błędzie w całości, żeby można go było podać jeszcze raz.
    #[allow(clippy::result_large_err)]
    pub fn send(&self, message: WsjtxMessage) -> Result<(), InboxError> {
        let mut queue = locked(&self.0);
        if queue.closed {
            return Err(InboxError::Closed(message));
        }
        if matches!(message, WsjtxMessage::Decode(_)) {
            if queue.decodes >= MAX_WAITING_DECODES
                && let Some(oldest) = queue
                    .messages
                    .iter()
                    .position(|m| matches!(m, WsjtxMessage::Decode(_)))
            {
                queue.messages.remove(oldest);
                queue.decodes -= 1;
                queue.lost_decodes += 1;
            }
            queue.decodes += 1;
            queue.messages.push_back(message);
            return Ok(());
        }
        queue.messages.push_back(message);
        if queue.others() > MAX_WAITING_OTHER && !queue.drop_superseded_status() {
            return match queue.messages.pop_back() {
                Some(message) => Err(InboxError::Full(message)),
                None => Ok(()),
            };
        }
        Ok(())
    }

    pub fn is_closed(&self) -> bool {
        locked(&self.0).closed
    }
}

impl InboxReceiver {
    /// Następny pakiet w kolejności odbioru.
    pub fn try_recv(&mut self) -> Option<WsjtxMessage> {
        let mut queue = locked(&self.0);
        let message = queue.messages.pop_front()?;
        if matches!(message, WsjtxMessage::Decode(_)) {
            queue.decodes -= 1;
        }
        Some(message)
    }

    /// Ile dekodów zginęło, bo program nie nadążał ich czytać.
    pub fn lost_decodes(&self) -> u64 {
        locked(&self.0).lost_decodes
    }
}

impl Drop for InboxReceiver {
    fn drop(&mut self) {
        let mut queue = locked(&self.0);
        queue.closed = true;
        queue.messages.clear();
        queue.decodes = 0;
    }
}

#[derive(Debug, Default)]
struct Commands {
    halts: VecDeque<WsjtxOutgoing>,
    other: VecDeque<WsjtxOutgoing>,
    sender_gone: bool,
    receiver_gone: bool,
}

#[derive(Debug, Default)]
struct CommandQueue {
    commands: Mutex<Commands>,
    changed: Notify,
}

impl CommandQueue {
    fn locked(&self) -> MutexGuard<'_, Commands> {
        self.commands.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Wejście kolejki poleceń.
#[derive(Debug)]
pub struct CommandSender(Arc<CommandQueue>);

/// Wyjście kolejki poleceń.
#[derive(Debug)]
pub struct CommandReceiver(Arc<CommandQueue>);

/// Kolejka poleceń do WSJT-X / JTDX.
pub fn commands() -> (CommandSender, CommandReceiver) {
    let queue = Arc::new(CommandQueue::default());
    (CommandSender(Arc::clone(&queue)), CommandReceiver(queue))
}

impl CommandSender {
    /// `false`, gdy kolejka jest pełna albo nasłuch się skończył: polecenie nie wyjdzie.
    ///
    /// `HaltTx` wyprzedza wszystko i kasuje czekające `Reply` do tej samej instancji: inaczej
    /// odpowiedź wysłana po zatrzymaniu włączyłaby nadawanie z powrotem.
    pub fn send(&self, command: WsjtxOutgoing) -> bool {
        let mut queue = self.0.locked();
        if queue.receiver_gone {
            return false;
        }
        if command.is_halt() {
            queue
                .other
                .retain(|other| !(other.is_reply() && other.client_id == command.client_id));
            if queue.halts.contains(&command) {
                return true;
            }
            if queue.halts.len() >= MAX_HALTS {
                return false;
            }
            queue.halts.push_back(command);
        } else {
            if queue.other.len() >= MAX_COMMANDS {
                return false;
            }
            queue.other.push_back(command);
        }
        drop(queue);
        self.0.changed.notify_one();
        true
    }
}

impl Drop for CommandSender {
    fn drop(&mut self) {
        self.0.locked().sender_gone = true;
        self.0.changed.notify_one();
    }
}

impl CommandReceiver {
    /// Następne polecenie, najpierw zatrzymanie nadawania. `None` po zamknięciu i opróżnieniu.
    pub async fn recv(&mut self) -> Option<WsjtxOutgoing> {
        loop {
            match self.try_recv() {
                Ok(command) => return Some(command),
                Err(TryRecvError::Disconnected) => return None,
                // `notify_one` sprzed tego miejsca nie przepada: czeka na nas jako pozwolenie.
                Err(TryRecvError::Empty) => self.0.changed.notified().await,
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<WsjtxOutgoing, TryRecvError> {
        let mut queue = self.0.locked();
        let next = queue.halts.pop_front().or_else(|| queue.other.pop_front());
        next.ok_or(if queue.sender_gone {
            TryRecvError::Disconnected
        } else {
            TryRecvError::Empty
        })
    }
}

impl Drop for CommandReceiver {
    fn drop(&mut self) {
        let mut queue = self.0.locked();
        queue.receiver_gone = true;
        queue.halts.clear();
        queue.other.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::qso::QsoRecord;
    use crate::digital::wsjtx::{
        WsjtxDecode, WsjtxStatus, encode_halt_tx, encode_highlight, encode_reply,
    };

    fn decode(number: u32) -> WsjtxMessage {
        WsjtxMessage::Decode(WsjtxDecode {
            id: "WSJT-X".to_string(),
            is_new: true,
            time_ms: number,
            snr: 0,
            delta_time: 0.0,
            delta_freq: 0,
            mode: "~".to_string(),
            message: "CQ K1ABC FN42".to_string(),
            low_confidence: false,
            off_air: false,
        })
    }

    fn status(id: &str, dial_freq: u64) -> WsjtxMessage {
        WsjtxMessage::Status(Box::new(WsjtxStatus {
            id: id.to_string(),
            dial_freq,
            ..WsjtxStatus::default()
        }))
    }

    fn logged(call: &str) -> WsjtxMessage {
        WsjtxMessage::QsoLogged {
            id: "WSJT-X".to_string(),
            qso: Box::new(QsoRecord::new(call, "20m", "FT8")),
            from: None,
        }
    }

    #[test]
    fn only_the_oldest_decodes_are_lost() {
        let (tx, mut rx) = inbox();
        tx.send(logged("K1ABC")).unwrap();
        let limit = u32::try_from(MAX_WAITING_DECODES).unwrap();
        for number in 0..limit + 10 {
            tx.send(decode(number)).unwrap();
        }
        tx.send(WsjtxMessage::Close {
            id: "WSJT-X".to_string(),
        })
        .unwrap();
        assert_eq!(rx.lost_decodes(), 10);
        assert!(matches!(
            rx.try_recv(),
            Some(WsjtxMessage::QsoLogged { .. })
        ));
        let received: Vec<WsjtxMessage> = std::iter::from_fn(|| rx.try_recv()).collect();
        assert_eq!(received.len(), MAX_WAITING_DECODES + 1);
        assert!(matches!(&received[0], WsjtxMessage::Decode(d) if d.time_ms == 10));
        assert!(matches!(received.last(), Some(WsjtxMessage::Close { .. })));
    }

    #[test]
    fn a_newer_state_replaces_an_unread_one_and_qsos_wait_for_room() {
        let (tx, mut rx) = inbox();
        for number in 0..MAX_WAITING_OTHER as u64 {
            tx.send(status("A", number)).unwrap();
        }
        tx.send(logged("K1ABC")).unwrap();
        tx.send(status("B", 1)).unwrap();
        // Najświeższy stan `A` zostaje, choć po nim przyszły inne pakiety.
        for number in 0..MAX_WAITING_OTHER - 3 {
            tx.send(logged(&format!("K{number}AB"))).unwrap();
        }
        let refused = tx.send(logged("K9LST"));
        assert!(
            matches!(refused, Err(InboxError::Full(WsjtxMessage::QsoLogged { qso, .. }))
                if qso.callsign == "K9LST"),
            "a QSO is given back, not lost"
        );
        assert!(matches!(rx.try_recv(), Some(WsjtxMessage::Status(s))
                if s.id == "A" && s.dial_freq == MAX_WAITING_OTHER as u64 - 1));
        assert!(tx.send(logged("K9LST")).is_ok(), "room again");
        drop(rx);
        assert!(tx.is_closed());
        assert!(matches!(tx.send(decode(1)), Err(InboxError::Closed(_))));
    }

    #[tokio::test]
    async fn stopping_the_transmission_goes_before_everything() {
        let command = |packet: Vec<u8>| WsjtxOutgoing {
            client_id: "A".to_string(),
            packet,
        };
        let (tx, mut rx) = commands();
        let highlight = command(encode_highlight("A", "K1ABC", None, None, false));
        while tx.send(highlight.clone()) {}
        let halt = command(encode_halt_tx("A", false));
        assert!(tx.send(halt.clone()), "a full queue does not stop HaltTx");
        assert_eq!(rx.recv().await, Some(halt));
        assert_eq!(rx.recv().await, Some(highlight));
        drop(tx);
        let mut left = 0;
        while rx.recv().await.is_some() {
            left += 1;
        }
        assert_eq!(left, MAX_COMMANDS - 1);
    }

    /// Odpowiedź czekająca w kolejce nie może włączyć nadawania po jego zatrzymaniu.
    #[tokio::test]
    async fn a_halt_takes_back_a_waiting_reply_to_the_same_program() {
        let WsjtxMessage::Decode(decode) = decode(1) else {
            unreachable!()
        };
        let command = |id: &str, packet: Vec<u8>| WsjtxOutgoing {
            client_id: id.to_string(),
            packet,
        };
        let (tx, mut rx) = commands();
        let other = command("B", encode_reply(&decode, 0));
        assert!(tx.send(command("A", encode_reply(&decode, 0))));
        assert!(tx.send(other.clone()));
        let halt = command("A", encode_halt_tx("A", false));
        assert!(tx.send(halt.clone()) && tx.send(halt.clone()));
        assert_eq!(rx.recv().await, Some(halt), "asked twice, sent once");
        assert_eq!(rx.recv().await, Some(other));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        drop(rx);
        assert!(!tx.send(command("A", encode_halt_tx("A", false))));
    }
}
