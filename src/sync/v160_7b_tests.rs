// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 7B: usunięte i poprawione QSO, różne dzienniki, podobne QSO, przekazywanie braków
//! i zgodność ze stacją, która mówi jak `1.5.0`.

use super::*;
use crate::core::awards::AwardsEngine;
use crate::core::database::departed::Departed;
use crate::core::database::{DbHandle, LogDatabase};
use crate::core::ingest::QsoIngestor;
use crate::core::qso::{QsoIdentity, QsoRecord};
use crate::core::scp::ScpEngine;
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SECRET: &str = "sekret-testu";

fn station() -> QsoIngestor {
    QsoIngestor::new(
        DbHandle::new(Arc::new(Mutex::new(LogDatabase::open_in_memory().unwrap()))),
        Arc::new(Mutex::new(AwardsEngine::new())),
        Arc::new(Mutex::new(ScpEngine::new())),
        Arc::new(crate::core::prefix::PrefixMatcher::empty()),
        crate::core::events::EventBus::new(16),
    )
}

fn qso(call: &str, time: &str) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261018".into();
    qso.time_on = time.into();
    qso.freq = Some(14.025);
    qso
}

async fn put(store: &QsoIngestor, qso: &QsoRecord) -> i64 {
    let qso = qso.clone();
    let write = store.db().write(move |db| db.insert_qso(&qso));
    write.await.unwrap()
}

async fn remove(store: &QsoIngestor, id: i64) {
    let write = store
        .db()
        .write(move |db| db.delete_records("DEFAULT", &[id]));
    write.await.unwrap();
}

async fn rename(store: &QsoIngestor, id: i64, call: &str) {
    let call = call.to_string();
    let write = store.db().write(move |db| {
        let mut qso = db.get_qso_by_id(id)?.unwrap();
        qso.callsign = call;
        db.update_qso(id, &qso)
    });
    write.await.unwrap();
}

fn calls(store: &QsoIngestor) -> Vec<String> {
    let mut calls: Vec<String> = store
        .db()
        .read_blocking(LogDatabase::get_all_qsos)
        .unwrap()
        .into_iter()
        .map(|qso| qso.callsign)
        .collect();
    calls.sort();
    calls
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Uruchomiona stacja: usługa, zdarzenia i jej dziennik.
struct Running {
    service: SyncService,
    events: Receiver<SyncEvent>,
    seen: Vec<SyncEvent>,
    log: QsoIngestor,
}

impl Running {
    fn start(role: SyncRole, station: &str, journal: (&str, &str), log: &QsoIngestor) -> Self {
        let (tx, events) = channel();
        let config = SyncConfig {
            role,
            secret: SECRET.into(),
            station: station.into(),
            journal: journal.0.into(),
        };
        let tag = JournalTag {
            id: journal.0.into(),
            name: journal.1.into(),
        };
        let service = SyncService::start_in(tag, config, Arc::new(log.clone()), tx).unwrap();
        Self {
            service,
            events,
            seen: Vec::new(),
            log: log.clone(),
        }
    }

    fn host(journal: (&str, &str), log: &QsoIngestor) -> Self {
        Self::start(SyncRole::Host { port: 0 }, "HOST", journal, log)
    }

    fn peer(name: &str, host: &Self, journal: (&str, &str), log: &QsoIngestor) -> Self {
        let port = host.service.local_addr().unwrap().port();
        let role = SyncRole::Peer {
            host: "127.0.0.1".into(),
            port,
        };
        Self::start(role, name, journal, log)
    }

    /// Zapisuje przychodzące QSO tak jak okno programu.
    fn pump(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            if let SyncEvent::IncomingQso(qso) = &event {
                let _ = self
                    .log
                    .ingest((**qso).clone(), crate::core::ingest::QsoOrigin::LanPeer);
            }
            self.seen.push(event);
        }
    }

    async fn sees(&mut self, what: &str, wanted: impl Fn(&SyncEvent) -> bool) {
        until(what, || {
            self.pump();
            self.seen.iter().any(&wanted)
        })
        .await;
    }

    fn held(&self) -> Vec<(QsoIdentity, Departed)> {
        self.seen
            .iter()
            .filter_map(|event| match event {
                SyncEvent::Held { items, .. } => Some(items),
                _ => None,
            })
            .flatten()
            .map(|item| (item.identity.clone(), item.why.clone()))
            .collect()
    }

    fn proposed(&self) -> Vec<(i64, ProposedChange)> {
        self.seen
            .iter()
            .filter_map(|event| match event {
                SyncEvent::Proposed { items, .. } => Some(items.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }
}

const DEFAULT: (&str, &str) = ("DEFAULT", "Dziennik główny");

/// `D-07-HIGH-01`, `G-07-MED-03`: usunięte QSO nie wraca, a operator może je pobrać. Druga stacja
/// dostaje propozycję i sama niczego nie traci.
#[tokio::test]
async fn v160_7b_a_deleted_contact_does_not_come_back() {
    let (one, two) = (station(), station());
    let gone = qso("SP1AAA", "120000");
    let id = put(&one, &gone).await;
    put(&two, &gone).await;
    remove(&one, id).await;
    put(&two, &qso("SP2BBB", "120500")).await;

    let mut host = Running::host(DEFAULT, &one);
    let mut peer = Running::peer("PEER", &host, DEFAULT, &two);
    until("the missing contact arrives", || {
        calls(&one).contains(&"SP2BBB".into())
    })
    .await;
    host.sees("the deleted one is shown", |event| {
        matches!(event, SyncEvent::Held { .. })
    })
    .await;
    peer.sees("the other operator is asked", |event| {
        matches!(event, SyncEvent::Proposed { .. })
    })
    .await;
    assert_eq!(calls(&one), ["SP2BBB"]);
    assert_eq!(
        calls(&two),
        ["SP1AAA", "SP2BBB"],
        "nothing is deleted there"
    );
    let held = host.held();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].0, gone.identity());
    assert!(matches!(held[0].1, Departed::Deleted { .. }));
    let proposed = peer.proposed();
    assert_eq!(proposed.len(), 1);
    assert_eq!(proposed[0].1.after, None);

    host.service.fetch("PEER", &[gone.identity()]);
    until("the operator fetched it", || calls(&one).len() == 2).await;
}

/// Poprawione QSO nie wraca w starej wersji, a druga stacja nie dostaje nowej jako drugiego QSO.
#[tokio::test]
async fn v160_7b_a_corrected_contact_is_not_doubled_on_either_station() {
    let (one, two) = (station(), station());
    let old = qso("SP1AAA", "120000");
    put(&one, &old).await;
    let id = put(&two, &old).await;
    rename(&two, id, "SP1AAB").await;
    put(&one, &qso("SP3CCC", "121000")).await;

    let mut host = Running::host(DEFAULT, &one);
    let mut peer = Running::peer("PEER", &host, DEFAULT, &two);
    peer.sees("the old version is shown", |event| {
        matches!(event, SyncEvent::Held { .. })
    })
    .await;
    host.sees("the correction is proposed", |event| {
        matches!(event, SyncEvent::Proposed { .. })
    })
    .await;
    until("the rest is exchanged", || calls(&two).len() == 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(calls(&one), ["SP1AAA", "SP3CCC"]);
    assert_eq!(calls(&two), ["SP1AAB", "SP3CCC"]);
    let (_, change) = &host.proposed()[0];
    assert_eq!(change.before.callsign, "SP1AAA");
    assert_eq!(change.after.as_ref().unwrap().callsign, "SP1AAB");
    let fields = proposed_fields(&change.before, change.after.as_ref().unwrap());
    let names: Vec<&str> = fields.iter().map(|field| field.field.as_str()).collect();
    assert_eq!(names, ["callsign"]);
}

/// Poprawka na żywo to propozycja; idzie przez Hosta także do trzeciej stacji. Stacja, która ma
/// już nową wersję albo nie ma tego QSO, nie jest pytana.
#[tokio::test]
async fn v160_7b_a_live_correction_is_a_proposal() {
    let (one, two, three) = (station(), station(), station());
    let old = qso("SP1AAA", "120000");
    for log in [&one, &two, &three] {
        put(log, &old).await;
    }
    let mut host = Running::host(DEFAULT, &one);
    let mut peer = Running::peer("PEER", &host, DEFAULT, &two);
    let mut third = Running::peer("THIRD", &host, DEFAULT, &three);
    for station in [&mut peer, &mut third] {
        station
            .sees(
                "connected",
                |event| matches!(event, SyncEvent::Status(s) if s.state == SyncState::Connected),
            )
            .await;
    }
    // Host dopisuje stację do listy tuż po powitaniu.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut new = old.clone();
    new.comment = Some("poprawiony komentarz".into());
    new.lotw_qsl_rcvd = "Y".into();
    let unknown = qso("SP9ZZZ", "130000");
    let change = |before: &QsoRecord, after: Option<&QsoRecord>| ProposedChange {
        journal: "DEFAULT".into(),
        before: Box::new(before.clone()),
        after: after.cloned().map(Box::new),
    };
    peer.service
        .propose(vec![change(&old, Some(&new)), change(&unknown, None)]);
    for station in [&mut host, &mut third] {
        station
            .sees("the correction is shown", |event| {
                matches!(event, SyncEvent::Proposed { .. })
            })
            .await;
        let proposed = station.proposed();
        assert_eq!(proposed.len(), 1, "{proposed:?}");
        let after = proposed[0].1.after.as_ref().unwrap();
        let fields = proposed_fields(&proposed[0].1.before, after);
        assert_eq!(
            fields.len(),
            1,
            "a confirmation is not the content of a contact"
        );
        assert_eq!(fields[0].field, "comment");
    }
    let stored = one.db().read_blocking(LogDatabase::get_all_qsos).unwrap();
    assert_eq!(stored[0].comment, None, "only the operator changes the log");
}

/// `D-07-HIGH-02`, `G-07-HIGH-01`: różne dzienniki. Obie strony widzą obie nazwy, a do decyzji nie
/// jest zapisane nic, także na żywo. Po decyzji braki przychodzą do aktywnego dziennika.
#[tokio::test]
async fn v160_7b_different_journals_wait_for_the_operator() {
    let (one, two) = (station(), station());
    let mut theirs = qso("SP1AAA", "120000");
    theirs.journal_id = Some("CONTEST".into());
    two.db()
        .write_blocking(|db| {
            let mut journal = db.get_journal("DEFAULT")?.unwrap();
            journal.id = "CONTEST".into();
            journal.name = "Zawody".into();
            db.create_journal(&journal)
        })
        .unwrap();
    put(&two, &theirs).await;
    put(&one, &qso("SP2BBB", "120100")).await;

    let mut host = Running::host(DEFAULT, &one);
    let mut peer = Running::peer("PEER", &host, ("CONTEST", "Zawody"), &two);
    let names = |event: &SyncEvent, expected: (&str, &str)| {
        matches!(event, SyncEvent::OtherJournal { theirs, ours, .. }
            if (theirs.name.as_str(), ours.name.as_str()) == expected)
    };
    host.sees("the host sees both names", |event| {
        names(event, ("Zawody", "Dziennik główny"))
    })
    .await;
    peer.sees("the client sees both names", |event| {
        names(event, ("Dziennik główny", "Zawody"))
    })
    .await;
    let mut live = qso("SP3CCC", "120200");
    live.journal_id = Some("CONTEST".into());
    put(&two, &live).await;
    peer.service.broadcast(&live);
    tokio::time::sleep(Duration::from_millis(400)).await;
    host.pump();
    peer.pump();
    assert_eq!(calls(&one), ["SP2BBB"]);
    assert_eq!(calls(&two), ["SP1AAA", "SP3CCC"]);

    host.service.join_journal("CONTEST");
    until("everything arrives after the decision", || {
        calls(&one).len() == 3
    })
    .await;
    let stored = one.db().read_blocking(LogDatabase::get_all_qsos).unwrap();
    assert!(
        stored
            .iter()
            .all(|qso| qso.journal_id.as_deref() == Some("DEFAULT"))
    );
    assert_eq!(calls(&two).len(), 2, "the other operator has not decided");
}

/// `D-07-MED-04`: zmiana aktywnego dziennika dociera do synchronizacji bez zatrzymywania jej.
#[tokio::test]
async fn v160_7b_the_sync_follows_the_active_journal() {
    let (one, two) = (station(), station());
    for log in [&one, &two] {
        log.db()
            .write_blocking(|db| {
                let mut journal = db.get_journal("DEFAULT")?.unwrap();
                journal.id = "CONTEST".into();
                journal.name = "Zawody".into();
                db.create_journal(&journal)
            })
            .unwrap();
    }
    let mut contest = qso("SP1AAA", "120000");
    contest.journal_id = Some("CONTEST".into());
    put(&two, &contest).await;
    let host = Running::host(DEFAULT, &one);
    let mut peer = Running::peer("PEER", &host, ("CONTEST", "Zawody"), &two);
    peer.sees("different journals", |event| {
        matches!(event, SyncEvent::OtherJournal { .. })
    })
    .await;
    assert_eq!(calls(&one), Vec::<String>::new());
    host.service.set_journal(JournalTag {
        id: "CONTEST".into(),
        name: "Zawody".into(),
    });
    until("the new journal is synchronized", || calls(&one).len() == 1).await;
    let stored = one.db().read_blocking(LogDatabase::get_all_qsos).unwrap();
    assert_eq!(stored[0].journal_id.as_deref(), Some("CONTEST"));
}

/// `D-07-MED-06`, `G-07-MED-01`: podobne QSO innej stacji jest zapisane i zgłoszone.
#[tokio::test]
async fn v160_7b_similar_contacts_are_kept_and_reported() {
    let (one, two) = (station(), station());
    put(&two, &qso("DL1ABC", "120000")).await;
    put(&two, &qso("DL1ABC", "120100")).await;
    let mut host = Running::host(DEFAULT, &one);
    let _peer = Running::peer("PEER", &host, DEFAULT, &two);
    until("both contacts arrive", || calls(&one).len() == 2).await;
    host.sees("the operator is told", |event| {
        matches!(
            event,
            SyncEvent::CatchUpDoubts {
                similar: 1,
                rejected: 0
            }
        )
    })
    .await;
}

/// `G-07-MED-02`: QSO pobrane przez Hosta od jednej stacji trafia do pozostałych połączonych.
#[tokio::test]
async fn v160_7b_the_host_passes_on_what_it_catches_up() {
    let (one, two, three) = (station(), station(), station());
    let host = Running::host(DEFAULT, &one);
    let mut first = Running::peer("FIRST", &host, DEFAULT, &two);
    first
        .sees(
            "connected",
            |event| matches!(event, SyncEvent::Status(s) if s.state == SyncState::Connected),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    put(&three, &qso("SP1AAA", "120000")).await;
    let _second = Running::peer("SECOND", &host, DEFAULT, &three);
    until("the first station gets it too", || calls(&two).len() == 1).await;
    first.pump();
    let errors = |event: &&SyncEvent| matches!(event, SyncEvent::Error(_));
    let error = first.seen.iter().find(errors);
    assert!(error.is_none(), "over the open connection: {error:?}");
}

/// Sygnał życia przerywa odbiór także w środku ramki; reszta tej ramki nie jest nową ramką.
#[tokio::test]
async fn v160_7b_an_interrupted_read_keeps_the_frame() {
    use super::crypto::{build_aad, encrypt_payload};
    use tokio::io::AsyncWriteExt;
    let (key, id) = (
        [7; super::crypto::KEY_LEN],
        [3; super::crypto::SESSION_ID_LEN],
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut other = tokio::net::TcpStream::connect(address).await.unwrap();
    other.set_nodelay(true).unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let mut session = SyncSession::new(stream, key, id, 0, 1, "A".into());
    for (counter, cut) in [2, 4, 30].into_iter().enumerate() {
        let plain = Message::Ping.to_json().unwrap();
        let aad = build_aad(&id, 1, counter as u64);
        let sealed = encrypt_payload(&key, &aad, &plain).unwrap();
        let mut frame = super::frame::encode_length(sealed.len()).to_vec();
        frame.extend(sealed);
        other.write_all(&frame[..cut]).await.unwrap();
        let early = tokio::time::timeout(Duration::from_millis(200), session.recv()).await;
        assert!(early.is_err(), "{cut}: {early:?}");
        other.write_all(&frame[cut..]).await.unwrap();
        let whole = tokio::time::timeout(Duration::from_secs(20), session.recv()).await;
        assert!(matches!(whole, Ok(Ok(Message::Ping))), "{cut}: {whole:?}");
    }
}

/// `G-07-MED-04`: obie stacje naraz wysyłają więcej, niż mieszczą kolejki i bufory gniazda.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_7b_two_large_logs_do_not_block_each_other() {
    let (one, two) = (
        Arc::new(MemorySyncStore::new()),
        Arc::new(MemorySyncStore::new()),
    );
    let filler = "x".repeat(700_000);
    for n in 0..QUEUE_CAPACITY + 20 {
        for (store, prefix) in [(&one, "SP"), (&two, "DL")] {
            let mut large = qso(&format!("{prefix}{n}ABC"), "120000");
            large.comment = Some(filler.clone());
            store.insert_test_qso("DEFAULT", large);
        }
    }
    let (tx, host_events) = channel();
    let journal = || Some("DEFAULT".to_string());
    let addr = "127.0.0.1:0".parse().unwrap();
    let host = SyncHost::bind_with_store(
        addr,
        "HOST".into(),
        SECRET.into(),
        journal(),
        Some(one.clone()),
        tx,
    );
    let host = host.await.unwrap();
    let (tx, _peer_events) = channel();
    let _peer = SyncPeer::start_with_store(
        host.local_addr(),
        "PEER".into(),
        SECRET.into(),
        journal(),
        Some(two.clone()),
        tx,
    );
    let all = 2 * (QUEUE_CAPACITY + 20);
    let deadline = Instant::now() + Duration::from_secs(240);
    while one.count("DEFAULT") < all || two.count("DEFAULT") < all {
        assert!(
            Instant::now() < deadline,
            "{} and {} of {all}",
            one.count("DEFAULT"),
            two.count("DEFAULT")
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let errors = std::iter::from_fn(|| host_events.try_recv().ok())
        .filter(|event| matches!(event, SyncEvent::Error(_)))
        .count();
    assert_eq!(errors, 0);
}

/// Wiadomości dokładnie takie, jakie zna `1.5.0`: nieznana kończy tam połączenie.
#[derive(serde::Deserialize, serde::Serialize, Debug)]
enum OldMessage {
    Hello {
        station: String,
    },
    Qso(Box<QsoRecord>),
    Inventory {
        journal: String,
        identities: Vec<QsoIdentity>,
        last: bool,
    },
    Request {
        identities: Vec<QsoIdentity>,
        last: bool,
    },
    Records {
        qsos: Vec<QsoRecord>,
        last: bool,
    },
    Ping,
    Pong,
    Bye,
}

/// Stacja, która mówi jak `1.5.0`: samo `Hello { station }` i tylko stare wiadomości.
struct OldStation {
    session: SyncSession,
    heard: Vec<OldMessage>,
}

impl OldStation {
    async fn send(&self, msg: OldMessage) {
        let json = serde_json::to_vec(&msg).unwrap();
        let msg = Message::from_json(&json).unwrap();
        self.session.send(msg).await.unwrap();
    }

    /// Czyta do wiadomości, której szuka test. Każda musi być zrozumiała dla `1.5.0`.
    async fn hears(&mut self, wanted: impl Fn(&OldMessage) -> bool) {
        let reading = async {
            loop {
                let json = self.session.recv().await.unwrap().to_json().unwrap();
                let msg: OldMessage = serde_json::from_slice(&json)
                    .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&json)));
                let found = wanted(&msg);
                self.heard.push(msg);
                if found {
                    break;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(30), reading)
            .await
            .expect("the message must come");
    }

    /// Wymiana spisów i QSO tak jak w `1.5.0`: stacja ma `own`, a prosi o wszystko, czego nie ma.
    async fn exchange(&mut self, own: &[QsoRecord]) {
        self.send(OldMessage::Inventory {
            journal: "DEFAULT".into(),
            identities: own.iter().map(QsoRecord::identity).collect(),
            last: true,
        })
        .await;
        self.hears(|msg| matches!(msg, OldMessage::Inventory { last: true, .. }))
            .await;
        let missing: Vec<QsoIdentity> = self
            .heard
            .iter()
            .filter_map(|msg| match msg {
                OldMessage::Inventory { identities, .. } => Some(identities.clone()),
                _ => None,
            })
            .flatten()
            .filter(|identity| own.iter().all(|qso| qso.identity() != *identity))
            .collect();
        self.send(OldMessage::Request {
            identities: missing,
            last: true,
        })
        .await;
        self.hears(|msg| matches!(msg, OldMessage::Request { last: true, .. }))
            .await;
        let Some(OldMessage::Request { identities, .. }) = self.heard.last() else {
            unreachable!()
        };
        let qsos = own
            .iter()
            .filter(|qso| identities.contains(&qso.identity()))
            .cloned()
            .collect();
        self.send(OldMessage::Records { qsos, last: true }).await;
        if !self
            .heard
            .iter()
            .any(|msg| matches!(msg, OldMessage::Records { .. }))
        {
            self.hears(|msg| matches!(msg, OldMessage::Records { last: true, .. }))
                .await;
        }
    }

    fn got(&self) -> Vec<String> {
        let mut calls: Vec<String> = self
            .heard
            .iter()
            .filter_map(|msg| match msg {
                OldMessage::Records { qsos, .. } => Some(qsos),
                _ => None,
            })
            .flatten()
            .map(|qso| qso.callsign.clone())
            .collect();
        calls.sort();
        calls
    }
}

async fn old_client(host: &Running) -> OldStation {
    let addr = host.service.local_addr().unwrap();
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", addr.port())).await;
    let joined = peer_handshake(stream.unwrap(), "OLD", SECRET).await;
    OldStation {
        session: joined.unwrap().session,
        heard: Vec::new(),
    }
}

/// Host `1.6` ze stacją `1.5.0`: QSO idą w obie strony, nieznana wiadomość nie wychodzi nigdy, a
/// usunięte QSO tylko czeka na decyzję.
#[tokio::test]
async fn v160_7b_a_host_works_with_a_1_5_0_station() {
    let log = station();
    let gone = qso("SP1AAA", "120000");
    let id = put(&log, &gone).await;
    put(&log, &qso("SP2BBB", "120100")).await;
    remove(&log, id).await;
    let mut host = Running::host(DEFAULT, &log);
    let mut old = old_client(&host).await;
    old.hears(|msg| matches!(msg, OldMessage::Hello { .. }))
        .await;
    old.exchange(&[gone.clone(), qso("SP3CCC", "120200")]).await;
    until("the new contact arrives", || calls(&log).len() == 2).await;
    host.sees("the deleted one waits", |event| {
        matches!(event, SyncEvent::Held { .. })
    })
    .await;
    assert_eq!(calls(&log), ["SP2BBB", "SP3CCC"]);
    assert_eq!(old.got(), ["SP2BBB"]);

    host.service.propose(vec![ProposedChange {
        journal: "DEFAULT".into(),
        before: Box::new(qso("SP3CCC", "120200")),
        after: None,
    }]);
    let live = qso("SP4DDD", "120300");
    host.service.broadcast(&live);
    old.hears(|msg| matches!(msg, OldMessage::Qso(_))).await;
    old.send(OldMessage::Qso(Box::new(qso("SP5EEE", "120400"))))
        .await;
    until("a live contact arrives", || {
        host.pump();
        calls(&log).contains(&"SP5EEE".into())
    })
    .await;
    host.service.fetch("OLD", &[gone.identity()]);
    old.hears(|msg| matches!(msg, OldMessage::Request { identities, .. } if identities.len() == 1))
        .await;
    old.send(OldMessage::Records {
        qsos: vec![gone],
        last: true,
    })
    .await;
    until("the operator fetched it", || calls(&log).len() == 4).await;
}

/// Stacja `1.6` łączy się z Hostem `1.5.0`.
#[tokio::test]
async fn v160_7b_a_client_works_with_a_1_5_0_host() {
    let log = station();
    let old_version = qso("SP1AAA", "120000");
    let id = put(&log, &old_version).await;
    rename(&log, id, "SP1AAB").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let role = SyncRole::Peer {
        host: "127.0.0.1".into(),
        port: listener.local_addr().unwrap().port(),
    };
    let mut peer = Running::start(role, "PEER", DEFAULT, &log);
    let (stream, _) = listener.accept().await.unwrap();
    let salt = random_salt();
    let key = derive_key(SECRET, &salt).unwrap();
    let joined = host_handshake(stream, "OLD", &salt, &key).await.unwrap();
    let mut old = OldStation {
        session: joined.session,
        heard: Vec::new(),
    };
    old.send(OldMessage::Hello {
        station: "OLD".into(),
    })
    .await;
    old.exchange(&[old_version, qso("SP2BBB", "120100")]).await;
    until("the new contact arrives", || calls(&log).len() == 2).await;
    peer.sees("the old version waits", |event| {
        matches!(event, SyncEvent::Held { .. })
    })
    .await;
    assert_eq!(calls(&log), ["SP1AAB", "SP2BBB"]);
    peer.service.propose(vec![ProposedChange {
        journal: "DEFAULT".into(),
        before: Box::new(qso("SP2BBB", "120100")),
        after: None,
    }]);
    peer.service.broadcast(&qso("SP4DDD", "120300"));
    old.hears(|msg| matches!(msg, OldMessage::Qso(_))).await;
}

/// Stacja `1.5.0` w innym dzienniku zapisałaby QSO pod obcą nazwą, więc go nie dostaje.
#[tokio::test]
async fn v160_7b_a_1_5_0_station_in_another_journal_gets_nothing() {
    let log = station();
    put(&log, &qso("SP2BBB", "120100")).await;
    let mut host = Running::host(DEFAULT, &log);
    let mut old = old_client(&host).await;
    old.send(OldMessage::Inventory {
        journal: "CONTEST".into(),
        identities: vec![qso("SP1AAA", "120000").identity()],
        last: true,
    })
    .await;
    host.sees("both journals are named", |event| {
        matches!(event, SyncEvent::OtherJournal { theirs, ours, .. }
            if theirs.id == "CONTEST" && ours.name == DEFAULT.1)
    })
    .await;
    host.service.broadcast(&qso("SP4DDD", "120300"));
    let mut foreign = qso("SP5EEE", "120400");
    foreign.journal_id = Some("CONTEST".into());
    old.send(OldMessage::Qso(Box::new(foreign))).await;
    old.send(OldMessage::Ping).await;
    old.hears(|msg| matches!(msg, OldMessage::Pong)).await;
    host.pump();
    assert!(
        !old.heard
            .iter()
            .any(|msg| matches!(msg, OldMessage::Qso(_) | OldMessage::Request { .. }))
    );
    assert_eq!(calls(&log), ["SP2BBB"]);
}

/// `RG-3-MED-07`: dopóki stacja `1.5.0` nie powie, w jakim dzienniku pracuje, QSO na żywo czeka.
/// Do wspólnego dziennika potem wychodzi, do obcego nie.
#[tokio::test]
async fn v160_7c_a_live_contact_waits_for_the_journal_of_a_1_5_0_station() {
    for (journal, comes) in [("DEFAULT", true), ("CONTEST", false)] {
        let log = station();
        let host = Running::host(DEFAULT, &log);
        let mut old = old_client(&host).await;
        old.hears(|msg| matches!(msg, OldMessage::Inventory { last: true, .. }))
            .await;
        host.service.broadcast(&qso("SP4DDD", "120300"));
        old.send(OldMessage::Ping).await;
        old.hears(|msg| matches!(msg, OldMessage::Pong)).await;
        let live = |msg: &OldMessage| matches!(msg, OldMessage::Qso(_));
        assert!(!old.heard.iter().any(live), "the journal is not known yet");
        old.send(OldMessage::Inventory {
            journal: journal.into(),
            identities: Vec::new(),
            last: true,
        })
        .await;
        if comes {
            old.hears(live).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        old.send(OldMessage::Ping).await;
        old.hears(|msg| matches!(msg, OldMessage::Pong)).await;
        let count = old.heard.iter().filter(|msg| live(msg)).count();
        assert_eq!(count, usize::from(comes), "{journal}");
    }
}

/// `RD-6-MED-01`: stacja usunęła QSO, druga też je usunęła na jej prośbę, a pierwsza cofnęła
/// usunięcie. Druga dostaje pytanie, a po zgodzie QSO wraca do niej.
#[tokio::test]
async fn v160_7c_an_undone_deletion_is_offered_to_the_other_station() {
    let (one, two) = (station(), station());
    let back = qso("SP1AAA", "120000");
    let mut host = Running::host(DEFAULT, &one);
    let mut peer = Running::peer("PEER", &host, DEFAULT, &two);
    peer.sees(
        "connected",
        |event| matches!(event, SyncEvent::Status(s) if s.state == SyncState::Connected),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    put(&one, &back).await;
    let id = put(&two, &back).await;
    remove(&two, id).await;
    host.service.propose(vec![ProposedChange {
        journal: "DEFAULT".into(),
        before: Box::new(back.clone()),
        after: Some(Box::new(back.clone())),
    }]);
    peer.sees("the question", |event| {
        matches!(event, SyncEvent::Held { .. })
    })
    .await;
    assert_eq!(
        calls(&two),
        Vec::<String>::new(),
        "only the operator decides"
    );
    peer.service.fetch("HOST", &[back.identity()]);
    until("the contact returns", || calls(&two) == ["SP1AAA"]).await;
    host.pump();
}

/// `RG-3-MED-03`: zajęta baza wstrzymuje odbiór, ale połączenie działa dalej, a żadna propozycja
/// ani QSO nie ginie i nie zbiera się w pamięci bez granicy.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_7c_a_busy_log_slows_the_other_station_and_loses_nothing() {
    const PARTS: usize = 400;
    let log = station();
    let mut ids = Vec::new();
    for n in 0..2 {
        ids.push(put(&log, &qso(&format!("SP{n}AAA"), "120000")).await);
    }
    let mut host = Running::host(DEFAULT, &log);
    let addr = host.service.local_addr().unwrap();
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", addr.port())).await;
    let joined = peer_handshake(stream.unwrap(), "PEER", SECRET).await;
    let mut session = joined.unwrap().session;
    let empty = Message::Inventory {
        journal: "DEFAULT".into(),
        identities: Vec::new(),
        last: true,
    };
    session.sender().send(empty).await.unwrap();
    while !matches!(session.recv().await.unwrap(), Message::Inventory { .. }) {}
    let (held, ready) = channel();
    let (release, released) = channel::<()>();
    let db = log.db().clone();
    let busy = std::thread::spawn(move || {
        db.write_blocking(move |_| {
            held.send(()).unwrap();
            let _ = released.recv();
            Ok(())
        })
        .unwrap();
    });
    ready.recv().unwrap();
    let sender = session.sender();
    let big = "x".repeat(200_000);
    let sending = tokio::spawn(async move {
        let first = vec![qso("SP9ZZZ", "130000")];
        for qsos in [first.clone(), first] {
            let _ = sender.send(Message::Records { qsos, last: true }).await;
        }
        for _ in 0..PARTS {
            let mut before = qso("SP0AAA", "120000");
            before.comment = Some(big.clone());
            let changes = vec![ProposedChange {
                journal: "DEFAULT".into(),
                before: Box::new(before),
                after: None,
            }];
            let _ = sender.send(Message::Proposal { changes }).await;
        }
    });
    // Host nie czyta, ale odzywa się dalej: bez tego druga stacja zerwałaby połączenie.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !sending.is_finished(),
        "the other station must be slowed down"
    );
    host.service.broadcast(&qso("SP4DDD", "120300"));
    let heard = tokio::time::timeout(Duration::from_secs(5), async {
        while !matches!(session.recv().await.unwrap(), Message::Qso(_)) {}
    });
    heard.await.expect("the session still works");
    release.send(()).unwrap();
    let reading = tokio::spawn(async move { while session.recv().await.is_ok() {} });
    sending.await.unwrap();
    until("every proposal arrives", || {
        host.pump();
        host.proposed().len() == PARTS
    })
    .await;
    assert!(calls(&log).contains(&"SP9ZZZ".to_string()));
    busy.join().unwrap();
    reading.abort();
}

/// Magazyn, który nigdy nie odpowiada: spis dziennika nie wychodzi, więc nikt nie czyta kolejki.
struct StuckStore;

impl SyncStore for StuckStore {
    fn inventory<'a>(&'a self, _: &'a str) -> store::StoreFuture<'a, HashSet<QsoIdentity>> {
        Box::pin(std::future::pending())
    }
    fn records_for<'a>(
        &'a self,
        _: &'a str,
        _: &'a HashSet<QsoIdentity>,
    ) -> store::StoreFuture<'a, Vec<QsoRecord>> {
        Box::pin(std::future::pending())
    }
    fn import<'a>(&'a self, _: &'a str, _: Vec<QsoRecord>) -> store::StoreFuture<'a, usize> {
        Box::pin(std::future::pending())
    }
}

/// `RG-3-MED-03`: puste spisy też zajmują miejsce w kolejce. Zalew kończy sesję, a nie pamięć.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_7c_a_flood_of_empty_lists_ends_the_session() {
    let (events, _seen) = channel();
    let config = SyncConfig {
        role: SyncRole::Host { port: 0 },
        secret: SECRET.into(),
        station: "HOST".into(),
        journal: "DEFAULT".into(),
    };
    let journal = JournalTag::unnamed("DEFAULT");
    let host = SyncService::start_in(journal, config, Arc::new(StuckStore), events).unwrap();
    let port = host.local_addr().unwrap().port();
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await;
    let joined = peer_handshake(stream.unwrap(), "PEER", SECRET).await;
    let mut session = joined.unwrap().session;
    let sender = session.sender();
    let reading = tokio::spawn(async move { while session.recv().await.is_ok() {} });
    for _ in 0..60_000 {
        let empty = Message::Inventory {
            journal: "DEFAULT".into(),
            identities: Vec::new(),
            last: false,
        };
        if sender.send(empty).await.is_err() {
            break;
        }
    }
    let ended = tokio::time::timeout(Duration::from_secs(10), reading).await;
    assert!(ended.is_ok(), "the host keeps every empty list in memory");
}
