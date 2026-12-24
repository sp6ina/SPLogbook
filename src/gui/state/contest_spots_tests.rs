// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy migawki sesji zawodów (`v1.6.0` `1C.3`): zmieniana deltami jest identyczna z wczytaną z
//! bazy od zera. Wyłącznie `tempdir`.

use super::*;
use crate::core::contest_session::ContestSession;
use crate::core::contest_spot::OwnStation;
use crate::core::database::delta::{BATCH_DELTA_LIMIT, DeltaHub};
use crate::core::database::{DbHandle, Journal, QsoDelta};
use crate::core::qso::QsoRecord;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const START: i64 = 1_795_824_000; // 2026-11-28 00:00 UTC

struct Bench {
    db: DbHandle,
    deltas: Receiver<Arc<QsoDelta>>,
    state: ContestSpotState,
    scope: ContestScope,
    _dir: tempfile::TempDir,
}

fn session() -> ContestSession {
    ContestSession::start("SP DX Contest", "DEFAULT", "#".into(), START)
}

fn scope_of(session: &ContestSession) -> ContestScope {
    let own = OwnStation {
        dxcc: 269,
        cq_zone: 15,
        itu_zone: 28,
        continent: "EU".into(),
    };
    ContestScope::new(session, false, own, Arc::default())
}

/// QSO sesji w minucie `n` zawodów.
fn qso(n: usize, call: &str, dxcc: u32) -> QsoRecord {
    let mut q = QsoRecord::new(call, ["80m", "40m", "20m"][n % 3], ["CW", "SSB"][n % 2]);
    q.journal_id = Some("DEFAULT".into());
    q.qso_date = "20261128".into();
    q.time_on = format!("{:02}{:02}00", n / 60 % 24, n % 60);
    q.contest_id = Some("SP-DX-CONTEST".into());
    q.dxcc = Some(dxcc);
    q
}

impl Bench {
    fn new(rows: &[QsoRecord]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = LogDatabase::open(dir.path().join("log.db")).unwrap();
        log.create_journal(&Journal {
            id: "OTHER".into(),
            name: "Other".into(),
            ..Default::default()
        })
        .unwrap();
        log.batch_insert_qsos(rows).unwrap();
        let db = DbHandle::new(Arc::new(Mutex::new(log)));
        let hub: Arc<DeltaHub> = db.delta_hub();
        let mut bench = Self {
            deltas: hub.subscribe(Box::new(|| {})),
            db,
            state: ContestSpotState::default(),
            scope: scope_of(&session()),
            _dir: dir,
        };
        bench.settle();
        bench
    }

    fn write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&LogDatabase) -> rusqlite::Result<T> + Send + 'static,
    ) -> T {
        self.db.write_blocking(move |db| f(db)).unwrap()
    }

    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            for delta in self.deltas.try_iter() {
                self.state.push(&delta);
            }
            self.state.poll(&self.scope, true, &self.db, || {});
            if self.state.is_settled(&self.scope) {
                return;
            }
            assert!(Instant::now() < deadline, "the session never settles");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Migawka po wszystkich zmianach jest taka sama jak wczytana teraz z bazy.
    fn assert_fresh(&mut self, context: &str) {
        self.settle();
        let scope = self.scope.clone();
        let fresh = self
            .db
            .read_blocking(move |db| db.contest_snapshot(&scope, &|| false))
            .unwrap()
            .unwrap()
            .1;
        let current = self.state.snapshot(&self.scope).expect("a snapshot");
        assert!(**current == fresh, "{context}");
    }
}

#[test]
fn v160_1c3_changes_of_the_session_need_no_second_read() {
    let mut bench = Bench::new(&[qso(0, "DL1A", 230), qso(1, "DL1A", 230)]);
    assert_eq!(bench.state.snapshot(&bench.scope).unwrap().len(), 2);

    let id = bench.write(|db| db.insert_qso(&qso(2, "EA1A", 281)));
    bench.assert_fresh("insert");
    bench.write(move |db| {
        let mut edited = db.get_qso_by_id(id)?.unwrap();
        edited.band = "15m".into();
        db.update_qso(id, &edited)
    });
    bench.assert_fresh("edit");
    // QSO sprzed sesji, bez oznaczenia zawodów i z innego dziennika nie należą do sesji.
    let mut foreign = [qso(3, "F1A", 227), qso(4, "F2A", 227), qso(5, "F3A", 227)];
    foreign[0].qso_date = "20251128".into();
    foreign[1].contest_id = None;
    foreign[2].journal_id = Some("OTHER".into());
    for q in foreign {
        bench.write(move |db| db.insert_qso(&q));
    }
    bench.assert_fresh("QSOs outside the session");
    assert_eq!(bench.state.snapshot(&bench.scope).unwrap().len(), 3);
    bench.write(move |db| db.delete_qso(id));
    bench.assert_fresh("delete");
    bench.write(|db| {
        db.batch_insert_qsos(&(0..200).map(|n| qso(n, "G1A", 223)).collect::<Vec<_>>())
    });
    bench.assert_fresh("a batch");
    assert_eq!(bench.state.loads(), 1, "only the first read is a full one");
}

#[test]
fn v160_1c3_a_change_too_big_for_deltas_reads_the_session_again() {
    let mut bench = Bench::new(&[qso(0, "DL1A", 230)]);
    bench.write(|db| {
        let rows: Vec<_> = (0..=BATCH_DELTA_LIMIT)
            .map(|n| qso(n, &format!("G{n}A"), 223))
            .collect();
        db.batch_insert_qsos(&rows)
    });
    bench.assert_fresh("a big import");
    assert_eq!(bench.state.loads(), 2);
}

#[test]
fn v160_1c3_another_session_never_uses_the_old_snapshot() {
    let mut bench = Bench::new(&[qso(0, "DL1A", 230), qso(100, "EA1A", 281)]);
    let old = bench.scope.clone();
    let mut later = session();
    later.started_at = START + 3600;
    bench.scope = scope_of(&later);
    bench.state.poll(&bench.scope, true, &bench.db, || {});
    assert!(bench.state.snapshot(&old).is_none());
    assert!(bench.state.current().is_none(), "nothing until it is read");
    bench.settle();
    assert_eq!(bench.state.snapshot(&bench.scope).unwrap().len(), 1);
    // Zmiana RUN/S&P i wymiany nie jest inną sesją.
    let loads = bench.state.loads();
    later.sent_exchange = "Z".into();
    later.esm = false;
    bench.scope = scope_of(&later);
    bench.settle();
    assert_eq!(bench.state.loads(), loads);
}
