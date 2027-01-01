// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wykonawca kolejki na atrapach serwisów na `127.0.0.1`. Odpowiedzi są ułożone według opisów
//! serwisów, nie nagrane z serwisów.

use super::*;
use crate::core::database::ChangeOrigin;
use crate::core::database::history::{ChangeOutcome, RecordChange};
use crate::core::database::upload_queue::{Enqueue, QueueAction};
use crate::core::qso::QsoRecord;
use crate::core::qso_change::{OnConflict, diff};
use crate::core::upload_outcome::detects_duplicates;
use crate::core::upload_state::upload_status;
use std::io::{Read, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const HTTP_SERVICES: [UploadTarget; 6] = [
    UploadTarget::Eqsl,
    UploadTarget::ClubLog,
    UploadTarget::Qrz,
    UploadTarget::HamQth,
    UploadTarget::Cloudlog,
    UploadTarget::HrdLog,
];

/// Co atrapa robi z najbliższym żądaniem; bez wpisu odpowiada jak zdrowy serwis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Zapisuje QSO i zrywa połączenie bez odpowiedzi.
    LostReply,
    /// Zapisuje QSO i ucina treść odpowiedzi.
    CutReply,
    /// Zapisuje QSO i odpowiada stroną HTML z kodem 200.
    Html,
    /// Niczego nie zapisuje i odpowiada kodem (z `Retry-After`).
    Status(u16, Option<u64>),
}

#[derive(Default)]
struct State {
    /// QSO zapisane w serwisie; powtórzenie znaku to duplikat.
    records: Vec<String>,
    /// Treść każdego żądania, w kolejności.
    bodies: Vec<String>,
    faults: Vec<Fault>,
    requests: usize,
    /// Co dzieje się w programie, gdy serwis ma już żądanie, a odpowiedzi jeszcze nie ma.
    meanwhile: Option<Box<dyn FnOnce() + Send>>,
}

/// Serwis na `127.0.0.1`: czyta QSO z żądania i rozpoznaje duplikaty tylko tam, gdzie robi to
/// prawdziwy serwis.
struct Fake {
    base: String,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.base.trim_start_matches("http://"));
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn calls(body: &str) -> Vec<String> {
    adif_field(body, "CALL")
}

/// Wartości jednego pola ze wszystkich QSO w żądaniu. Reszta żądania (np. losowy separator
/// `multipart`) nie ma wpływu na wynik.
fn adif_field(body: &str, name: &str) -> Vec<String> {
    let body = if body.contains("<CALL:") {
        body.to_string()
    } else {
        percent_decode(body)
    };
    body.split(&format!("<{name}:"))
        .skip(1)
        .filter_map(|rest| rest.split_once('>'))
        .filter_map(|(len, rest)| rest.get(..len.parse::<usize>().ok()?).map(str::to_string))
        .collect()
}

fn read_request(stream: &mut std::net::TcpStream) -> Option<(String, String)> {
    let mut data = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if data.len() >= head.len() + 4 + length {
                return Some((head.to_string(), body.to_string()));
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return None,
            Ok(n) => data.extend_from_slice(&buffer[..n]),
        }
    }
}

/// Odpowiedź zdrowego serwisu po zapisaniu `added` z `total` QSO.
fn healthy(path: &str, added: usize, total: usize) -> (u16, String) {
    let duplicate = added < total;
    match path {
        p if p.contains("eqsl") => (
            200,
            format!(
                "<!-- Reply form eQSL.cc ADIF Real-time Interface -->{}Result: {added} out of \
                 {total} records added<BR>",
                "Warning: Bad record: Duplicate<BR>\n".repeat(total - added)
            ),
        ),
        p if p.contains("qrz") && duplicate => (
            200,
            "RESULT=FAIL&REASON=Unable to add QSO to database: duplicate&COUNT=0".into(),
        ),
        p if p.contains("qrz") => (200, "RESULT=OK&LOGID=77&COUNT=1".into()),
        p if p.contains("hrdlog") => (
            200,
            "<HrdLog><NewEntry><insert>1</insert></NewEntry></HrdLog>".into(),
        ),
        p if p.contains("api/qso") => (201, r#"{"status":"created","messages":[]}"#.into()),
        _ => (200, "OK".into()),
    }
}

impl Fake {
    fn start(faults: &[Fault]) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            faults: faults.iter().rev().copied().collect(),
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, stopped) = (Arc::clone(&state), Arc::clone(&stop));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let Some((head, body)) = read_request(&mut stream) else {
                    continue;
                };
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let mut state = shared.lock().unwrap();
                state.requests += 1;
                if let Some(meanwhile) = state.meanwhile.take() {
                    meanwhile();
                }
                let fault = state.faults.pop();
                if let Some(Fault::Status(status, retry)) = fault {
                    let retry = retry.map_or(String::new(), |s| format!("Retry-After: {s}\r\n"));
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} X\r\n{retry}Content-Length: 2\r\n\
                         Connection: close\r\n\r\nno"
                    );
                    continue;
                }
                // Kilka QSO wolno wysłać do eQSL tylko plikiem.
                let file = head.to_ascii_lowercase().contains("multipart/form-data")
                    && body.contains("name=\"Filename\"; filename=");
                if path.contains("eqsl") && !file {
                    let text = "Error: Only one QSO in ADIFData";
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{text}",
                        text.len()
                    );
                    continue;
                }
                let sent = calls(&body);
                state.bodies.push(percent_decode(&body));
                let recognises = ["eqsl", "clublog", "qrz"].iter().any(|s| path.contains(s));
                let mut added = 0;
                for call in &sent {
                    if !(recognises && state.records.contains(call)) {
                        state.records.push(call.clone());
                        added += 1;
                    }
                }
                let (status, text) = match fault {
                    Some(Fault::LostReply) => continue,
                    Some(Fault::Html) => (200, "<html><body>Welcome</body></html>".to_string()),
                    _ => healthy(&path, added, sent.len()),
                };
                let length = text.len()
                    + if fault == Some(Fault::CutReply) {
                        40
                    } else {
                        0
                    };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} OK\r\nContent-Length: {length}\r\n\
                     Connection: close\r\n\r\n{text}"
                );
            }
        });
        Self { base, state, stop }
    }

    fn records(&self) -> Vec<String> {
        let mut records = self.state.lock().unwrap().records.clone();
        records.sort();
        records
    }

    fn requests(&self) -> usize {
        self.state.lock().unwrap().requests
    }
}

fn credentials(base: &str) -> UploadCredentials {
    let secret = |name: &str| format!("TEST_SECRET_DO_NOT_USE_{name}");
    UploadCredentials {
        lotw_tqsl_path: "/nonexistent/tqsl".into(),
        lotw_station_location: "TEST".into(),
        eqsl_username: "SP6INA".into(),
        eqsl_password: secret("EQSL"),
        clublog_callsign: "SP6INA".into(),
        clublog_email: "test@example.invalid".into(),
        clublog_password: secret("CLUBLOG"),
        clublog_api_key: secret("CLUBKEY"),
        clublog_token: String::new(),
        clublog_account_callsign: String::new(),
        qrz_api_key: secret("QRZ"),
        hamqth_username: "SP6INA".into(),
        hamqth_password: secret("HAMQTH"),
        cloudlog_url: base.to_string(),
        cloudlog_api_key: secret("CLOUDLOG"),
        cloudlog_station_id: "1".into(),
        cloudlog_is_wavelog: false,
        hrdlog_username: "SP6INA".into(),
        hrdlog_upload_code: secret("HRDLOG"),
    }
}

const CALLS: [&str; 3] = ["SP1AAA", "SP2BBB", "SP3CCC"];

fn log_with(target: UploadTarget) -> (DbHandle, Vec<i64>) {
    let db = LogDatabase::open_in_memory().unwrap();
    let ids = CALLS
        .iter()
        .enumerate()
        .map(|(n, call)| {
            let mut qso = QsoRecord::new(*call, "20m", "CW");
            qso.qso_date = "20261225".into();
            qso.time_on = format!("12{n:02}00");
            let id = db.insert_qso(&qso).unwrap();
            db.enqueue_upload(id, target, Enqueue::Now).unwrap();
            id
        })
        .collect();
    (DbHandle::new(Arc::new(Mutex::new(db))), ids)
}

fn on_db<T: Send + 'static>(
    db: &DbHandle,
    f: impl FnOnce(&LogDatabase) -> T + Send + 'static,
) -> T {
    db.write_blocking(move |db| Ok(f(db))).unwrap()
}

fn queue(db: &DbHandle, target: UploadTarget) -> crate::core::database::upload_queue::ServiceQueue {
    on_db(db, move |db| {
        db.upload_queue_summary()
            .unwrap()
            .remove(target.as_str())
            .unwrap_or_default()
    })
}

fn marked(db: &DbHandle, target: UploadTarget, ids: &[i64]) -> usize {
    let ids = ids.to_vec();
    on_db(db, move |db| {
        ids.iter()
            .filter(|id| {
                let qso = db.get_qso_by_id(**id).unwrap().unwrap();
                upload_status(&qso, target) == Some("Y")
            })
            .count()
    })
}

/// Każda odłożona próba ma wyjść teraz, żeby test nie czekał minut.
fn skip_waiting(db: &DbHandle) {
    on_db(db, |db| db.skip_queue_delays().unwrap());
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Uruchamia wykonawcę, aż kolejka serwisu nie ma czego wysłać; odłożone próby przyspiesza.
async fn drain(hub: &UploadHub, db: &DbHandle, target: UploadTarget) {
    until("queue", || {
        let queue = queue(db, target);
        if queue.waiting + queue.sending == 0 || queue.suspended.is_some() {
            return true;
        }
        skip_waiting(db);
        hub.wake(target);
        false
    })
    .await;
}

fn hub(db: &DbHandle, base: &str) -> (UploadHub, mpsc::Receiver<UploadEvent>) {
    UploadHub::with_endpoints(db.clone(), credentials(base), Endpoints::fake(base))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_every_service_gets_each_qso_once() {
    for target in HTTP_SERVICES {
        let fake = Fake::start(&[]);
        let (db, ids) = log_with(target);
        let (hub, events) = hub(&db, &fake.base);
        hub.start();
        drain(&hub, &db, target).await;
        assert_eq!(fake.records(), CALLS, "{target:?}");
        assert_eq!(marked(&db, target, &ids), 3, "{target:?}");
        until("view", || hub.view().of(target).total() == 0).await;
        let mut sent = Vec::new();
        until("events", || {
            sent.extend(events.try_iter());
            matches!(sent.last(), Some(UploadEvent::Settled { .. }))
        })
        .await;
        let rows: usize = sent
            .iter()
            .map(|event| match event {
                UploadEvent::Marked(ids) => ids.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(rows, 3, "{target:?}");
    }
}

/// Zerwanie, ucięta treść, HTML i 5xx: QSO nigdy nie jest w serwisie dwa razy ani nie znika.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_4b_uncertain_answers_never_duplicate_nor_lose_a_qso() {
    for target in HTTP_SERVICES {
        for fault in [
            Fault::LostReply,
            Fault::CutReply,
            Fault::Html,
            Fault::Status(500, None),
        ] {
            let fake = Fake::start(&[fault]);
            let (db, ids) = log_with(target);
            let (hub, _events) = hub(&db, &fake.base);
            hub.start();
            drain(&hub, &db, target).await;
            let left = queue(&db, target);
            let label = format!("{target:?} {fault:?} {left:?}");
            if detects_duplicates(target) {
                assert_eq!(left.total(), 0, "{label}");
            } else {
                // Bez kontroli duplikatów decyduje operator, a pozostałe QSO idą dalej.
                assert_eq!((left.unknown, left.total()), (1, 1), "{label}");
                let arrived = !matches!(fault, Fault::Status(..));
                assert_eq!(fake.records().len(), if arrived { 3 } else { 2 }, "{label}");
                let action = if arrived {
                    QueueAction::TreatAsSent
                } else {
                    QueueAction::SendAgain
                };
                on_db(&db, move |db| db.decide_queue_items(target, None, action)).unwrap();
                drain(&hub, &db, target).await;
            }
            assert_eq!(fake.records(), CALLS, "{label}");
            assert_eq!(marked(&db, target, &ids), 3, "{label}");
        }
    }
}

/// 401, 403 i 444 zatrzymują serwis po jednym żądaniu, także po ponownym uruchomieniu.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_4b_a_refusal_is_exactly_one_request() {
    for target in HTTP_SERVICES {
        for status in [401, 403, 444] {
            let fake = Fake::start(&[Fault::Status(status, None)]);
            let (db, ids) = log_with(target);
            let (first, events) = hub(&db, &fake.base);
            first.start();
            until("suspended", || queue(&db, target).suspended.is_some()).await;
            for _ in 0..5 {
                skip_waiting(&db);
                first.wake_all();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            // „Restart”: nowy wykonawca na tej samej bazie.
            on_db(&db, |db| db.recover_upload_queue(1).unwrap());
            let (second, _events) = hub(&db, &fake.base);
            second.start();
            second.wake_all();
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(fake.requests(), 1, "{target:?} {status}");
            assert!(
                events
                    .try_iter()
                    .any(|event| matches!(event, UploadEvent::Suspended { .. })),
                "{target:?}"
            );
            assert_eq!(queue(&db, target).total(), 3, "{target:?}: nothing lost");
            on_db(&db, move |db| db.resume_upload_service(target).unwrap());
            drain(&second, &db, target).await;
            assert_eq!(fake.records(), CALLS, "{target:?} {status}");
            assert_eq!(marked(&db, target, &ids), 3);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_retry_after_is_respected() {
    for target in HTTP_SERVICES {
        let fake = Fake::start(&[Fault::Status(429, Some(900))]);
        let (db, _) = log_with(target);
        let (hub, _events) = hub(&db, &fake.base);
        let before = crate::cloud::scheduler::now_unix();
        let mut tally = AttemptResult::default();
        assert_eq!(hub.0.step(target, &mut tally).await, Ok(true));
        let batch = tally.sent.len();
        assert_eq!(batch, 0);
        // Pozostałe pozycje tej samej kolejki też nie idą wcześniej.
        let queue = queue(&db, target);
        assert_eq!(queue.total(), 3, "{target:?}");
        assert!(
            queue.next_at.unwrap() >= before + 900,
            "{target:?} {queue:?}"
        );
        assert_eq!(
            hub.0.step(target, &mut tally).await,
            Ok(false),
            "{target:?}"
        );
        assert_eq!(fake.requests(), 1, "{target:?}");
    }
}

/// Awaria w każdym miejscu próby: po starcie w serwisie jest dokładnie jedno wystąpienie QSO,
/// a wynik niepewny jest widoczny.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_4b_a_crash_at_any_point_neither_duplicates_nor_loses() {
    #[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
    enum Crash {
        BeforeState,
        AfterState,
        AfterSending,
        AfterResult,
    }
    for target in HTTP_SERVICES {
        for crash in [
            Crash::BeforeState,
            Crash::AfterState,
            Crash::AfterSending,
            Crash::AfterResult,
        ] {
            let fake = Fake::start(&[]);
            let (db, ids) = log_with(target);
            let access = credentials(&fake.base);
            if crash >= Crash::AfterState {
                let most = access.batch_limit(target);
                let attempt = on_db(&db, move |db| {
                    db.take_upload_attempt(target, most, 1, &payload)
                        .unwrap()
                        .unwrap()
                });
                if crash >= Crash::AfterSending {
                    let outcomes = send(&attempt, &access, &Endpoints::fake(&fake.base)).await;
                    if crash == Crash::AfterResult {
                        on_db(&db, move |db| {
                            db.finish_upload_attempt(&attempt.plan_id, &outcomes, 2)
                                .unwrap()
                        });
                    }
                }
            }
            let sent_before = fake.records().len();
            on_db(&db, |db| db.recover_upload_queue(3).unwrap());
            let (hub, _events) = hub(&db, &fake.base);
            hub.start();
            drain(&hub, &db, target).await;
            let left = queue(&db, target);
            let label = format!("{target:?} {crash:?} {left:?}");
            let uncertain = matches!(crash, Crash::AfterState | Crash::AfterSending);
            if detects_duplicates(target) || !uncertain {
                assert_eq!(left.total(), 0, "{label}");
            } else {
                assert_eq!((left.unknown, left.total()), (1, 1), "{label}");
                let action = if sent_before > 0 {
                    QueueAction::TreatAsSent
                } else {
                    QueueAction::SendAgain
                };
                on_db(&db, move |db| db.decide_queue_items(target, None, action)).unwrap();
                drain(&hub, &db, target).await;
            }
            assert_eq!(fake.records(), CALLS, "{label}");
            assert_eq!(marked(&db, target, &ids), 3, "{label}");
        }
    }
}

/// LoTW: atrapą jest skrypt w miejscu TQSL, który dopisuje plik do „serwisu”.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_lotw_goes_through_tqsl_in_one_batch() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (tqsl, code, received) = (
        dir.path().join("tqsl"),
        dir.path().join("code"),
        dir.path().join("received"),
    );
    std::fs::write(
        &tqsl,
        format!(
            "#!/bin/sh\nfor last; do :; done\ncat \"$last\" >> '{}'\necho x >> '{}.runs'\n\
             exit \"$(cat '{}')\"\n",
            received.display(),
            received.display(),
            code.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tqsl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut access = credentials("http://127.0.0.1:1");
    access.lotw_tqsl_path = tqsl.display().to_string();
    let runs = || {
        std::fs::read_to_string(format!("{}.runs", received.display()))
            .map_or(0, |text| text.lines().count())
    };

    std::fs::write(&code, "0").unwrap();
    let (db, ids) = log_with(UploadTarget::Lotw);
    let endpoints = || Endpoints::fake("http://127.0.0.1:1");
    let (hub, _events) = UploadHub::with_endpoints(db.clone(), access.clone(), endpoints());
    hub.start();
    drain(&hub, &db, UploadTarget::Lotw).await;
    assert_eq!(runs(), 1);
    assert_eq!(calls(&std::fs::read_to_string(&received).unwrap()), CALLS);
    assert_eq!(marked(&db, UploadTarget::Lotw, &ids), 3);

    // Odmowa LoTW (kod 2): jedno uruchomienie i wstrzymanie.
    std::fs::write(&code, "2").unwrap();
    let (db, ids) = log_with(UploadTarget::Lotw);
    let (hub, _events) = UploadHub::with_endpoints(db.clone(), access, endpoints());
    hub.start();
    until("suspended", || {
        queue(&db, UploadTarget::Lotw).suspended.is_some()
    })
    .await;
    hub.wake(UploadTarget::Lotw);
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(runs(), 2);
    assert_eq!(marked(&db, UploadTarget::Lotw, &ids), 0);
}

/// QSO LoTW zrobione jako `/P` w dzienniku `SP6INA`: TQSL odmawia tylko tej paczki, pozostałe
/// wychodzą, a powód nazywa oba znaki.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_5b_another_own_call_does_not_stop_the_rest_of_lotw() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (tqsl, received) = (dir.path().join("tqsl"), dir.path().join("received"));
    std::fs::write(
        &tqsl,
        format!(
            "#!/bin/sh\nfor last; do :; done\ngrep -q STATION_CALLSIGN \"$last\" && exit 4\n\
             cat \"$last\" >> '{}'\n",
            received.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tqsl, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut access = credentials("http://127.0.0.1:1");
    access.lotw_tqsl_path = tqsl.display().to_string();
    let (db, ids) = log_with(UploadTarget::Lotw);
    let portable = ids[0];
    on_db(&db, move |db| {
        let mut home = db.get_journal("DEFAULT").unwrap().unwrap();
        home.station_callsign = "SP6INA".into();
        db.update_journal(&home).unwrap();
        let mut qso = db.get_qso_by_id(portable).unwrap().unwrap();
        qso.station_callsign = Some("SP6INA/P".into());
        db.update_qso(portable, &qso).unwrap();
    });
    let endpoints = Endpoints::fake("http://127.0.0.1:1");
    let (hub, _events) = UploadHub::with_endpoints(db.clone(), access, endpoints);
    hub.start();
    drain(&hub, &db, UploadTarget::Lotw).await;
    assert_eq!(
        calls(&std::fs::read_to_string(&received).unwrap()),
        CALLS[1..]
    );
    let left = queue(&db, UploadTarget::Lotw);
    assert_eq!((left.rejected, left.total()), (1, 1), "{left:?}");
    assert_eq!(left.suspended, None);
    let reason = left.last_reason.unwrap();
    let (own, journal, answer) = crate::core::upload_outcome::read_other_call(&reason).unwrap();
    assert_eq!((own, journal), ("SP6INA/P", "SP6INA"));
    assert!(answer.contains("TQSL"), "{answer}");
}

/// Adresy serwisów są stałe; atrapa zastępuje je tylko w testach.
#[test]
fn v160_4b_service_addresses_are_the_official_ones() {
    for (address, official) in [
        (
            crate::cloud::clublog::CLUBLOG_UPLOAD_URL,
            "https://clublog.org/putlogs.php",
        ),
        (
            crate::cloud::qrz::QRZ_LOGBOOK_URL,
            "https://logbook.qrz.com/api",
        ),
        (
            crate::cloud::hamqth::HAMQTH_UPLOAD_URL,
            "https://www.hamqth.com/qso_realtime.php",
        ),
        (
            crate::cloud::hrdlog::HRDLOG_UPLOAD_URL,
            "https://robot.hrdlog.net/NewEntry.aspx",
        ),
    ] {
        assert_eq!(address, official);
    }
}

#[test]
fn v160_4b_a_changed_login_is_seen_per_service() {
    let old = credentials("http://127.0.0.1:1");
    assert_eq!(old.changed_from(&old), Vec::<UploadTarget>::new());
    let mut new = old.clone();
    new.qrz_api_key = "TEST_SECRET_DO_NOT_USE_NEW".into();
    assert_eq!(new.changed_from(&old), [UploadTarget::Qrz]);
    new.cloudlog_station_id = "2".into();
    assert_eq!(
        new.changed_from(&old),
        [UploadTarget::Qrz, UploadTarget::Cloudlog]
    );
    for target in UploadTarget::ALL {
        assert!(old.configured(target), "{target:?}");
        assert!(!UploadCredentials::default().configured(target));
    }
    assert!(!format!("{old:?}").contains("TEST_SECRET"));
}

/// Bez danych logowania kolejka czeka, a po ich podaniu rusza sama.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_the_queue_waits_for_the_login() {
    let fake = Fake::start(&[]);
    let (db, _) = log_with(UploadTarget::Qrz);
    let mut access = credentials(&fake.base);
    access.qrz_api_key.clear();
    let (hub, _events) = UploadHub::with_endpoints(db.clone(), access, Endpoints::fake(&fake.base));
    hub.start();
    until("snapshot", || hub.view().of(UploadTarget::Qrz).waiting == 3).await;
    assert_eq!(fake.requests(), 0);
    assert_eq!(
        hub.set_credentials(credentials(&fake.base)),
        [UploadTarget::Qrz]
    );
    hub.wake(UploadTarget::Qrz);
    drain(&hub, &db, UploadTarget::Qrz).await;
    assert_eq!(fake.records(), CALLS);
}

#[test]
fn v160_4b_progress_counts_from_the_largest_queue() {
    let summary = |waiting: usize| {
        let queue = crate::core::database::upload_queue::ServiceQueue {
            waiting,
            rejected: 1,
            ..Default::default()
        };
        QueueSummary::from([(UploadTarget::Qrz.as_str(), queue)])
    };
    let target = UploadTarget::Qrz;
    let view = QueueView::default().next(summary(10));
    assert_eq!(view.progress(target), Some((0, 10)));
    let view = view.next(summary(4));
    assert_eq!(view.progress(target), Some((6, 10)));
    let view = view.next(summary(0));
    assert_eq!(view.progress(target), None);
    assert_eq!((view.decisions(), view.version), (1, 3));
    assert_eq!(view.next(summary(2)).progress(target), Some((0, 2)));
}

fn token_credentials(base: &str) -> UploadCredentials {
    UploadCredentials {
        clublog_token: crate::cloud::clublog::tests::TOKEN.into(),
        clublog_account_callsign: "SP6INA".into(),
        ..credentials(base)
    }
}

/// Zaległe QSO idą z tokenem jedną paczką, a jedno odrzucone nie zatrzymuje reszty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_a_clublog_token_sends_the_backlog_in_one_batch() {
    let target = UploadTarget::ClubLog;
    let fake = crate::cloud::clublog::tests::FakeApi::start(|_| {
        let results = r#"{"results":[{"status":"created","qsoid":1},{"status":"duplicate"},
            {"status":"rejected","message":"Bad band"}]}"#;
        (200, "", results.into())
    });
    let (db, ids) = log_with(target);
    let mut endpoints = Endpoints::fake("http://127.0.0.1:1");
    endpoints.clublog_api = fake.base.clone();
    let (hub, _events) = UploadHub::with_endpoints(
        db.clone(),
        token_credentials("http://127.0.0.1:1"),
        endpoints,
    );
    hub.start();
    drain(&hub, &db, target).await;
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /api/v1/qso/batch "));
    assert_eq!(marked(&db, target, &ids), 2);
    let left = queue(&db, target);
    assert_eq!((left.rejected, left.total()), (1, 1), "{left:?}");
}

/// Bez znaku konta z tokenem nic nie wychodzi, a odmowa zamyka też drogę zapytaniom z okna.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_a_clublog_token_needs_its_account_callsign() {
    let target = UploadTarget::ClubLog;
    let fake = crate::cloud::clublog::tests::FakeApi::start(|_| (403, "", "{}".into()));
    let (db, _) = log_with(target);
    let mut endpoints = Endpoints::fake("http://127.0.0.1:1");
    endpoints.clublog_api = fake.base.clone();
    let mut incomplete = token_credentials("http://127.0.0.1:1");
    incomplete.clublog_account_callsign.clear();
    assert!(!incomplete.configured(target));
    assert!(!format!("{incomplete:?}").contains("SECRET"));
    let (hub, _events) = UploadHub::with_endpoints(db.clone(), incomplete, endpoints);
    hub.start();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fake.requests().len(), 0);
    let changed = hub.set_credentials(token_credentials("http://127.0.0.1:1"));
    assert_eq!(changed, [target]);
    hub.wake(target);
    until("suspended", || queue(&db, target).suspended.is_some()).await;
    // Te same dane: odmowa zamyka drogę także odczytom.
    let access = token_credentials("").clublog_access().unwrap();
    let api = crate::cloud::clublog::ClubLogApi {
        base: &fake.base,
        budget: &hub.clublog_budget(),
        access: &access,
    };
    assert!(api.test().await.is_err());
    assert_eq!(fake.requests().len(), 1);
    assert_eq!(queue(&db, target).total(), 3);
}

/// Znak stacji pochodzi z QSO, a gdy go tam nie ma, z dziennika. Nigdy nie jest nim numer
/// profilu na serwerze.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_4b_the_station_callsign_is_never_a_profile_number() {
    for target in UploadTarget::ALL {
        let fake = Fake::start(&[]);
        let db = LogDatabase::open_in_memory().unwrap();
        let mut journal = db.get_all_journals().unwrap().remove(0);
        journal.station_callsign = "sp6ina".into();
        db.update_journal_station(&journal).unwrap();
        for (call, own) in [("SP1AAA", None), ("SP2BBB", Some("SP6INA/P"))] {
            let mut qso = QsoRecord::new(call, "20m", "CW");
            qso.qso_date = "20261201".into();
            qso.time_on = "1200".into();
            qso.station_callsign = own.map(str::to_string);
            let id = db.insert_qso(&qso).unwrap();
            db.enqueue_upload(id, target, Enqueue::Now).unwrap();
        }
        let mut credentials = credentials(&fake.base);
        credentials.cloudlog_station_id = "17".into();
        let mut payloads = String::new();
        while let Some(attempt) = db
            .take_upload_attempt(target, 1, u64::MAX / 4, &payload)
            .unwrap()
        {
            payloads.push_str(&attempt.payload);
            if target != UploadTarget::Lotw {
                send(&attempt, &credentials, &Endpoints::fake(&fake.base)).await;
            }
        }
        // TQSL sam wpisuje znak z lokalizacji stacji.
        if target == UploadTarget::Lotw {
            assert!(!payloads.contains("<STATION_CALLSIGN:6>"), "{payloads}");
            continue;
        }
        let bodies = fake.state.lock().unwrap().bodies.concat();
        for own in ["<STATION_CALLSIGN:6>SP6INA", "<STATION_CALLSIGN:8>SP6INA/P"] {
            assert!(bodies.contains(own), "{target:?}: {own}\n{bodies}");
        }
        assert!(!bodies.contains("<STATION_CALLSIGN:2>17"), "{target:?}");
    }
}

/// Wavelog dostaje paczki, a Cloudlog i nierozpoznany serwer po jednym QSO.
#[test]
fn v160_4b_only_a_checked_wavelog_gets_batches() {
    let mut credentials = credentials("https://log.example.com");
    assert_eq!(credentials.batch_limit(UploadTarget::Cloudlog), 1);
    credentials.cloudlog_is_wavelog = true;
    assert_eq!(
        credentials.batch_limit(UploadTarget::Cloudlog),
        WAVELOG_BATCH
    );
    assert_eq!(credentials.batch_limit(UploadTarget::Qrz), 1);
}

/// Poprawka i zakaz wpisane, gdy żądanie jest w drodze: serwis dostaje starą treść, a operator
/// widzi „zmienione po wysłaniu”; QSO z zakazem nie wychodzi.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_4b1_the_operator_edits_while_a_request_is_in_flight() {
    for target in HTTP_SERVICES {
        let fake = Fake::start(&[]);
        let (db, ids) = log_with(target);
        let (editor, edited) = (db.clone(), ids.clone());
        fake.state.lock().unwrap().meanwhile = Some(Box::new(move || {
            on_db(&editor, move |db| {
                let mut first = db.get_qso_by_id(edited[0]).unwrap().unwrap();
                first.rst_sent = "559".into();
                db.update_qso(edited[0], &first).unwrap();
                let banned = if target == UploadTarget::Eqsl {
                    "I"
                } else {
                    "N"
                };
                db.write_upload_status(target, &edited[2..], banned, None)
                    .unwrap();
            });
        }));
        let (hub, _events) = hub(&db, &fake.base);
        hub.start();
        drain(&hub, &db, target).await;
        let together = credentials(&fake.base).batch_limit(target) > 1;
        let expected = if together { &CALLS[..] } else { &CALLS[..2] };
        assert_eq!(fake.records(), expected, "{target:?}");
        // Każde wysłane QSO ma raport sprzed poprawki.
        let bodies = fake.state.lock().unwrap().bodies.concat();
        let reports = adif_field(&bodies, "RST_SENT");
        assert_eq!(
            reports,
            vec!["599"; expected.len()],
            "{target:?}: the new text went out"
        );
        let shown = on_db(&db, move |db| {
            ids.iter()
                .map(|id| {
                    let qso = db.get_qso_by_id(*id).unwrap().unwrap();
                    crate::core::upload_state::changed_after_upload(&qso, target)
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(shown, [true, false, false], "{target:?}");
    }
}

fn change_records(db: &LogDatabase, records: &[(i64, &str)], origin: ChangeOrigin) {
    let changes: Vec<RecordChange> = records
        .iter()
        .map(|(id, rst)| {
            let before = db.get_qso_by_id(*id).unwrap().unwrap();
            let mut after = before.clone();
            after.rst_sent = (*rst).into();
            RecordChange {
                id: *id,
                changes: diff(&before, &after),
            }
        })
        .collect();
    let outcome = db.with_origin(origin, |db| {
        db.change_records("DEFAULT", &changes, OnConflict::Ask, &|_, _| Ok(()))
            .unwrap()
    });
    assert!(matches!(outcome, ChangeOutcome::Done(_)), "{outcome:?}");
}

/// Ustalenie G: poprawka odrzuconego QSO budzi uśpione zadanie. Zegar programu prawie stoi, więc
/// bez budzika wysyłka czekałaby do końca snu (`LONGEST_SLEEP`).
#[tokio::test(start_paused = true)]
async fn v160_5b_a_corrected_qso_goes_out_at_once() {
    type Correct = fn(&LogDatabase, i64);
    let ways: [(&str, Correct); 5] = [
        ("window", |db, id| {
            let mut qso = db.get_qso_by_id(id).unwrap().unwrap();
            qso.rst_sent = "559".into();
            db.update_qso(id, &qso).unwrap();
        }),
        ("REST and LAN", |db, id| {
            let mut qso = db.get_qso_by_id(id).unwrap().unwrap();
            qso.rst_sent = "559".into();
            db.with_origin(ChangeOrigin::Api, |db| {
                assert!(db.update_qso_scoped(id, "DEFAULT", &qso).unwrap());
            });
        }),
        ("table", |db, id| {
            change_records(db, &[(id, "559")], ChangeOrigin::Edit);
        }),
        ("many", |db, id| {
            change_records(db, &[(id, "559"), (id + 1, "559")], ChangeOrigin::BulkEdit);
        }),
        ("undo", |db, _| {
            let last = db.history_stack("DEFAULT").unwrap().undo.pop().unwrap();
            let undone = db.reverse_action("DEFAULT", last, true, OnConflict::Ask);
            assert!(matches!(undone.unwrap(), ChangeOutcome::Done(_)));
        }),
    ];
    let target = UploadTarget::Qrz;
    for (way, correct) in ways {
        let fake = Fake::start(&[]);
        let (db, ids) = log_with(target);
        let id = ids[0];
        on_db(&db, move |db| {
            change_records(db, &[(id, "339")], ChangeOrigin::Edit);
            let refused = SendOutcome::Rejected("bad record".into());
            while let Some(attempt) = db.take_upload_attempt(target, 3, 1, &payload).unwrap() {
                db.finish_upload_attempt(&attempt.plan_id, &attempt.all(&refused), 1)
                    .unwrap();
            }
        });
        let (hub, _events) = hub(&db, &fake.base);
        hub.start();
        let started = tokio::time::Instant::now();
        let real = Instant::now();
        let mut corrected = false;
        // Pętla nie zasypia, więc czas programu płynie tylko o tyle, o ile przesuwa go test.
        while fake.requests() == 0 {
            assert!(real.elapsed() < Duration::from_secs(20), "{way}: asleep");
            if !corrected && hub.view().of(target).rejected == ids.len() {
                corrected = true;
                on_db(&db, move |db| correct(db, id));
            }
            tokio::time::advance(Duration::from_millis(1)).await;
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(corrected, "{way}");
        assert!(started.elapsed() < LONGEST_SLEEP / 10, "{way}");
    }
}

/// eQSL dostaje plik z całą paczką i dane logowania, a nic z tego nie jest w adresie.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_7b_eqsl_gets_the_batch_as_a_file() {
    let target = UploadTarget::Eqsl;
    let fake = Fake::start(&[]);
    let (db, ids) = log_with(target);
    let (hub, _events) = hub(&db, &fake.base);
    hub.start();
    drain(&hub, &db, target).await;
    assert_eq!(marked(&db, target, &ids), 3);
    assert_eq!(fake.requests(), 1, "one file for the whole batch");
    let state = fake.state.lock().unwrap();
    for name in ["EQSL_USER", "EQSL_PSWD", "Filename"] {
        assert!(state.bodies[0].contains(&format!("name=\"{name}\"")));
    }
    assert!(!state.bodies[0].contains("ADIFData"));
}

/// Baza nie przyjmuje wyniku: program mówi o tym, próbuje dalej i nie wysyła QSO drugi raz.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v160_7b_a_result_the_database_refuses_is_saved_later() {
    let target = UploadTarget::Qrz;
    let fake = Fake::start(&[]);
    let (db, ids) = log_with(target);
    let rename = |from: &'static str, to: &'static str| {
        let db = db.clone();
        move || {
            on_db(&db, move |db| {
                let sql = format!("ALTER TABLE {from} RENAME TO {to}");
                let tx = db.write_tx().unwrap();
                tx.execute_batch(&sql).unwrap();
                tx.commit().unwrap();
            });
        }
    };
    fake.state.lock().unwrap().meanwhile =
        Some(Box::new(rename("upload_batches", "upload_batches_away")));
    let (hub, events) = hub(&db, &fake.base);
    hub.start();
    let told = |events: &mpsc::Receiver<UploadEvent>| {
        events
            .try_iter()
            .any(|event| event == UploadEvent::NotSaved { target })
    };
    until("told", || told(&events)).await;
    assert_eq!(fake.requests(), 1);
    rename("upload_batches_away", "upload_batches")();
    drain(&hub, &db, target).await;
    assert_eq!(marked(&db, target, &ids), 3);
    assert_eq!(fake.records(), CALLS);
    assert_eq!(fake.requests(), 3, "no QSO went out twice");
}
