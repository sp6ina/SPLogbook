// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Pobór potwierdzeń na atrapach LoTW i eQSL (`127.0.0.1`), a nie na nagraniach z serwisów.

use super::*;
use crate::core::confirm_sync::{FullReason, PendingReason};
use crate::core::database::LogDatabase;
use crate::core::qso::QsoRecord;
use crate::core::upload_state::{QRZ_CONFIRMED, QRZ_CONFIRMED_DATE, extra};
use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::sync::Mutex;

const LOG: &str = "DEFAULT";
const SECRET: &str = "TEST_CONFIRM_SECRET_4B";

/// Odpowiada na każde żądanie wynikiem funkcji i zapamiętuje pierwsze wiersze żądań.
struct Fake {
    base: String,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    fn start(answer: impl Fn(&str) -> (u16, String) + Send + 'static) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let lines = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut chunk = [0_u8; 2048];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&chunk[..n]),
                    }
                }
                // Treść formularza dochodzi do pierwszego wiersza, żeby test ją widział.
                let split = head.windows(4).position(|w| w == b"\r\n\r\n");
                let split = split.map_or(head.len(), |at| at + 4);
                let text = String::from_utf8_lossy(&head[..split]).to_lowercase();
                let length = text
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|n| n.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                while head.len() < split + length {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&chunk[..n]),
                    }
                }
                let form = String::from_utf8_lossy(&head[split..]).into_owned();
                let head = String::from_utf8_lossy(&head[..split]);
                let mut line = head.lines().next().unwrap_or_default().to_string();
                line.push_str(&form);
                let (status, body) = answer(&line);
                lines.lock().unwrap().push(line);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { base, seen }
    }

    fn requests(&self) -> Vec<String> {
        std::mem::take(&mut self.seen.lock().unwrap())
    }
}

struct Bench {
    dir: tempfile::TempDir,
    db: DbHandle,
    store: Arc<ConfirmStore>,
}

impl Bench {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (db, store) = open(dir.path());
        Self { dir, db, store }
    }

    fn restart(&mut self) {
        (self.db, self.store) = open(self.dir.path());
    }

    fn add(&self, qso: &QsoRecord) -> i64 {
        let qso = qso.clone();
        let insert = self.db.write_blocking(move |db| db.insert_qso(&qso));
        insert.unwrap()
    }

    /// Znak, pasmo i to, co zmieniają potwierdzenia.
    fn rows(&self) -> BTreeMap<String, (String, String, Option<String>)> {
        let all = self
            .db
            .read_blocking(|db| db.get_all_qsos_for_journal(LOG))
            .unwrap();
        all.into_iter()
            .map(|qso| {
                (
                    format!("{} {} {}", qso.callsign, qso.qso_date, qso.time_on),
                    (qso.band, qso.lotw_qsl_rcvd, qso.lotw_qslrdate),
                )
            })
            .collect()
    }

    async fn fetch(&self, fake: &Fake, job: FetchJob) -> Result<FetchDone, FetchError> {
        let endpoints = FetchEndpoints::fake(&fake.base);
        fetch(self.db.clone(), Arc::clone(&self.store), job, endpoints).await
    }
}

fn open(dir: &Path) -> (DbHandle, Arc<ConfirmStore>) {
    let db = LogDatabase::open(dir.join("log.db")).unwrap();
    (
        DbHandle::new(Arc::new(Mutex::new(db))),
        Arc::new(ConfirmStore::load(&dir.join("confirmations.json"))),
    )
}

fn job(service: ConfirmService) -> FetchJob {
    FetchJob {
        scope: ConfirmScope {
            service,
            journal: LOG.into(),
            journal_call: "SP6INA".into(),
        },
        login: "sp6ina".into(),
        password: SECRET.into(),
        clublog: (service == ConfirmService::ClubLog).then(crate::cloud::clublog::tests::access),
        wavelog: None,
        detail: false,
        everything: false,
        stop: Arc::default(),
    }
}

fn qso(call: &str, time: &str) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261201".into();
    qso.time_on = time.into();
    qso.journal_id = Some(LOG.into());
    qso
}

fn record(call: &str, time: &str, received: &str) -> String {
    format!(
        "<CALL:{}>{call}<BAND:3>20M<MODE:2>CW<QSO_DATE:8>20261201<TIME_ON:{}>{time}\
         <STATION_CALLSIGN:6>SP6INA<QSL_RCVD:1>Y<QSLRDATE:8>{received}<eor>\n",
        call.len(),
        time.len()
    )
}

fn report(last: &str, records: &[String]) -> String {
    format!(
        "ARRL Logbook of the World Status Report\n<PROGRAMID:4>LoTW\n\
         <APP_LoTW_LASTQSL:{}>{last}\n<APP_LoTW_NUMREC:{}>{}\n<eoh>\n{}<APP_LoTW_EOF>\n",
        last.len(),
        records.len().to_string().len(),
        records.len(),
        records.concat()
    )
}

/// Błąd H: pierwszy pobór pyta od jawnej starej daty, następny dokładnie od wartości z raportu,
/// także po ponownym uruchomieniu. Zegar komputera w niczym nie uczestniczy.
#[tokio::test]
async fn v160_4b_the_second_download_asks_from_the_date_in_the_report() {
    let mut bench = Bench::new();
    bench.add(&qso("K1AA", "1200"));
    bench.add(&qso("K2BB", "1300"));
    let fake = Fake::start(|line| {
        let body = if line.contains("qso_qslsince=1900-01-01&") || line.contains("1900-01-01 ") {
            report("1999-05-06 07:08:09", &[record("K1AA", "1200", "20261202")])
        } else {
            report("1999-05-07 00:00:00", &[record("K2BB", "1300", "20261203")])
        };
        (200, body)
    });
    let first = bench.fetch(&fake, job(ConfirmService::Lotw)).await.unwrap();
    assert_eq!(first.since, Since::Everything(FullReason::First));
    assert_eq!(first.applied.new.len(), 1);
    bench.restart();
    let second = bench.fetch(&fake, job(ConfirmService::Lotw)).await.unwrap();
    assert_eq!(second.since, Since::Marker("1999-05-06 07:08:09".into()));
    assert_eq!(second.applied.new.len(), 1);
    let mut again = job(ConfirmService::Lotw);
    again.everything = true;
    let third = bench.fetch(&fake, again).await.unwrap();
    assert_eq!(third.since, Since::Everything(FullReason::Asked));
    let lines = fake.requests();
    assert!(lines[0].contains("qso_qslsince=1900-01-01"), "{}", lines[0]);
    assert!(
        lines[1].contains("qso_qslsince=1999-05-06+07%3A08%3A09"),
        "{}",
        lines[1]
    );
    assert!(lines[2].contains("qso_qslsince=1900-01-01"), "{}", lines[2]);
    // Inny zakres danych to inne pytanie.
    let mut detail = job(ConfirmService::Lotw);
    detail.detail = true;
    let fourth = bench.fetch(&fake, detail).await.unwrap();
    assert_eq!(fourth.since, Since::Everything(FullReason::OtherQuery));
    assert!(fake.requests()[0].contains("qso_qsldetail=yes"));
}

/// Zła odpowiedź niczego nie zapisuje, nie przesuwa znacznika i nie zdradza hasła; odmowa
/// logowania to dokładnie jedno pytanie.
#[tokio::test]
async fn v160_4b_a_bad_answer_keeps_the_marker() {
    let bench = Bench::new();
    bench.add(&qso("K1AA", "1200"));
    let good = Fake::start(|_| (200, report("2026-12-02 00:00:00", &[])));
    let lotw = || job(ConfirmService::Lotw);
    bench.fetch(&good, lotw()).await.unwrap();
    let before = bench.store.of_journal(LOG);
    let whole = report("2026-12-09 00:00:00", &[record("K1AA", "1200", "20261202")]);
    let cut = whole.replace("NUMREC:1>1", "NUMREC:1>2");
    let half = whole[..whole.find("<QSL_RCVD").unwrap()].to_string();
    let login = format!("<html>Username/password incorrect {SECRET}</html>");
    let html = format!("<html>Down for maintenance {SECRET}</html>");
    for (status, body) in [
        (200, cut),
        (200, half),
        (200, login),
        (200, html),
        (200, String::new()),
        (401, whole.clone()),
        (403, whole.clone()),
        (429, whole.clone()),
        (500, whole.clone()),
    ] {
        let fake = Fake::start({
            let body = body.clone();
            move |_| (status, body.clone())
        });
        let error = bench.fetch(&fake, lotw()).await.unwrap_err();
        assert!(matches!(error, FetchError::Lotw(_)), "{status}: {error:?}");
        assert_eq!(fake.requests().len(), 1, "{status}: {error:?}");
        let text = error.msg().text(crate::core::i18n::Language::En);
        assert!(!format!("{error:?} {text}").contains(SECRET), "{text}");
        assert_eq!(bench.store.of_journal(LOG), before);
        assert!(bench.rows().values().all(|(_, rcvd, _)| rcvd == "N"));
    }
    assert!(!format!("{:?}", lotw()).contains(SECRET));
}

/// Przerwany pobór kończy się od razu, choć serwis jeszcze buduje raport.
#[tokio::test]
async fn v160_4b_a_stopped_download_keeps_the_marker() {
    let bench = Bench::new();
    bench.add(&qso("K1AA", "1200"));
    let fake = Fake::start(|_| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        (200, report("2026-12-02", &[]))
    });
    let job = job(ConfirmService::Lotw);
    let stop = Arc::clone(&job.stop);
    let started = std::time::Instant::now();
    let (result, ()) = tokio::join!(bench.fetch(&fake, job), async {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        stop.store(true, Ordering::SeqCst);
    });
    assert_eq!(result, Err(FetchError::Stopped));
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    assert_eq!(bench.store.of_journal(LOG).len(), 0);
}

/// Potwierdzenia są w bazie, ale plik ze znacznikiem nie: błąd jest nazwany, a pobór powtarza to
/// samo pytanie.
#[tokio::test]
async fn v160_4b_the_marker_moves_only_after_the_whole_report_is_saved() {
    let mut bench = Bench::new();
    bench.add(&qso("K1AA", "1200"));
    let missing = bench.dir.path().join("gone");
    std::fs::write(&missing, b"not a folder").unwrap();
    bench.store = Arc::new(ConfirmStore::load(&missing.join("confirmations.json")));
    let fake = Fake::start(|_| {
        let records = [record("K1AA", "1200", "20261202")];
        (200, report("2026-12-02", &records))
    });
    let result = bench.fetch(&fake, job(ConfirmService::Lotw)).await;
    assert!(matches!(result, Err(FetchError::Marker(_))), "{result:?}");
    assert!(bench.rows().values().all(|(_, rcvd, _)| rcvd == "Y"));
    bench.restart();
    let done = bench.fetch(&fake, job(ConfirmService::Lotw)).await.unwrap();
    assert_eq!(done.since, Since::Everything(FullReason::First));
    assert_eq!((done.applied.new.len(), done.applied.known), (0, 1));
}

/// eQSL: cała skrzynka, potem `RcvdSince` z dnia przed najnowszą datą z raportu.
#[tokio::test]
async fn v160_4b_eqsl_asks_from_the_day_before_the_last_received_card() {
    let bench = Bench::new();
    bench.add(&qso("K1AA", "1200"));
    let fake = Fake::start(|line| {
        if line.contains("/file.adi") {
            let adif = format!(
                "eQSL\n<EOH>\n{}{}",
                record("K1AA", "1200", "20261202"),
                record("K9ZZ", "1200", "20261130")
            );
            return (200, adif);
        }
        if line.contains("RcvdSince=") {
            return (200, "<html>You have no log entries</html>".to_string());
        }
        let page = "Your ADIF log file has been built <A HREF=\"/file.adi\">.ADI file</A>";
        (200, page.to_string())
    });
    let first = bench.fetch(&fake, job(ConfirmService::Eqsl)).await.unwrap();
    assert_eq!(first.applied.new.len(), 1);
    assert_eq!(first.applied.pending.len(), 1);
    let second = bench.fetch(&fake, job(ConfirmService::Eqsl)).await.unwrap();
    assert_eq!(second.since, Since::Marker("202612010000".into()));
    assert_eq!(second.received, 0);
    assert_eq!(second.applied.pending.len(), 1, "it still waits");
    let state = bench.store.of_journal(LOG).remove(0);
    assert_eq!(state.marker.as_deref(), Some("202612010000"));
    let lines = fake.requests();
    assert!(!lines[0].contains("RcvdSince"), "{}", lines[0]);
    assert!(lines[2].contains("RcvdSince=202612010000"), "{}", lines[2]);
}

#[test]
fn v160_4b_the_eqsl_date_comes_from_the_cards_and_never_from_the_future() {
    let card = |rdate: Option<&str>| RemoteConfirmation {
        rdate: rdate.map(str::to_string),
        ..RemoteConfirmation::default()
    };
    let today = jiff::civil::date(2026, 12, 25);
    let next = |dates: &[Option<&str>]| {
        let cards: Vec<_> = dates.iter().map(|date| card(*date)).collect();
        crate::cloud::eqsl::next_since(&cards, today)
    };
    assert_eq!(next(&[]), None);
    assert_eq!(next(&[None, Some("bad")]), None);
    assert_eq!(
        next(&[Some("20260301"), Some("20200101"), Some("20991231")]),
        Some("202602280000".into())
    );
}

/// QSO dopisane albo poprawione po poborze dostaje czekające potwierdzenie bez sieci.
#[tokio::test]
async fn v160_4b_a_waiting_confirmation_finds_a_qso_added_later() {
    let bench = Bench::new();
    let wrong = bench.add(&qso("K2BB", "0900"));
    let fake = Fake::start(|_| {
        let records = [
            record("K1AA", "1200", "20261202"),
            record("K2BB", "1200", "20261203"),
        ];
        (200, report("2026-12-03", &records))
    });
    let done = bench.fetch(&fake, job(ConfirmService::Lotw)).await.unwrap();
    let reasons: Vec<_> = done.applied.pending.iter().map(|p| p.reason).collect();
    assert_eq!(reasons, [PendingReason::NoQso, PendingReason::OtherTime]);
    bench.add(&qso("K1AA", "1201"));
    let corrected = bench.db.write_blocking(move |db| {
        let mut qso = db.get_qso_by_id(wrong)?.unwrap();
        qso.time_on = "1200".into();
        db.update_qso(wrong, &qso)
    });
    corrected.unwrap();
    let recheck = |calls: Option<HashSet<String>>| {
        recheck_pending(&bench.db, &bench.store, LOG, "SP6INA", calls.as_ref()).unwrap()
    };
    assert_eq!(recheck(Some(HashSet::from(["SP9XX".into()]))).len(), 0);
    let found = recheck(Some(HashSet::from(["K1AA".into()])));
    assert_eq!(found[0].1.new[0].callsign, "K1AA");
    let found = recheck(None);
    assert_eq!(found[0].1.new[0].callsign, "K2BB");
    assert_eq!(recheck(None).len(), 0);
    assert_eq!(bench.store.of_journal(LOG)[0].pending.len(), 0);
    assert!(bench.rows().values().all(|(_, rcvd, _)| rcvd == "Y"));
    assert_eq!(fake.requests().len(), 1);
}

/// Generator liczb do testu losowego (xorshift64).
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit as u64).unwrap()
    }
}

/// Kryterium 2 Bramki #4: pobory przyrostowe w dowolnych porcjach, z przerwami, ponownymi
/// uruchomieniami i QSO dopisywanymi albo poprawianymi pomiędzy dają taką samą bazę jak jeden
/// pełny pobór na końcu.
#[tokio::test]
async fn v160_4b_incremental_downloads_equal_one_full_download() {
    let mut stopped = 0;
    let mut waited = 0;
    for seed in 1..=12 {
        let mut random = Random(seed * 7_919);
        // Jedna stacja ma QSO co dwie godziny, więc pary nie zależą od kolejności.
        let qsos: Vec<QsoRecord> = (0..60)
            .map(|n| {
                let time = format!("{:02}{:02}", (n % 12) * 2, random.below(20));
                qso(&format!("K{}AA", n / 12), &time)
            })
            .collect();
        // Potwierdzenia w kolejności przyjścia; część dotyczy stacji spoza dziennika.
        let mut confirmations: Vec<RemoteConfirmation> = Vec::new();
        for _ in 0..70 {
            let pick = random.below(qsos.len() + 8);
            let (call, time) = qsos.get(pick).map_or_else(
                || (format!("SP{pick}XX"), "1000".to_string()),
                |qso| (qso.callsign.clone(), qso.time_on.clone()),
            );
            confirmations.push(RemoteConfirmation {
                callsign: call,
                band: "20m".into(),
                mode: "CW".into(),
                qso_date: "20261201".into(),
                time_on: Some(time),
                rdate: Some(format!("2027{:02}01", 1 + confirmations.len() / 6)),
                own_call: Some("SP6INA".into()),
                ..RemoteConfirmation::default()
            });
        }
        let marker = |n: usize| format!("2027-01-01 00:{:02}:{:02}", n / 60, n % 60);
        // Atrapa serwisu: wszystko, co przyszło nie wcześniej niż znacznik.
        let answer = |arrived: usize, since: &Since| {
            let from = match since {
                Since::Everything(_) => 0,
                Since::Marker(from) => (0..arrived).find(|n| marker(*n) == *from).unwrap(),
            };
            Report {
                received: arrived - from,
                items: confirmations[from..arrived].to_vec(),
                marker: Some(marker(arrived - 1)),
                partial: None,
            }
        };
        let mut bench = Bench::new();
        let mut missing: Vec<usize> = (0..qsos.len()).collect();
        let mut wrong: Vec<(i64, usize)> = Vec::new();
        let mut arrived = 1;
        for step in 0..40 {
            match random.below(6) {
                0 | 1 if !missing.is_empty() => {
                    for _ in 0..=random.below(4) {
                        if missing.is_empty() {
                            break;
                        }
                        let at = missing.swap_remove(random.below(missing.len()));
                        let mut added = qsos[at].clone();
                        if random.below(4) == 0 {
                            added.band = "40m".into();
                            wrong.push((bench.add(&added), at));
                        } else {
                            bench.add(&added);
                        }
                    }
                }
                2 if !wrong.is_empty() => {
                    let (id, at) = wrong.swap_remove(random.below(wrong.len()));
                    let fixed = qsos[at].clone();
                    let update = bench.db.write_blocking(move |db| db.update_qso(id, &fixed));
                    update.unwrap();
                }
                3 => bench.restart(),
                4 => {
                    let found = recheck_pending(&bench.db, &bench.store, LOG, "SP6INA", None);
                    waited += found.unwrap().len();
                }
                _ => {
                    arrived = (arrived + random.below(9)).min(confirmations.len());
                    let job = job(ConfirmService::Lotw);
                    let key = job.key();
                    let since = since_for(&bench.db, &bench.store, &job, &key)
                        .await
                        .unwrap();
                    if step > 20 {
                        // Znacznik zapisany przy pustej historii nie dowodzi, że baza jest ta
                        // sama, więc raz wymusza pełny pobór.
                        let proven = |state: FetchState| state.witness.history_seq > 0;
                        assert!(
                            matches!(since, Since::Marker(_))
                                || !bench.store.get(&key).is_some_and(proven),
                            "seed {seed}: {since:?}"
                        );
                    }
                    let stop = random.below(4) == 0;
                    job.stop.store(stop, Ordering::SeqCst);
                    let report = answer(arrived, &since);
                    let result = save(&bench.db, &bench.store, job, key, since, report, 1);
                    assert_eq!(result.is_err(), stop, "seed {seed}: {result:?}");
                    stopped += usize::from(stop);
                }
            }
        }
        for at in missing {
            bench.add(&qsos[at]);
        }
        for (id, at) in wrong {
            let fixed = qsos[at].clone();
            let update = bench.db.write_blocking(move |db| db.update_qso(id, &fixed));
            update.unwrap();
        }
        let last = |bench: &Bench, everything: bool| {
            let mut job = job(ConfirmService::Lotw);
            job.everything = everything;
            let key = job.key();
            let (db, store) = (bench.db.clone(), Arc::clone(&bench.store));
            async move {
                let since = since_for(&db, &store, &job, &key).await.unwrap();
                (db, store, job, key, since)
            }
        };
        let (db, store, job, key, since) = last(&bench, false).await;
        let report = answer(confirmations.len(), &since);
        save(&db, &store, job, key, since, report, 2).unwrap();

        let full = Bench::new();
        for qso in &qsos {
            full.add(qso);
        }
        let (db, store, job, key, since) = last(&full, true).await;
        let report = answer(confirmations.len(), &since);
        save(&db, &store, job, key, since, report, 2).unwrap();
        assert_eq!(bench.rows(), full.rows(), "seed {seed}");
        let waiting = |bench: &Bench| {
            let state = bench.store.of_journal(LOG).remove(0);
            let calls = state.pending.into_iter();
            let mut calls: Vec<_> = calls.map(|item| item.confirmation.callsign).collect();
            calls.sort();
            calls
        };
        assert_eq!(waiting(&bench), waiting(&full), "seed {seed}");
    }
    assert!(stopped > 5 && waited > 5, "{stopped} {waited}");
}

fn qrz_page(records: &[(&str, &str, &str, u64)]) -> String {
    let mut adif = String::new();
    for (call, time, status, id) in records {
        for (name, value) in [
            ("call", (*call).to_string()),
            ("band", "20m".into()),
            ("mode", "CW".into()),
            ("qso_date", "20261201".into()),
            ("time_on", (*time).to_string()),
            ("app_qrzlog_logid", id.to_string()),
            ("app_qrzlog_status", (*status).to_string()),
            ("app_qrzlog_qsldate", "2026-12-20".into()),
        ] {
            let length = value.len();
            adif.extend(["&lt;", name, ":", &length.to_string(), "&gt;", &value]);
        }
        adif.push_str("&lt;eor&gt;\n");
    }
    format!("RESULT=OK&COUNT={}&ADIF={adif}", records.len())
}

/// Zasada danych 2: potwierdzenie z QRZ ma własne pola, jest widoczne i nie rusza dyplomów.
#[tokio::test]
async fn v160_4b_a_qrz_confirmation_is_kept_apart_from_awards() {
    use crate::core::database::award_slots::AWARD_DXCC;
    let bench = Bench::new();
    let mut us = qso("K1AA", "1200");
    us.dxcc = Some(291);
    let id = bench.add(&us);
    let slots = || {
        let read = bench.db.read_blocking(|db| db.award_slots(LOG, AWARD_DXCC));
        format!("{:?}", read.unwrap())
    };
    let before = slots();
    let fake = Fake::start(|_| {
        let records = [("K1AA", "1203", "C", 1), ("K9ZZ", "1200", "C", 2)];
        (200, qrz_page(&records))
    });
    let mut qrz = job(ConfirmService::Qrz);
    qrz.login = String::new();
    for new in [1, 0] {
        let done = bench.fetch(&fake, qrz.clone()).await.unwrap();
        assert_eq!(done.applied.new.len(), new);
        assert_eq!(done.applied.known, 1 - new);
        assert!(done.applied.new.iter().all(|item| item.gains.is_empty()));
        assert_eq!(done.applied.pending[0].reason, PendingReason::NoQso);
        let lines = fake.requests();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("STATUS%3ACONFIRMED"), "{}", lines[0]);
    }
    assert_eq!(slots(), before);
    let all = bench
        .db
        .read_blocking(|db| db.get_all_qsos_for_journal(LOG));
    let stored = all.unwrap().remove(0);
    assert_eq!(stored.id, Some(id));
    for untouched in [
        &stored.lotw_qsl_rcvd,
        &stored.eqsl_qsl_rcvd,
        &stored.qsl_rcvd,
    ] {
        assert_ne!(untouched, "Y");
    }
    let full = bench
        .db
        .read_blocking(move |db| db.qsos_with_extras_by_ids(LOG, &[id]))
        .unwrap()
        .remove(0);
    assert_eq!(extra(&full, QRZ_CONFIRMED), Some("Y"));
    assert_eq!(extra(&full, QRZ_CONFIRMED_DATE), Some("20261220"));
    // Plik ze stanem poboru nie zawiera klucza.
    let file = std::fs::read_to_string(bench.dir.path().join("confirmations.json")).unwrap();
    assert!(!file.contains(SECRET), "{file}");
    // Czekające potwierdzenie znajduje QSO dopisane później.
    bench.add(&qso("K9ZZ", "1200"));
    let found = recheck_pending(&bench.db, &bench.store, LOG, "SP6INA", None).unwrap();
    assert_eq!(found[0].1.new[0].callsign, "K9ZZ");
}

/// „Porównaj z QRZ” czyta cały dziennik, niczego nie zapisuje i rozdziela QSO na cztery grupy.
#[tokio::test]
async fn v160_4b_comparing_with_qrz_changes_nothing() {
    let bench = Bench::new();
    for (call, time) in [("K1AA", "1200"), ("K2BB", "1300"), ("K3CC", "1400")] {
        bench.add(&qso(call, time));
    }
    let before = bench.rows();
    let fake = Fake::start(|_| {
        let mut page = qrz_page(&[
            ("K1AA", "1201", "C", 1),
            ("K3CC", "1400", "N", 2),
            ("K7GG", "1500", "C", 3),
        ]);
        page = page.replacen(
            "&lt;mode:2&gt;CW&lt;qso_date:8&gt;20261201&lt;time_on:4&gt;1400",
            "&lt;mode:3&gt;FT8&lt;qso_date:8&gt;20261201&lt;time_on:4&gt;1400",
            1,
        );
        (200, page)
    });
    let endpoints = FetchEndpoints::fake(&fake.base);
    let compared = compare_with_qrz(bench.db.clone(), job(ConfirmService::Qrz), endpoints);
    let result = compared.await.unwrap();
    assert_eq!(result.same, 1);
    assert_eq!(result.only_here[0].callsign, "K2BB");
    assert_eq!(result.only_there[0].callsign, "K7GG");
    assert_eq!(
        result.only_there[0].qrzcom_upload_status.as_deref(),
        Some("Y")
    );
    assert_eq!(result.different[0].there, "20m FT8");
    assert_eq!(bench.rows(), before);
    assert!(!fake.requests()[0].contains("STATUS"));
    let refused = Fake::start(|_| (403, String::new()));
    let endpoints = FetchEndpoints::fake(&refused.base);
    let job = job(ConfirmService::Qrz);
    let error = compare_with_qrz(bench.db.clone(), job, endpoints).await;
    assert_eq!(error, Err(FetchError::Qrz(QrzError::BadKey)));
    assert_eq!(refused.requests().len(), 1);
}

fn clublog_job() -> FetchJob {
    let mut job = job(ConfirmService::ClubLog);
    // Znak logu z `access()`.
    job.scope.journal_call = "SP6INA/P".into();
    job.login = "SP6INA/P".into();
    job.password = String::new();
    job
}

fn clublog_row(call: &str, time: &str, mode: &str) -> String {
    format!(
        r#"{{"dxcall":"{call}","datetime":"2026-12-01T{time}:00Z","band":"20","mode":"{mode}"}}"#
    )
}

fn clublog_page(rows: &[String], next: Option<&str>) -> String {
    let next = next.map_or("null".to_string(), |next| format!("\"{next}\""));
    format!(r#"{{"matches":[{}],"next_cursor":{next}}}"#, rows.join(","))
}

/// Zasada danych 2: trafienie w Club Log to informacja, a nie potwierdzenie.
#[tokio::test]
async fn v160_4b_a_clublog_match_is_only_information() {
    use crate::core::upload_state::CLUBLOG_MATCH;
    let bench = Bench::new();
    let mut cw = qso("K1AA", "1200");
    cw.dxcc = Some(291);
    let cw = bench.add(&cw);
    let mut digital = qso("K2BB", "1300");
    digital.mode = "FT8".into();
    let digital = bench.add(&digital);
    let before = bench.rows();
    // Krótka strona z kursorem nie jest końcem, a rodzaj emisji wystarcza za emisję.
    let fake = Fake::start(|line| {
        assert!(line.contains("/clublog/logs/SP6INA/P/matches?"), "{line}");
        let body = if line.contains("cursor=c2") {
            clublog_page(&[clublog_row("K2BB", "13:05", "DATA")], None)
        } else {
            let rows = [
                clublog_row("K1AA", "12:03", "CW"),
                clublog_row("K9ZZ", "12:00", "CW"),
            ];
            clublog_page(&rows, Some("c2"))
        };
        (200, body)
    });
    let done = bench.fetch(&fake, clublog_job()).await.unwrap();
    assert_eq!(fake.requests().len(), 2);
    assert_eq!((done.applied.new.len(), &done.partial), (2, &None));
    assert!(done.applied.new.iter().all(|item| item.gains.is_empty()));
    assert_eq!(done.applied.pending[0].confirmation.callsign, "K9ZZ");
    assert_eq!(bench.rows(), before, "no confirmation field changed");
    let stored = bench
        .db
        .read_blocking(move |db| db.qsos_with_extras_by_ids(LOG, &[cw, digital]))
        .unwrap();
    for qso in &stored {
        assert_eq!(extra(qso, CLUBLOG_MATCH), Some("Y"));
        assert_ne!(qso.qsl_rcvd, "Y");
        assert_ne!(qso.eqsl_qsl_rcvd, "Y");
    }
}

/// Limit w połowie listy: to, co przyszło, zostaje, a następny pobór zaczyna od tego miejsca.
#[tokio::test]
async fn v160_4b_a_clublog_limit_keeps_the_place() {
    let bench = Bench::new();
    bench.add(&qso("K1AA", "1200"));
    bench.add(&qso("K2BB", "1300"));
    let refuse = Arc::new(AtomicBool::new(true));
    let refusing = Arc::clone(&refuse);
    let fake = Fake::start(move |line| {
        if !line.contains("cursor=c2") {
            let rows = [clublog_row("K1AA", "12:00", "CW")];
            return (200, clublog_page(&rows, Some("c2")));
        }
        if refusing.load(Ordering::SeqCst) {
            return (500, "{}".into());
        }
        (
            200,
            clublog_page(&[clublog_row("K2BB", "13:00", "CW")], None),
        )
    });
    let done = bench.fetch(&fake, clublog_job()).await.unwrap();
    assert_eq!(done.applied.new.len(), 1);
    assert!(matches!(done.partial, Some(ClubLogError::Failed(_))));
    assert_eq!(bench.store.of_journal(LOG)[0].marker.as_deref(), Some("c2"));
    fake.requests();
    refuse.store(false, Ordering::SeqCst);
    let done = bench.fetch(&fake, clublog_job()).await.unwrap();
    assert_eq!((done.applied.new.len(), &done.partial), (1, &None));
    assert_eq!(fake.requests().len(), 1, "the first page is not read again");
    assert_eq!(bench.store.of_journal(LOG)[0].marker, None);
    // Nieznany kształt nie jest zerem trafień i niczego nie zapisuje.
    let strange = Fake::start(|_| (200, r#"{"matches":[{"who":"K1AA"}]}"#.into()));
    let error = bench.fetch(&strange, clublog_job()).await;
    assert_eq!(error, Err(FetchError::ClubLog(ClubLogError::Shape)));
}

/// Prośby o kartę: QSO i stan karty, bez żadnego zapisu.
#[tokio::test]
async fn v160_4b_card_requests_find_their_qsos_and_change_nothing() {
    let bench = Bench::new();
    let id = bench.add(&qso("K1AA", "1200"));
    let seq = || bench.db.read_blocking(LogDatabase::history_seq).unwrap();
    let before = seq();
    let fake = Fake::start(|line| {
        assert!(line.contains("/oqrs-matches?"), "{line}");
        let rows = [
            clublog_row("K1AA", "12:03", "CW"),
            clublog_row("K9ZZ", "12:00", "CW"),
        ];
        (200, clublog_page(&rows, None))
    });
    let endpoints = FetchEndpoints::fake(&fake.base);
    let found = fetch_card_requests(bench.db.clone(), clublog_job(), endpoints);
    let found = found.await.unwrap();
    assert_eq!(found.partial, None);
    let found = found.requests;
    assert_eq!(
        (found[0].qso_id, found[0].card.as_deref()),
        (Some(id), Some("N"))
    );
    assert_eq!((found[1].qso_id, &found[1].card), (None, &None));
    assert_eq!(seq(), before);
}

fn wavelog_job(fake: &Fake) -> FetchJob {
    let mut job = job(ConfirmService::Wavelog);
    job.password = String::new();
    job.wavelog = Server::new(&fake.base, SECRET, "1");
    job.login = job.wavelog.as_ref().unwrap().login();
    job
}

fn wavelog_log(records: &[(&str, &str)], last: i64) -> String {
    let mut adif = String::new();
    for (call, more) in records {
        let _ = std::fmt::Write::write_fmt(
            &mut adif,
            format_args!(
                "<CALL:{}>{call}<QSO_DATE:8>20261201<TIME_ON:4>1200<BAND:3>20m<MODE:2>CW\
                 <STATION_CALLSIGN:6>SP6INA{more}<EOR>",
                call.len()
            ),
        );
    }
    serde_json::json!({
        "status": "successful", "lastfetchedid": last,
        "exported_qsos": records.len(), "adif": format!("x<EOH>{adif}"),
    })
    .to_string()
}

/// Potwierdzenia z Wavelog trafiają do swoich pól, znane zostają bez zmian, a decyzja operatora
/// o karcie jest nietykalna.
#[tokio::test]
async fn v160_4b_wavelog_confirmations_go_to_their_own_fields() {
    let bench = Bench::new();
    let add = |call: &str, change: &dyn Fn(&mut QsoRecord)| {
        let mut new = qso(call, "1200");
        change(&mut new);
        bench.add(&new)
    };
    let none = |_: &mut QsoRecord| {};
    let ids = [
        add("K1AA", &none),
        add("K2BB", &none),
        add("K3CC", &none),
        add("K4DD", &none),
        add("K5EE", &|qso| {
            qso.lotw_qsl_rcvd = "Y".into();
            qso.lotw_qslrdate = Some("20261205".into());
            qso.qsl_rcvd = "I".into();
        }),
    ];
    let page = wavelog_log(
        &[
            ("K1AA", "<LOTW_QSL_RCVD:1>Y<LOTW_QSLRDATE:8>20261220"),
            ("K2BB", "<EQSL_QSL_RCVD:1>Y<EQSL_QSLRDATE:8>20261221"),
            ("K3CC", "<QSL_RCVD:1>Y<QSLRDATE:8>20261222"),
            (
                "K4DD",
                "<QRZCOM_QSO_DOWNLOAD_STATUS:1>Y<QRZCOM_QSO_DOWNLOAD_DATE:8>20261223",
            ),
            (
                "K5EE",
                "<LOTW_QSL_RCVD:1>Y<LOTW_QSLRDATE:8>20261224<QSL_RCVD:1>Y",
            ),
            ("K9ZZ", "<LOTW_QSL_RCVD:1>Y"),
        ],
        6,
    );
    let fake = Fake::start(move |line| {
        assert!(line.contains("/get_contacts_adif"), "{line}");
        assert!(
            line.contains(r#""fetchfromid":0"#),
            "always the whole log: {line}"
        );
        (200, page.clone())
    });
    let states = || {
        let read = bench
            .db
            .read_blocking(move |db| db.qsos_with_extras_by_ids(LOG, &ids));
        read.unwrap()
    };
    for new in [4, 0] {
        let done = bench.fetch(&fake, wavelog_job(&fake)).await.unwrap();
        assert_eq!(done.applied.new.len(), new);
        assert_eq!(done.applied.pending.len(), 1);
        let read = states();
        let of = |n: usize| {
            let qso = &read[n];
            let short = [&qso.lotw_qsl_rcvd, &qso.eqsl_qsl_rcvd, &qso.qsl_rcvd];
            let places = short.map(|status| status == "Y");
            (places, extra(qso, QRZ_CONFIRMED) == Some("Y"))
        };
        assert_eq!(of(0), ([true, false, false], false));
        assert_eq!(of(1), ([false, true, false], false));
        assert_eq!(of(2), ([false, false, true], false));
        assert_eq!(of(3), ([false, false, false], true));
        assert_eq!(read[4].lotw_qslrdate.as_deref(), Some("20261205"));
        assert_eq!(
            read[4].qsl_rcvd, "I",
            "the operator's decision about the card"
        );
    }
    let file = std::fs::read_to_string(bench.dir.path().join("confirmations.json")).unwrap();
    assert!(!file.contains(SECRET), "{file}");
}

/// Znacznik nowych QSO przesuwa się dopiero po imporcie, a przerwany albo zły odczyt go nie
/// rusza.
#[tokio::test]
async fn v160_4b_the_wavelog_marker_waits_for_the_import() {
    let bench = Bench::new();
    bench.add(&qso("K1AA", "1200"));
    let fake = Fake::start(|line| {
        if line.contains(r#""fetchfromid":0"#) {
            (200, wavelog_log(&[("K1AA", ""), ("K2BB", "")], 7))
        } else {
            assert!(line.contains(r#""fetchfromid":7"#), "{line}");
            (
                200,
                r#"{"status":"successful","lastfetchedid":7,"exported_qsos":0,"adif":null}"#.into(),
            )
        }
    });
    let read = || {
        let (db, store) = (bench.db.clone(), Arc::clone(&bench.store));
        new_wavelog_qsos(db, store, wavelog_job(&fake))
    };
    // Dwa odczyty bez importu zaczynają od tego samego miejsca.
    for _ in 0..2 {
        let (found, _) = read().await.unwrap();
        assert_eq!(found.only_there.len(), 1);
        assert_eq!(found.only_there[0].callsign, "K2BB");
    }
    let (_, mark) = read().await.unwrap();
    keep_new_qsos_mark(&bench.db, &bench.store, mark).unwrap();
    let (found, _) = read().await.unwrap();
    assert_eq!(found.only_there.len(), 0);
    let broken = Fake::start(|_| (200, r#"{"status":"successful","adif":"<CALL:4>K1"#.into()));
    let before = bench.store.of_journal(LOG);
    let (db, store) = (bench.db.clone(), Arc::clone(&bench.store));
    let error = new_wavelog_qsos(db, store, wavelog_job(&broken)).await;
    assert!(matches!(error, Err(FetchError::Wavelog(_))), "{error:?}");
    assert_eq!(bench.store.of_journal(LOG), before);
}

/// Lista próśb o kartę urwana w połowie mówi, że jest niepełna.
#[tokio::test]
async fn v160_7b_a_cut_list_of_card_requests_is_not_the_whole_list() {
    let bench = Bench::new();
    let fake = Fake::start(|line| {
        if line.contains("cursor=next") {
            (500, "broken".into())
        } else {
            let rows = [clublog_row("K1AA", "12:03", "CW")];
            (200, clublog_page(&rows, Some("next")))
        }
    });
    let endpoints = FetchEndpoints::fake(&fake.base);
    let found = fetch_card_requests(bench.db.clone(), clublog_job(), endpoints);
    let found = found.await.unwrap();
    assert_eq!(found.requests.len(), 1);
    assert!(found.partial.is_some());
}

/// Nieczytelne QSO z Wavelog: program podaje ich liczbę, a znacznik staje przed ich stroną.
#[tokio::test]
async fn v160_7b_the_wavelog_marker_stops_before_an_unreadable_qso() {
    let bench = Bench::new();
    let good = wavelog_log(&[("K1AA", ""), ("K2BB", "")], 7);
    let bad = good.replacen("<TIME_ON:4>1200", "", 1);
    let answer = Arc::new(Mutex::new(bad));
    let shown = Arc::clone(&answer);
    let fake = Fake::start(move |line| {
        assert!(line.contains(r#""fetchfromid":0"#), "{line}");
        (200, shown.lock().unwrap().clone())
    });
    let read = || {
        let (db, store) = (bench.db.clone(), Arc::clone(&bench.store));
        new_wavelog_qsos(db, store, wavelog_job(&fake))
    };
    let (found, mark) = read().await.unwrap();
    assert_eq!((found.only_there.len(), mark.unreadable()), (1, 1));
    keep_new_qsos_mark(&bench.db, &bench.store, mark).unwrap();
    // Po poprawce na serwerze program pyta od tego samego miejsca i dostaje oba.
    *answer.lock().unwrap() = good;
    let (found, mark) = read().await.unwrap();
    assert_eq!((found.only_there.len(), mark.unreadable()), (2, 0));
}
