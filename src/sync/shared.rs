// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan wspólny sesji synchronizacji: aktywny dziennik i decyzje operatora (`v1.6.0` 7B).
//!
//! Zmiana dziennika albo decyzji kończy sesje pożegnaniem. Stacje łączą się od nowa i wymieniają
//! spisy QSO już dla nowego stanu, więc sesja przez cały czas dotyczy jednego dziennika.

use super::protocol::{JournalTag, Message};
use super::service::SyncEvent;
use crate::core::qso::{QsoIdentity, QsoRecord};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::watch;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Dziennik QSO przysłanego przez drugą stację; starszy rekord bez tego pola jest z domyślnego.
fn journal_of(qso: &QsoRecord) -> &str {
    qso.journal_id.as_deref().unwrap_or("DEFAULT")
}

/// Aktywny dziennik i decyzje operatora z okna Multi-Op.
pub struct SyncShared {
    journal: Mutex<JournalTag>,
    /// Pary (dziennik drugiej stacji, własny), które operator kazał traktować jak jeden.
    joined: Mutex<HashSet<(String, String)>>,
    /// QSO usunięte albo zmienione u siebie, które operator mimo to chce pobrać.
    approved: Mutex<HashSet<QsoIdentity>>,
    restarts: watch::Sender<u64>,
}

impl SyncShared {
    #[must_use]
    pub fn new(journal: JournalTag) -> Arc<Self> {
        Arc::new(Self {
            journal: Mutex::new(journal),
            joined: Mutex::default(),
            approved: Mutex::default(),
            restarts: watch::channel(0).0,
        })
    }

    #[must_use]
    pub fn journal(&self) -> JournalTag {
        lock(&self.journal).clone()
    }

    /// Nowy aktywny dziennik. Zmiana samej nazwy nie przerywa sesji.
    pub fn set_journal(&self, journal: JournalTag) {
        let other = {
            let mut known = lock(&self.journal);
            let other = known.id != journal.id;
            *known = journal;
            other
        };
        if other {
            lock(&self.approved).clear();
            self.restart();
        }
    }

    /// Operator zapisuje QSO z dziennika `theirs` w swoim aktywnym.
    pub fn join(&self, theirs: &str) {
        let ours = self.journal().id;
        lock(&self.joined).insert((theirs.to_string(), ours));
        self.restart();
    }

    pub(super) fn restart(&self) {
        self.restarts.send_modify(|count| *count += 1);
    }

    /// Sygnał końca sesji po zmianie dziennika albo decyzji.
    #[must_use]
    pub fn restarts(&self) -> watch::Receiver<u64> {
        self.restarts.subscribe()
    }

    fn accepts(&self, ours: &str, theirs: &str) -> bool {
        ours == theirs || lock(&self.joined).contains(&(theirs.to_string(), ours.to_string()))
    }

    pub fn approve(&self, wanted: &[QsoIdentity]) {
        lock(&self.approved).extend(wanted.iter().cloned());
    }

    #[must_use]
    pub fn is_approved(&self, identity: &QsoIdentity) -> bool {
        lock(&self.approved).contains(identity)
    }

    /// Pobrane QSO: jego następne usunięcie jest znowu do decyzji.
    pub fn fetched<'a>(&self, stored: impl Iterator<Item = &'a QsoIdentity>) {
        let mut approved = lock(&self.approved);
        for identity in stored {
            approved.remove(identity);
        }
    }
}

/// Co wiadomo o drugiej stacji sesji.
#[derive(Debug, Clone, Default)]
pub struct Remote {
    pub station: String,
    pub journal: Option<JournalTag>,
    /// Przyjmuje [`Message::Proposal`].
    pub proposals: bool,
    /// Sama pilnuje dziennika. Stacja `1.5.0` zapisuje QSO w dzienniku, który jest w rekordzie,
    /// także gdy go nie ma.
    pub checks_journal: bool,
    reported: HashSet<String>,
    /// Czy stacja przyśle spis QSO, a z nim nazwę dziennika.
    sends_list: bool,
    /// QSO na żywo, które czekają, aż stacja `1.5.0` powie, w jakim dzienniku pracuje.
    waiting: Vec<Message>,
}

/// Co zrobić z wiadomością dla drugiej stacji.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    Send,
    /// Wyjdzie, gdy stacja poda swój dziennik.
    Later,
    Never,
    /// Za dużo czeka: stacja ma połączyć się od nowa i uzupełnić braki.
    TooMany,
}

impl Remote {
    /// Najwięcej QSO czekających na dziennik stacji.
    const MAX_WAITING: usize = 256;

    #[must_use]
    pub fn new(station: &str, journal: Option<JournalTag>, features: &[String]) -> Self {
        Self {
            station: station.to_string(),
            proposals: features
                .iter()
                .any(|name| name == super::protocol::FEATURE_PROPOSALS),
            checks_journal: journal.is_some(),
            journal,
            reported: HashSet::new(),
            sends_list: false,
            waiting: Vec::new(),
        }
    }

    /// Jak [`Self::takes`]; QSO dla stacji bez znanego dziennika odkłada.
    fn offer(&mut self, msg: &Message) -> Offer {
        if self.takes(msg) {
            return Offer::Send;
        }
        if !matches!(msg, Message::Qso(_)) || self.journal.is_some() {
            return Offer::Never;
        }
        if !self.sends_list {
            return Offer::Send;
        }
        if self.waiting.len() >= Self::MAX_WAITING {
            return Offer::TooMany;
        }
        self.waiting.push(msg.clone());
        Offer::Later
    }

    /// Czy wysłać tej stacji wiadomość `msg`.
    #[must_use]
    pub fn takes(&self, msg: &Message) -> bool {
        match msg {
            Message::Qso(qso) => {
                self.checks_journal
                    || self
                        .journal
                        .as_ref()
                        .is_some_and(|journal| journal.id == journal_of(qso))
            }
            Message::Proposal { .. } => self.proposals,
            _ => true,
        }
    }

    #[must_use]
    pub fn works_in(&self, journal: &str) -> bool {
        self.journal.as_ref().is_some_and(|tag| tag.id == journal)
    }
}

/// Druga stacja widziana z zewnątrz sesji (rozsyłanie QSO).
#[derive(Clone, Default)]
pub struct SharedRemote(Arc<Mutex<Remote>>);

impl SharedRemote {
    /// `sends_list`: w tej sesji stacje wymieniają spisy QSO.
    #[must_use]
    pub fn new(remote: Remote, sends_list: bool) -> Self {
        let remote = Remote {
            sends_list,
            ..remote
        };
        Self(Arc::new(Mutex::new(remote)))
    }

    #[must_use]
    pub fn read(&self) -> Remote {
        lock(&self.0).clone()
    }

    /// Co zrobić z wiadomością `msg`; odłożoną oddaje [`SessionLink::learn_journal`].
    #[must_use]
    pub fn offer(&self, msg: &Message) -> Offer {
        lock(&self.0).offer(msg)
    }
}

/// Jedna sesja: własny dziennik z chwili połączenia i to, co wiadomo o drugiej stacji.
#[derive(Clone)]
pub struct SessionLink {
    ours: JournalTag,
    shared: Arc<SyncShared>,
    remote: SharedRemote,
    events: std::sync::mpsc::Sender<SyncEvent>,
}

impl SessionLink {
    #[must_use]
    pub fn new(
        shared: Arc<SyncShared>,
        remote: SharedRemote,
        events: std::sync::mpsc::Sender<SyncEvent>,
    ) -> Self {
        Self {
            ours: shared.journal(),
            shared,
            remote,
            events,
        }
    }

    #[must_use]
    pub fn ours(&self) -> &str {
        &self.ours.id
    }

    /// Dziennik do powitania.
    #[must_use]
    pub fn tag(&self) -> JournalTag {
        self.ours.clone()
    }

    /// Zgłasza inny dziennik z powitania odebranego przy łączeniu.
    pub fn check_greeting(&self) {
        if let Some(theirs) = self.remote().journal {
            self.admits(&theirs.id);
        }
    }

    #[must_use]
    pub fn shared(&self) -> &SyncShared {
        &self.shared
    }

    #[must_use]
    pub fn remote(&self) -> Remote {
        self.remote.read()
    }

    #[must_use]
    pub fn events(&self) -> &std::sync::mpsc::Sender<SyncEvent> {
        &self.events
    }

    /// Powitanie, które przyszło już w sesji (Host przedstawia się po handshake'u).
    pub fn greeted(&self, journal: Option<JournalTag>, features: &[String]) {
        {
            let mut remote = lock(&self.remote.0);
            let greeting = Remote::new(&remote.station, journal, features);
            remote.proposals = greeting.proposals;
            remote.checks_journal = greeting.checks_journal;
            if greeting.journal.is_some() {
                remote.journal = greeting.journal;
            }
        }
        self.check_greeting();
    }

    /// Dziennik ze spisu QSO: stacja `1.5.0` nie podaje go w powitaniu. Zwraca QSO, które na to
    /// czekały i są z tego dziennika.
    #[must_use]
    pub fn learn_journal(&self, id: &str) -> Vec<Message> {
        let mut remote = lock(&self.remote.0);
        if remote.journal.is_none() {
            remote.journal = Some(JournalTag::unnamed(id));
        }
        let mut waiting = std::mem::take(&mut remote.waiting);
        waiting.retain(|msg| remote.takes(msg));
        waiting
    }

    /// Czy QSO z dziennika `theirs` można zapisać w dzienniku sesji. Odmowa jest zgłaszana raz.
    pub fn admits(&self, theirs: &str) -> bool {
        let mut remote = lock(&self.remote.0);
        if self.shared.accepts(&self.ours.id, theirs) {
            if remote.reported.insert(self.ours.id.clone()) {
                let station = remote.station.clone();
                let _ = self.events.send(SyncEvent::SameJournal { station });
            }
            return true;
        }
        if remote.reported.insert(theirs.to_string()) {
            let known = remote.journal.clone().filter(|tag| tag.id == theirs);
            let _ = self.events.send(SyncEvent::OtherJournal {
                station: remote.station.clone(),
                theirs: known.unwrap_or_else(|| JournalTag::unnamed(theirs)),
                ours: self.ours.clone(),
            });
        }
        false
    }

    /// QSO na żywo, już w dzienniku sesji. `None`: druga stacja pracuje w innym dzienniku; QSO
    /// przyjdzie z uzupełnianiem braków, gdy operator zdecyduje.
    #[must_use]
    pub fn live_qso(&self, mut qso: Box<QsoRecord>) -> Option<Box<QsoRecord>> {
        if !self.admits(journal_of(&qso)) {
            return None;
        }
        qso.journal_id = Some(self.ours.id.clone());
        Some(qso)
    }
}
