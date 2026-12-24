// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Usunięcie ponad `BATCH_DELTA_LIMIT` QSO: jedyna kopia jest w pamięci programu i nie może
//! przepaść (`v1.6.0` #2, `2B.1`).

use super::change_history::{
    assert_equal_to_a_rebuild, click, press, settle, shown, start, station,
};
use super::*;
use crate::core::database::ChangeOrigin;
use crate::core::database::delta::BATCH_DELTA_LIMIT;
use egui::{Key, Modifiers};

const COUNT: usize = BATCH_DELTA_LIMIT + 5;
const REST: &str = "Restore the remaining QSOs";
const LEAVE: &str = "Leave the log unchanged";
const SKIP: &str = "Skip this action";
const COPY: &str = "Restore from the copy";

/// Dziennik `COUNT` QSO z polami dodatkowymi i dwoma krajami; najstarsze ma komentarz.
fn big_log(dir: &std::path::Path) -> SpLogApp {
    let rows: Vec<QsoRecord> = (0..COUNT)
        .map(|n| {
            let mut qso = station(&format!("SP{}X{n}", n % 7), "20m", [269, 230][n % 2]);
            qso.qso_date = format!("202611{:02}", 1 + n / 1440);
            qso.time_on = format!("{:02}{:02}00", n / 60 % 24, n % 60);
            qso
        })
        .collect();
    LogDatabase::open(dir.join("SPLogbook.db"))
        .unwrap()
        .batch_insert_qsos(&rows)
        .unwrap();
    start(dir)
}

fn all(app: &SpLogApp) -> Vec<QsoRecord> {
    let db = app.services.log_db.lock().unwrap();
    let journal = &app.active_journal.id;
    let mut all = db.get_all_qsos_for_journal_with_extras(journal).unwrap();
    all.sort_by_key(|qso| qso.id);
    all
}

fn delete_all(app: &mut SpLogApp) -> Vec<QsoRecord> {
    let before = all(app);
    app.log_view.selected_qso_ids = before.iter().filter_map(|qso| qso.id).collect();
    app.delete_selected_qso();
    settle(app);
    assert_eq!(all(app), []);
    before
}

/// Te same QSO wracają inną drogą, więc dostają nowe `id`.
fn import(app: &mut SpLogApp, qsos: &[QsoRecord]) {
    let qsos: Vec<QsoRecord> = qsos
        .iter()
        .cloned()
        .map(|qso| QsoRecord { id: None, ..qso })
        .collect();
    let db = app.services.log_db.lock().unwrap();
    db.with_origin(ChangeOrigin::Import, |db| db.batch_insert_new_qsos(&qsos))
        .unwrap();
    drop(db);
    app.reload_qsos();
    settle(app);
}

/// Usuwa QSO poza programem operatora (np. przez REST API).
fn remove(app: &mut SpLogApp, qsos: &[QsoRecord]) {
    let ids: Vec<i64> = qsos.iter().filter_map(|qso| qso.id).collect();
    let db = app.services.log_db.lock().unwrap();
    db.with_origin(ChangeOrigin::Api, |db| db.delete_multiple_qsos(&ids))
        .unwrap();
    drop(db);
    app.reload_qsos();
    settle(app);
}

fn open_journal(app: &mut SpLogApp, id: &str) {
    let journal = Journal {
        id: id.to_string(),
        name: id.to_string(),
        ..Default::default()
    };
    app.switch_active_journal(journal);
    settle(app);
}

fn create_journal(app: &SpLogApp, id: &str) {
    let journal = Journal {
        id: id.to_string(),
        name: id.to_string(),
        ..Default::default()
    };
    let db = app.services.log_db.lock().unwrap();
    db.create_journal(&journal).unwrap();
}

fn undo(app: &mut SpLogApp) {
    app.perform_undo();
    settle(app);
}

fn redo(app: &mut SpLogApp) {
    app.perform_redo();
    settle(app);
}

fn texts(ctx: &egui::Context, app: &mut SpLogApp) -> String {
    shown(ctx, app).label_texts().join("\n")
}

fn copy_button(ctx: &egui::Context, app: &mut SpLogApp) -> Option<String> {
    app.log_view.history.window.open(None);
    let names = shown(ctx, app).names_with_role(egui::accesskit::Role::Button);
    names.into_iter().find(|name| name.starts_with(COPY))
}

/// Odmowa cofnięcia nie kasuje jedynej kopii: gdy przeszkoda zniknie, wracają wszystkie QSO.
#[test]
fn v160_2b1_a_refused_undo_keeps_the_only_copy() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = big_log(dir.path());
    let before = delete_all(&mut app);
    import(&mut app, &before[7..8]);
    let imported = all(&app);
    undo(&mut app);
    assert_eq!(
        all(&app),
        imported,
        "nothing is restored without a decision"
    );
    press(&ctx, &mut app, Key::Escape, Modifiers::NONE);
    assert_eq!(all(&app), imported, "Esc changes nothing");
    remove(&mut app, &imported);
    undo(&mut app);
    assert!(all(&app) == before, "{} of {COUNT}", all(&app).len());
    assert_equal_to_a_rebuild(&mut app);
}

/// Część QSO jest już w dzienniku: program mówi ile i pyta. Reszta wraca jednym działaniem bez
/// duplikatów, a ponowienie usuwa tylko to, co wróciło.
#[test]
fn v160_2b1_the_rest_comes_back_without_duplicates() {
    // Przy dziesięciu przeszkodach reszta mieści się w limicie i ma wersje w historii.
    for in_log in [1, 10] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = big_log(dir.path());
        let before = delete_all(&mut app);
        import(&mut app, &before[..in_log]);
        let imported = all(&app);
        undo(&mut app);
        let question = texts(&ctx, &mut app);
        let said = format!("{in_log} of {COUNT}");
        assert!(question.contains(&said), "{said}: {question}");
        assert_eq!(shown(&ctx, &mut app).unnamed_controls(), [""; 0]);
        click(&ctx, &mut app, LEAVE);
        assert_eq!(all(&app), imported);

        let actions = |app: &SpLogApp| {
            let db = app.services.log_db.lock().unwrap();
            let sql = "SELECT COUNT(DISTINCT action_id) FROM qso_history";
            db.raw_conn()
                .query_row(sql, [], |row| row.get::<_, i64>(0))
                .unwrap()
        };
        let known = actions(&app);
        undo(&mut app);
        click(&ctx, &mut app, REST);
        assert_eq!(actions(&app), known + 1, "one action");
        let mut expected = [&before[in_log..], &imported[..]].concat();
        expected.sort_by_key(|qso| qso.id);
        assert!(all(&app) == expected, "{} of {COUNT}", all(&app).len());
        assert_equal_to_a_rebuild(&mut app);

        redo(&mut app);
        assert!(all(&app) == imported, "{} left", all(&app).len());
        assert_equal_to_a_rebuild(&mut app);
        undo(&mut app);
        assert!(all(&app) == expected, "{} of {COUNT}", all(&app).len());
        assert_equal_to_a_rebuild(&mut app);
    }
}

/// Zmiana dziennika nie kasuje kopii: cofnięcie działa do zamknięcia programu.
#[test]
fn v160_2b1_the_copy_survives_a_change_of_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = big_log(dir.path());
    create_journal(&app, "DX");
    let before = delete_all(&mut app);
    open_journal(&mut app, "DX");
    assert!(app.log_view.history.undo_hint().is_none());
    undo(&mut app);
    assert_eq!(all(&app), []);
    open_journal(&mut app, "DEFAULT");
    assert!(app.log_view.history.undo_hint().is_some());
    undo(&mut app);
    assert!(all(&app) == before, "{} of {COUNT}", all(&app).len());
    open_journal(&mut app, "DX");
    open_journal(&mut app, "DEFAULT");
    redo(&mut app);
    assert_eq!(all(&app), []);
    undo(&mut app);
    assert!(all(&app) == before, "{} of {COUNT}", all(&app).len());
    assert_equal_to_a_rebuild(&mut app);
}

/// Pominięte działanie odsłania wcześniejsze, a kopia zostaje w oknie historii zmian.
#[test]
fn v160_2b1_a_skipped_action_uncovers_the_earlier_one() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = big_log(dir.path());
    create_journal(&app, "DX");
    let first = all(&app)[0].id.unwrap();
    app.delete_qso_by_id(first);
    settle(&mut app);
    let before = delete_all(&mut app);
    import(&mut app, &before[..1]);
    let imported = all(&app);
    undo(&mut app);
    click(&ctx, &mut app, SKIP);
    assert_eq!(all(&app), imported);
    // Pominięcie trwa także po zmianie dziennika.
    open_journal(&mut app, "DX");
    assert_eq!(copy_button(&ctx, &mut app), None, "a copy of another log");
    app.log_view.history.window.is_open = false;
    open_journal(&mut app, "DEFAULT");
    undo(&mut app);
    assert_eq!(all(&app).len(), 2, "the earlier deletion was undone");

    let button = copy_button(&ctx, &mut app).expect("the copy is in the window");
    click(&ctx, &mut app, &button);
    click(&ctx, &mut app, REST);
    app.log_view.history.window.is_open = false;
    assert_eq!(all(&app).len(), COUNT);
    assert_equal_to_a_rebuild(&mut app);
    redo(&mut app);
    assert_eq!(all(&app).len(), 2);
    assert_equal_to_a_rebuild(&mut app);
}

/// Dziennika z tymi QSO już nie ma: czytelna odmowa, a kopia zostaje.
#[test]
fn v160_2b1_a_deleted_log_is_named_and_the_copy_stays() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = big_log(dir.path());
    create_journal(&app, "DX");
    {
        let db = app.services.log_db.lock().unwrap();
        let sql = "UPDATE qso_records SET journal_id = 'DX'";
        db.execute_batch_for_test(sql).unwrap();
    }
    open_journal(&mut app, "DX");
    let before = delete_all(&mut app);
    {
        let db = app.services.log_db.lock().unwrap();
        let sql = "DELETE FROM journals WHERE id = 'DX'";
        db.execute_batch_for_test(sql).unwrap();
    }
    undo(&mut app);
    let refused = texts(&ctx, &mut app);
    assert!(refused.contains("no longer exists"), "{refused}");
    click(&ctx, &mut app, LEAVE);
    create_journal(&app, "DX");
    undo(&mut app);
    assert!(all(&app) == before, "{} of {COUNT}", all(&app).len());
}

/// Błąd zapisu niczego nie kasuje: ani QSO, ani kopii, ani miejsca na stosie.
#[test]
fn v160_2b1_a_failed_write_keeps_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = big_log(dir.path());
    let before = delete_all(&mut app);
    let sql = |app: &SpLogApp, sql: &str| {
        let db = app.services.log_db.lock().unwrap();
        db.execute_batch_for_test(sql).unwrap();
    };
    sql(
        &app,
        "CREATE TEMP TRIGGER full_disk BEFORE INSERT ON main.qso_records \
         WHEN NEW.callsign LIKE '%X2000' BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    );
    undo(&mut app);
    assert_eq!(all(&app), []);
    let refused = texts(&ctx, &mut app);
    assert!(refused.contains("disk full"), "{refused}");
    click(&ctx, &mut app, LEAVE);
    sql(&app, "DROP TRIGGER full_disk");
    undo(&mut app);
    assert!(all(&app) == before, "{} of {COUNT}", all(&app).len());
}

/// Potwierdzenie, które przyszło po cofnięciu, nie ginie po ponowieniu i kolejnym cofnięciu.
#[test]
fn v160_2b1_a_later_confirmation_stays_in_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = big_log(dir.path());
    let before = delete_all(&mut app);
    undo(&mut app);
    let confirmed = before[3].id.unwrap();
    super::change_history::write_as(&app, ChangeOrigin::Confirmation, confirmed, |qso| {
        qso.lotw_qsl_rcvd = "Y".to_string();
    });
    app.reload_qsos();
    settle(&mut app);
    let current = all(&app);
    redo(&mut app);
    assert_eq!(all(&app), []);
    undo(&mut app);
    assert!(all(&app) == current, "{} of {COUNT}", all(&app).len());
    assert_equal_to_a_rebuild(&mut app);
}

/// Ponowienie, po którym nie ma już czego usunąć, nie zasłania wcześniejszych.
#[test]
fn v160_2b1_an_empty_redo_steps_aside() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = big_log(dir.path());
    let first = all(&app)[0].id.unwrap();
    delete_all(&mut app);
    undo(&mut app);
    let restored = all(&app);
    remove(&mut app, &restored);
    redo(&mut app);
    assert!(app.log_view.history.redo_hint().is_none());
    assert!(all(&app).iter().all(|qso| qso.id != Some(first)));
}
