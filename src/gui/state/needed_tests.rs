// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy przyrostowej migawki „needed” (`v1.6.0` `1C.1a`): po każdej serii zmian jest
//! identyczna z wczytaną od zera, a pełne wczytanie zdarza się tylko wtedy, gdy jest potrzebne.
//! Wyłącznie `tempdir`.

use super::*;
use crate::core::awards::sink::REBUILD_BUFFER_LIMIT;
use crate::core::database::delta::{BATCH_DELTA_LIMIT, DeltaHub};
use crate::core::database::{DbHandle, Journal, QsoDelta};
use crate::core::qso::QsoRecord;
use crate::core::spot_need::{NeedRules, SpotFacts, SpotNeed, assess};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(30);

/// Baza w pliku, kanał delt i stan migawki dziennika `journal`, jak w wątku UI.
struct Bench {
    db: DbHandle,
    deltas: Receiver<Arc<QsoDelta>>,
    state: NeededState,
    journal: &'static str,
    _dir: tempfile::TempDir,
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
            state: NeededState::default(),
            journal: "DEFAULT",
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

    fn insert(&self, qso: QsoRecord) -> i64 {
        self.write(move |db| db.insert_qso(&qso))
    }

    fn poll(&mut self) {
        self.state.poll(self.journal, true, &self.db, || {});
    }

    /// Jedna klatka: odebranie delt i nałożenie ich na migawkę.
    fn frame(&mut self) {
        for delta in self.deltas.try_iter() {
            self.state.push(&delta);
        }
        self.poll();
    }

    fn settle(&mut self) {
        let deadline = Instant::now() + LIMIT;
        loop {
            self.frame();
            if self.state.is_settled(self.journal) {
                return;
            }
            assert!(Instant::now() < deadline, "the counters never settle");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Czeka na koniec wątku wczytującego, bez odbierania wyniku.
    fn finish_worker(&self) {
        let deadline = Instant::now() + LIMIT;
        while !self
            .state
            .workers
            .iter()
            .all(std::thread::JoinHandle::is_finished)
        {
            assert!(Instant::now() < deadline, "the worker never ends");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn fresh(&self) -> NeedSnapshot {
        let journal = self.journal;
        self.db
            .read_blocking(move |db| db.need_snapshot(journal, &|| false))
            .unwrap()
            .unwrap()
            .1
    }

    #[track_caller]
    fn assert_fresh(&self, context: &str) {
        let snapshot = self.state.snapshot(self.journal).expect("a snapshot");
        assert!(**snapshot == self.fresh(), "{context}");
    }

    fn need(&self, call: &str, dxcc: u32) -> SpotNeed {
        let facts = SpotFacts {
            call,
            dxcc: Some(dxcc),
            band: "20m",
            mode: Some("CW"),
        };
        let snapshot = self.state.snapshot(self.journal).map(Arc::as_ref);
        assess(snapshot, &facts, &NeedRules::default()).need
    }
}

fn qso(n: usize, call: &str, dxcc: u32) -> QsoRecord {
    let mut q = QsoRecord::new(call, "20m", "CW");
    q.qso_date = format!(
        "{}{:02}{:02}",
        2000 + n / 336,
        1 + (n / 28) % 12,
        1 + n % 28
    );
    q.time_on = "120000".into();
    q.dxcc = Some(dxcc);
    q.journal_id = Some("DEFAULT".into());
    q
}

struct Rng(u64);

impl Rng {
    /// xorshift64
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
    /// Nowe wartości pól, od których zależy migawka.
    fn fill(&mut self, q: &mut QsoRecord) {
        q.callsign = self.pick(&["SP1A", "DL1A", "K1A", "G1A"]).into();
        q.band = self.pick(&["20m", "20M", "40m", "OTHER", " 15m"]).into();
        // Radio, formularz i import ADIF zapisują tę samą emisję inaczej (`A-MED-02`).
        let (mode, submode) = self.pick(&[
            ("CW", None),
            ("CW-R", None),
            ("SSB", None),
            ("usb", None),
            ("LSB", None),
            ("SSB", Some("USB")),
            ("FT8", None),
            ("FT4", None),
            ("MFSK", Some("FT4")),
            ("MFSK", Some("JS8")),
            ("JS8", None),
            ("MFSK", None),
            ("PSK", Some("PSK31")),
            ("PSK", Some("psk31 ")),
            ("PSK31", None),
            ("PSK", None),
            ("PSK", Some("")),
            ("RTTY", None),
        ]);
        q.mode = mode.into();
        q.submode = submode.map(Into::into);
        q.dxcc = self.pick(&[None, Some(0), Some(230), Some(269), Some(291)]);
        q.qsl_rcvd = self.pick(&["N", "Y", "y"]).into();
        q.lotw_qsl_rcvd = self.pick(&["N", "Y", "V"]).into();
        q.eqsl_qsl_rcvd = self.pick(&["N", "Y"]).into();
        q.journal_id = self
            .pick(&[None, Some("DEFAULT"), Some("DEFAULT"), Some("OTHER")])
            .map(Into::into);
    }
}

/// Losowa seria zmian; `reloads` dokłada pełne wczytania w trakcie zapisów.
fn random_series(seed: u64, steps: usize, reloads: bool) {
    let mut rng = Rng(seed);
    let mut n = 0;
    let mut next = |rng: &mut Rng| {
        n += 1;
        let mut q = qso(n, "SP1A", 269);
        rng.fill(&mut q);
        q
    };
    let rows: Vec<_> = (0..60).map(|_| next(&mut rng)).collect();
    let mut bench = Bench::new(&rows);
    let mut deleted: Vec<QsoRecord> = Vec::new();
    let mut done = [0usize; 7];
    for step in 0..steps {
        let all = bench.db.read_blocking(LogDatabase::get_all_qsos).unwrap();
        let operation = if all.len() < 10 { 0 } else { rng.below(7) };
        done[operation] += 1;
        match operation {
            0 => {
                bench.insert(next(&mut rng));
            }
            1 => {
                let mut q = all[rng.below(all.len())].clone();
                rng.fill(&mut q);
                bench.write(move |db| db.update_qso(q.id.unwrap(), &q));
            }
            // Edycja, która nie zmienia liczników.
            2 => {
                let mut q = all[rng.below(all.len())].clone();
                q.comment = Some(format!("edit {step}"));
                bench.write(move |db| db.update_qso(q.id.unwrap(), &q));
            }
            3 => {
                let first = rng.below(all.len());
                let gone: Vec<_> = all[first..all.len().min(first + 1 + rng.below(4))].to_vec();
                let ids: Vec<i64> = gone.iter().filter_map(|q| q.id).collect();
                bench.write(move |db| db.delete_multiple_qsos(&ids));
                deleted.extend(gone);
            }
            4 => {
                let back: Vec<_> = deleted
                    .drain(..deleted.len().min(3))
                    .filter(|q| q.journal_id.as_deref() == Some("DEFAULT"))
                    .collect();
                bench.write(move |db| db.restore_multiple_qsos_scoped("DEFAULT", &back));
            }
            5 => {
                let batch: Vec<_> = (0..=rng.below(5)).map(|_| next(&mut rng)).collect();
                bench.write(move |db| db.batch_insert_new_qsos(&batch));
            }
            _ => {
                let report = vec![all[rng.below(all.len())].clone()];
                bench.write(move |db| db.mark_eqsl_confirmed_batch_for_journal("DEFAULT", &report));
            }
        }
        if reloads && rng.below(4) == 0 {
            bench.state.request_reload();
        }
        // Klatka nie zawsze zdąży między zapisami, a odczyt w toku trwa kilka zapisów.
        if rng.below(3) > 0 {
            bench.frame();
        }
        if step % 10 == 9 {
            bench.settle();
            bench.assert_fresh(&format!("seed {seed}, step {step}"));
        }
    }
    assert!(done.iter().all(|count| *count > 0), "{done:?}");
    if !reloads {
        assert_eq!(bench.state.loads(), 1, "only the first read is a full one");
    }
}

#[test]
fn v160_incremental_counters_equal_a_full_read() {
    for seed in [0x1C1A, 0xBEEF, 7] {
        random_series(seed, 200, false);
    }
}

/// Zapisy w trakcie pełnych wczytań: żadna delta nie ginie i żadna nie liczy się dwa razy.
#[test]
fn v160_changes_during_a_full_read_count_exactly_once() {
    for seed in [0x5EED, 42] {
        random_series(seed, 200, true);
    }
    // Zapis przed migawką odczytu, a jego delta dopiero po niej (`seq <= S`).
    let mut bench = Bench::new(&[qso(0, "DL1A", 230)]);
    bench.insert(qso(1, "SP1A", 269));
    bench.state.request_reload();
    bench.poll();
    bench.finish_worker();
    // Zapis po migawce odczytu, przed odebraniem wyniku (`seq > S`).
    bench.insert(qso(2, "K1A", 291));
    bench.settle();
    bench.assert_fresh("one change on each side of the read");
    assert_eq!(bench.state.loads(), 2);
}

/// Usunięcie jednego z dwóch takich samych QSO nie kasuje `Worked`.
#[test]
fn v160_a_duplicate_station_stays_worked_until_its_last_qso_is_deleted() {
    let mut bench = Bench::new(&[qso(0, "SP1A", 269), qso(1, "SP2B", 269)]);
    let second = bench.insert(qso(2, "SP1A", 269));
    bench.settle();
    let first = bench
        .db
        .read_blocking(LogDatabase::get_all_qsos)
        .unwrap()
        .iter()
        .find(|q| q.callsign == "SP1A" && q.id != Some(second))
        .and_then(|q| q.id)
        .unwrap();
    for (id, expected) in [(first, SpotNeed::Worked), (second, SpotNeed::Unconfirmed)] {
        bench.write(move |db| db.delete_qso(id));
        bench.settle();
        assert_eq!(bench.need("SP1A", 269), expected);
        bench.assert_fresh("a deleted duplicate");
    }
    assert_eq!(bench.state.loads(), 1);
}

/// `DXCC` 0 ↔ kraj w edycji: `0` nigdy nie jest krajem.
#[test]
fn v160_an_edit_between_dxcc_zero_and_an_entity_moves_the_counters() {
    let mut bench = Bench::new(&[]);
    let id = bench.insert(qso(0, "SP1A/MM", 0));
    for (dxcc, expected) in [
        (0, SpotNeed::Atno),
        (269, SpotNeed::Unconfirmed),
        (0, SpotNeed::Atno),
    ] {
        bench.write(move |db| db.update_qso(id, &qso(0, "SP1A/MM", dxcc)));
        bench.settle();
        assert_eq!(bench.need("SP9ZZ", 269), expected, "DXCC {dxcc}");
        assert_eq!(bench.need("SP9ZZ", 0), SpotNeed::Standard);
        bench.assert_fresh("an edited DXCC");
    }
    assert_eq!(bench.state.loads(), 1);
}

/// Zmiana dziennika, gdy odczyt poprzedniego jest w toku albo gotowy do odebrania.
#[test]
fn v160_a_journal_switch_during_a_full_read_drops_its_result() {
    let mut other = qso(1, "DL1A", 230);
    other.journal_id = Some("OTHER".into());
    let mut bench = Bench::new(&[qso(0, "SP1A", 269), other]);
    for finished in [false, true] {
        bench.journal = "DEFAULT";
        bench.settle();
        bench.state.request_reload();
        bench.poll();
        if finished {
            bench.finish_worker();
        }
        bench.insert(qso(10 + usize::from(finished), "K1A", 291));
        bench.journal = "OTHER";
        bench.frame();
        assert!(bench.state.snapshot("DEFAULT").is_none());
        bench.settle();
        bench.assert_fresh("the other journal");
        assert_eq!(bench.need("SP1A", 269), SpotNeed::Atno);
        assert_eq!(bench.need("DL1A", 230), SpotNeed::Worked);
    }
}

/// Luka w `seq` (zgubiona delta) i zmiana, która nie pasuje do migawki, kończą się pełnym
/// wczytaniem.
#[test]
fn v160_a_gap_or_a_mismatch_reads_the_counters_again() {
    let mut bench = Bench::new(&[qso(0, "SP1A", 269)]);
    bench.insert(qso(1, "DL1A", 230));
    let lost = bench.deltas.try_iter().count();
    assert_eq!(lost, 1);
    bench.insert(qso(2, "K1A", 291));
    bench.settle();
    assert_eq!(bench.state.loads(), 2);
    bench.assert_fresh("after a gap");
    assert_eq!(bench.need("DL1A", 230), SpotNeed::Worked);

    let seq = bench.state.ready.as_ref().unwrap().seq + 1;
    bench.state.push(&Arc::new(QsoDelta::Single {
        seq,
        change: QsoChange::Deleted(Box::new(qso(3, "VK1A", 150))),
    }));
    bench.settle();
    assert_eq!(bench.state.loads(), 3);
    bench.assert_fresh("after a mismatch");
}

/// Operacja ponad limit delty (`JournalReset`) wczytuje liczniki raz; import w limicie i duża
/// operacja w innym dzienniku — wcale.
#[test]
fn v160_only_a_large_operation_on_the_journal_reads_the_counters_again() {
    let mut bench = Bench::new(&[qso(0, "SP1A", 269)]);
    let batch = |from: usize, count: usize, journal: &str| -> Vec<QsoRecord> {
        (from..from + count)
            .map(|n| {
                let mut q = qso(n, "DL1A", 230);
                q.journal_id = Some(journal.into());
                q
            })
            .collect()
    };
    for (rows, loads) in [
        (batch(1, 50, "DEFAULT"), 1),
        (batch(1, BATCH_DELTA_LIMIT + 1, "OTHER"), 1),
        (batch(100, 1, "DEFAULT"), 1),
        (batch(200, BATCH_DELTA_LIMIT + 1, "DEFAULT"), 2),
        (batch(5000, 1, "DEFAULT"), 2),
    ] {
        bench.write(move |db| db.batch_insert_new_qsos(&rows));
        bench.settle();
        assert_eq!(bench.state.loads(), loads);
        bench.assert_fresh("a batch");
    }
}

/// Więcej delt niż mieści bufor w trakcie odczytu: odczyt rusza od nowa, nic nie ginie.
#[test]
fn v160_a_full_buffer_during_a_read_starts_it_again() {
    let mut bench = Bench::new(&[qso(0, "SP1A", 269)]);
    bench.state.request_reload();
    bench.poll();
    let rows: Vec<_> = (1..=REBUILD_BUFFER_LIMIT + 5)
        .map(|n| qso(n, "DL1A", 230))
        .collect();
    bench.write(move |db| rows.iter().try_for_each(|q| db.insert_qso(q).map(drop)));
    bench.settle();
    bench.assert_fresh("after an overflow");
    assert_eq!(bench.state.loads(), 3);
}

#[test]
fn v160_a_full_read_can_be_cancelled() {
    let bench = Bench::new(&[qso(0, "SP1A", 269)]);
    let cancelled = bench
        .db
        .read_blocking(|db| db.need_snapshot("DEFAULT", &|| true))
        .unwrap();
    assert!(cancelled.is_none());
}
