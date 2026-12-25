// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::super::IMPORT_CHUNK;
use super::super::tests::{TestFixture, sample_valid_qso};
use super::*;
use crate::core::qso::QsoRecord;

/// `count` różnych QSO: inny znak i minuta.
fn many_qsos(count: usize) -> Vec<QsoRecord> {
    (0..count)
        .map(|n| {
            let mut qso = sample_valid_qso(&format!("SP{}AA{n}", n % 10));
            qso.qso_date = format!("202601{:02}", 1 + n / 1440 % 28);
            qso.time_on = format!("{:02}{:02}00", n / 60 % 24, n % 60);
            qso
        })
        .collect()
}

fn job(content: String, marker: Option<PathBuf>) -> AdifImportJob {
    AdifImportJob {
        source: AdifSource::Text {
            name: "test.adi".to_string(),
            content,
        },
        journal_id: "DEFAULT".to_string(),
        journal_name: "Dom".to_string(),
        marker,
    }
}

fn adif(qsos: &[QsoRecord]) -> String {
    crate::core::adif::export_adif(qsos, "test", "SP6INA")
}

#[test]
fn v160_4b_chunks_store_what_one_batch_would() {
    let qsos = many_qsos(IMPORT_CHUNK * 2 + 7);
    let fixture = TestFixture::new();
    let mut steps = Vec::new();
    let options = ImportOptions {
        origin: ChangeOrigin::Import,
        journal_id: "DEFAULT".to_string(),
        enrich: true,
        keep_probable_duplicates: false,
    };
    let done = fixture
        .ingestor
        .import_in_chunks(qsos.clone(), &options, &mut |stored, total| {
            steps.push((stored, total));
            true
        });
    assert!(matches!(done.end, ImportEnd::Done), "{done:?}");
    let total = qsos.len();
    assert_eq!(
        steps,
        [
            (0, total),
            (IMPORT_CHUNK, total),
            (2 * IMPORT_CHUNK, total),
            (total, total)
        ]
    );
    let whole = TestFixture::new();
    let batch = whole.ingestor.import_batch(qsos, &options).unwrap();
    assert_eq!(done.report, batch);
    let strip = |fixture: &TestFixture| {
        let mut rows = fixture.qsos_for_journal("DEFAULT");
        for row in &mut rows {
            row.id = None;
        }
        rows.sort_by(|a, b| a.callsign.cmp(&b.callsign));
        format!("{rows:?}")
    };
    assert_eq!(strip(&fixture), strip(&whole));
}

/// „Przerwij”: raport podaje dokładną liczbę zapisanych, a ślad znika, bo operator o tym wie.
#[test]
fn v160_4b_a_cancelled_import_counts_what_it_stored() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("import.json");
    let fixture = TestFixture::new();
    let control = ImportControl::default();
    let ingestor = fixture.ingestor.clone();
    let text = adif(&many_qsos(IMPORT_CHUNK * 3));
    let outcome = std::thread::scope(|scope| {
        let work = scope.spawn(|| run(&ingestor, job(text, Some(marker.clone())), &control));
        while !matches!(control.stage(), ImportStage::Storing { .. }) {
            std::thread::yield_now();
        }
        control.cancel();
        work.join().unwrap()
    });
    assert!(matches!(outcome.end, AdifImportEnd::Cancelled));
    assert_eq!(outcome.total, IMPORT_CHUNK * 3);
    assert_eq!(outcome.report.inserted, fixture.count_qsos());
    assert!(outcome.report.inserted < outcome.total);
    assert_eq!(ImportMarker::load(&marker), None);
}

/// Program zamknięty w trakcie: ślad mówi, ile zapisano, a ponowny import dopisuje resztę.
#[test]
fn v160_4b_a_closed_program_leaves_a_note_and_the_rest_can_be_added() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("import.json");
    let fixture = TestFixture::new();
    let control = ImportControl::default();
    let ingestor = fixture.ingestor.clone();
    let text = adif(&many_qsos(IMPORT_CHUNK * 3));
    let again = text.clone();
    std::thread::scope(|scope| {
        scope.spawn(|| run(&ingestor, job(text, Some(marker.clone())), &control));
        while !matches!(control.stage(), ImportStage::Storing { .. }) {
            std::thread::yield_now();
        }
        control.close();
    });
    let left = ImportMarker::load(&marker).expect("marker");
    assert_eq!(left.stored, fixture.count_qsos());
    assert_eq!(left.total, IMPORT_CHUNK * 3);
    assert_eq!(
        (left.source.as_str(), left.journal.as_str()),
        ("test.adi", "Dom")
    );
    let second = run(
        &fixture.ingestor,
        job(again, Some(marker.clone())),
        &ImportControl::default(),
    );
    assert!(matches!(second.end, AdifImportEnd::Done));
    assert_eq!(second.report.skipped_duplicates, left.stored);
    assert_eq!(fixture.count_qsos(), IMPORT_CHUNK * 3);
    assert_eq!(ImportMarker::load(&marker), None);
}

#[test]
fn v160_4b_cancel_while_reading_stores_nothing() {
    let fixture = TestFixture::new();
    let control = ImportControl::default();
    control.cancel();
    let outcome = run(&fixture.ingestor, job(adif(&many_qsos(10)), None), &control);
    assert!(matches!(outcome.end, AdifImportEnd::Cancelled));
    assert_eq!((outcome.report.inserted, fixture.count_qsos()), (0, 0));
}

#[test]
fn v160_4b_a_missing_file_and_a_damaged_marker_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let fixture = TestFixture::new();
    let mut missing = job(String::new(), None);
    missing.source = AdifSource::File(dir.path().join("brak.adi"));
    let outcome = run(&fixture.ingestor, missing, &ImportControl::default());
    assert!(matches!(outcome.end, AdifImportEnd::Unreadable(_)));
    let marker = dir.path().join("import.json");
    std::fs::write(&marker, b"{").unwrap();
    assert_eq!(ImportMarker::load(&marker), Some(ImportMarker::default()));
}
