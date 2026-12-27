// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! `v1.6.0` 5B: pola dodatkowe w uzupełnianiu braków (ustalenie I), `Bye` przy zatrzymaniu
//! (`F-LOW-11`) i stan po `stop()` (`R3-LOW-03`).

use super::*;
use crate::core::awards::AwardsEngine;
use crate::core::database::{DbHandle, LogDatabase};
use crate::core::ingest::QsoIngestor;
use crate::core::qso::QsoRecord;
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

/// QSO `n` z polami, których program nie zna.
fn qso(n: usize) -> QsoRecord {
    let mut qso = QsoRecord::new(format!("DL{n}ABC"), "20m", "CW");
    qso.qso_date = "20261018".into();
    qso.time_on = format!("15{:02}00", n % 60);
    qso.freq = Some(14.025);
    qso.extra_fields = vec![
        ("APP_INNY_POLE".into(), format!("wartość {n}")),
        ("RX_PWR".into(), "100".into()),
    ];
    qso
}

async fn put(store: &QsoIngestor, qso: QsoRecord) {
    let write = store.db().write(move |db| db.insert_qso(&qso));
    write.await.unwrap();
}

/// Cały dziennik z polami dodatkowymi; bez `id`, które każda baza nadaje sama.
async fn log_of(store: &QsoIngestor) -> Vec<QsoRecord> {
    let read = store
        .db()
        .read(|db| db.get_all_qsos_for_journal_with_extras("DEFAULT"));
    let mut log = read.await.unwrap();
    for qso in &mut log {
        qso.id = None;
    }
    log.sort_by(|a, b| a.callsign.cmp(&b.callsign));
    log
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn host(
    journal: Option<String>,
    store: Option<Arc<dyn SyncStore>>,
) -> (SyncHost, Receiver<SyncEvent>) {
    let (tx, rx) = channel();
    let addr = "127.0.0.1:0".parse().unwrap();
    let host = SyncHost::bind_with_store(addr, "HOST".into(), SECRET.into(), journal, store, tx);
    (host.await.unwrap(), rx)
}

async fn client(host: &SyncHost) -> SyncSession {
    let stream = tokio::net::TcpStream::connect(host.local_addr()).await;
    let joined = peer_handshake(stream.unwrap(), "PEER", SECRET).await;
    joined.unwrap().session
}

/// QSO z polami dodatkowymi jest po uzupełnieniu braków identyczne na obu stacjach.
#[tokio::test]
async fn v160_5b_catch_up_keeps_extra_fields_on_both_stations() {
    let (one, two) = (station(), station());
    for n in 1..=3 {
        put(&one, qso(n)).await;
        put(&two, qso(n + 10)).await;
    }
    put(&one, qso(20)).await;
    put(&two, qso(20)).await;
    let journal = || Some("DEFAULT".to_string());
    let (mut host, _events) = host(journal(), Some(Arc::new(one.clone()))).await;
    let (tx, _peer_events) = channel();
    let store: Arc<dyn SyncStore> = Arc::new(two.clone());
    let addr = host.local_addr();
    let mut peer = SyncPeer::start_with_store(
        addr,
        "PEER".into(),
        SECRET.into(),
        journal(),
        Some(store),
        tx,
    );
    let full = |store: &QsoIngestor| {
        let count = store.db().read_blocking(LogDatabase::count_all);
        count.unwrap() == 7
    };
    until("both logs are complete", || full(&one) && full(&two)).await;
    let log = log_of(&one).await;
    assert_eq!(log, log_of(&two).await);
    assert!(log.iter().all(|qso| qso.extra_fields.len() == 2));
    peer.stop();
    host.stop();
}

/// Starsza strona nie wysyła pól dodatkowych: rekord bez nich jest przyjmowany, a jej prośba
/// dostaje rekord, w którym nowe pole jest zwykłym dodatkowym kluczem JSON.
#[tokio::test]
async fn v160_5b_an_older_station_still_exchanges_records() {
    let store = station();
    put(&store, qso(1)).await;
    let (mut host, _events) = host(Some("DEFAULT".into()), Some(Arc::new(store.clone()))).await;
    let mut old = client(&host).await;
    let mut plain = qso(2);
    plain.extra_fields.clear();
    let records = Message::Records {
        qsos: vec![plain.clone()],
        last: true,
    };
    let json = records.to_json().unwrap();
    assert!(!String::from_utf8_lossy(json.as_ref()).contains("extra_fields"));
    old.send(records).await.unwrap();
    let request = Message::Request {
        identities: vec![qso(1).identity()],
        last: true,
    };
    old.send(request).await.unwrap();
    let sent = loop {
        if let Message::Records { qsos, .. } = old.recv().await.unwrap() {
            break qsos;
        }
    };
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].extra_fields, qso(1).extra_fields);
    until("the plain record is stored", || {
        let count = store.db().read_blocking(LogDatabase::count_all);
        count.unwrap() == 2
    })
    .await;
    host.stop();
}

/// Z dziennika czytane są tylko rekordy, o które ktoś prosi.
#[tokio::test]
async fn v160_5b_only_wanted_records_are_read() {
    let store = station();
    for n in 1..=5 {
        put(&store, qso(n)).await;
    }
    let wanted: HashSet<_> = [qso(2).identity(), qso(4).identity(), qso(9).identity()].into();
    let found = store.records_for("DEFAULT", &wanted).await.unwrap();
    let calls: Vec<_> = found.iter().map(|qso| qso.callsign.as_str()).collect();
    assert_eq!(calls, ["DL2ABC", "DL4ABC"]);
    assert!(found.iter().all(|qso| qso.extra_fields.len() == 2));
    let other = store.records_for("INNY", &wanted).await.unwrap();
    assert_eq!(other, Vec::<QsoRecord>::new());
}

async fn says_bye(session: &mut SyncSession) -> bool {
    let last = async {
        loop {
            match session.recv().await {
                Ok(Message::Bye) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), last)
        .await
        .expect("the session must end")
}

/// `stop()` po obu stronach: druga strona dostaje `Bye`, a nie zerwane połączenie.
#[tokio::test]
async fn v160_5b_stop_lets_the_goodbye_out() {
    let (mut server, _events) = host(None, None).await;
    let mut sessions = [client(&server).await, client(&server).await];
    until("both connected", || server.connected_peers() == 2).await;
    server.stop();
    for session in &mut sessions {
        assert!(says_bye(session).await, "host");
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tx, _events) = channel();
    let addr = listener.local_addr().unwrap();
    let mut peer = SyncPeer::start(addr, "PEER".into(), SECRET.into(), tx);
    let (stream, _) = listener.accept().await.unwrap();
    let salt = random_salt();
    let key = derive_key(SECRET, &salt).unwrap();
    let mut session = host_handshake(stream, "HOST", &salt, &key)
        .await
        .unwrap()
        .session;
    let hello = Message::Hello {
        station: "HOST".into(),
    };
    session.send(hello).await.unwrap();
    until("peer connected", || peer.is_connected()).await;
    peer.stop();
    assert!(!peer.is_connected());
    assert!(says_bye(&mut session).await, "peer");
}

/// Druga strona, która nic nie czyta, nie wydłuża zamykania ponad limit.
#[tokio::test]
async fn v160_5b_a_silent_station_does_not_hold_the_goodbye() {
    let (server, _events) = host(None, None).await;
    let mut session = client(&server).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (_silent, _) = listener.accept().await.unwrap();
    let mut stuck = SyncSession::new(stream, [1; KEY_LEN], [2; SESSION_ID_LEN], 0, 1, "X".into());
    let mut large = qso(1);
    large.comment = Some("x".repeat(200_000));
    let large = Message::Qso(Box::new(large));
    while stuck.sender().try_send(large.clone()).is_ok() {
        tokio::task::yield_now().await;
    }
    let started = Instant::now();
    stuck.shutdown().await;
    assert!(started.elapsed() >= BYE_LIMIT, "the queue was full");
    assert!(started.elapsed() < BYE_LIMIT * 10);
    session.shutdown().await;
}

/// Po `SyncHost::stop()` ostatnim stanem jest „zatrzymany”.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_5b_nothing_listens_after_stop() {
    let (mut server, events) = host(None, None).await;
    let mut sessions = Vec::new();
    for _ in 0..4 {
        sessions.push(client(&server).await);
    }
    until("all connected", || server.connected_peers() == 4).await;
    server.stop();
    for session in &mut sessions {
        says_bye(session).await;
    }
    drop(sessions);
    drop(server);
    // Kanał zamyka się, gdy skończy się ostatnie zadanie hosta.
    let mut states = Vec::new();
    until("every task of the host ends", || {
        loop {
            match events.try_recv() {
                Ok(SyncEvent::Status(status)) => states.push(status.state),
                Ok(_) => {}
                Err(end) => return end == std::sync::mpsc::TryRecvError::Disconnected,
            }
        }
    })
    .await;
    let stopped = states.iter().position(|s| *s == SyncState::Starting);
    let after = &states[stopped.expect("stop is announced")..];
    assert!(!after.contains(&SyncState::Listening), "{states:?}");
}
