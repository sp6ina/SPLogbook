// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Edycja bez utraty danych, trwałe cofanie i okno „Historia zmian” (`v1.6.0` #2, `2B`).

use super::app_history::{action_text, reverse_label};
use super::*;
use crate::core::database::ChangeOrigin;
use crate::core::database::delta::BATCH_DELTA_LIMIT;
use crate::core::i18n::{Key as TextKey, Language, Msg, key, tr};
use crate::gui::a11y::audit::A11yTree;
use crate::sync::store::SyncStore;
use egui::accesskit::Role;
use egui::{Key, Modifiers};

const EN: Language = Language::En;

pub(super) fn station(call: &str, band: &str, dxcc: u32) -> QsoRecord {
    let mut qso = QsoRecord::new(call, band, "CW");
    qso.qso_date = "20261224".to_string();
    qso.time_on = "120000".to_string();
    qso.dxcc = Some(dxcc);
    qso.journal_id = Some("DEFAULT".to_string());
    qso.extra_fields = vec![("NOTES".to_string(), "antena".to_string())];
    qso
}

pub(super) fn start(dir: &std::path::Path) -> SpLogApp {
    let mut app = file_backed_app(dir);
    app.gui.appearance.language = EN;
    settle(&mut app);
    app
}

/// Dziennik z dwiema stacjami; `id` pierwszej.
pub(super) fn log_with_two(dir: &std::path::Path) -> (SpLogApp, i64) {
    let mut app = start(dir);
    let add = |app: &SpLogApp, qso| {
        let ingestor = &app.services.ingestor;
        ingestor
            .ingest(qso, QsoOrigin::Form)
            .unwrap()
            .qso
            .id
            .unwrap()
    };
    let id = add(&app, station("SP6ABC", "20m", 269));
    add(&app, station("DL1XYZ", "20m", 230));
    app.reload_qsos();
    settle(&mut app);
    (app, id)
}

/// Czeka na dziennik i na wątki historii (stos cofania, strona okna).
pub(super) fn settle(app: &mut SpLogApp) {
    assert!(app.settle_log(SETTLE));
    let deadline = std::time::Instant::now() + SETTLE;
    loop {
        app.poll_history();
        let history = &app.log_view.history;
        if history.loaded.is_some() && history.window.pending.is_none() && history.moving.is_none()
        {
            // Duża zmiana kończy się przeładowaniem dziennika w tle.
            assert!(app.settle_log(SETTLE));
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the history is read");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn draw(app: &mut SpLogApp, ui: &mut egui::Ui) {
    app.handle_input_and_shortcuts(ui.ctx());
    crate::gui::logbook_table::render_edit_qso_dialog(app, ui.ctx());
    crate::gui::history_window::render_history_window(app, ui.ctx());
    crate::gui::history_window::render_conflict_window(app, ui.ctx());
    crate::gui::history_window::render_large_question(app, ui.ctx());
}

/// Duży ekran, żeby całe okna były widoczne.
fn frame(ctx: &egui::Context, app: &mut SpLogApp, events: Vec<egui::Event>) -> A11yTree {
    ctx.enable_accesskit();
    let size = egui::vec2(1400.0, 1600.0);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| draw(app, ui));
    output.textures_delta.clear();
    A11yTree::from_update(&output.platform_output.accesskit_update.unwrap())
}

pub(super) fn shown(ctx: &egui::Context, app: &mut SpLogApp) -> A11yTree {
    for _ in 0..3 {
        settle(app);
        let _ = frame(ctx, app, Vec::new());
    }
    settle(app);
    frame(ctx, app, Vec::new())
}

pub(super) fn click(ctx: &egui::Context, app: &mut SpLogApp, name: &str) {
    let events = shown(ctx, app).click_events(name);
    let _ = frame(ctx, app, events);
    settle(app);
}

pub(super) fn press(ctx: &egui::Context, app: &mut SpLogApp, key: Key, modifiers: Modifiers) {
    let _ = frame(ctx, app, s17g_key_tap(key, modifiers));
    settle(app);
}

pub(super) fn stored(app: &SpLogApp, id: i64) -> Option<QsoRecord> {
    let db = app.services.log_db.lock().unwrap();
    db.get_qso_by_id(id).unwrap()
}

/// Zapis spoza okna edycji, np. potwierdzenie z LoTW w trakcie edycji.
pub(super) fn write_as(
    app: &SpLogApp,
    origin: ChangeOrigin,
    id: i64,
    edit: impl FnOnce(&mut QsoRecord),
) {
    let mut qso = stored(app, id).unwrap();
    edit(&mut qso);
    let db = app.services.log_db.lock().unwrap();
    db.with_origin(origin, |db| db.update_qso(id, &qso))
        .unwrap();
}

fn edit(app: &mut SpLogApp, id: i64, change: impl FnOnce(&mut QsoRecord)) {
    app.open_qso_editor(id);
    change(app.log_view.editing_qso.as_mut().unwrap());
    app.save_edited_qso();
    settle(app);
}

type AwardState = (Vec<u32>, Vec<u32>, Vec<(String, String, String)>);

fn awards(app: &SpLogApp) -> AwardState {
    let awards = app.services.awards_engine.lock().unwrap();
    let mut worked: Vec<u32> = awards.worked_dxcc_all().iter().copied().collect();
    let mut confirmed: Vec<u32> = awards.confirmed_dxcc().iter().copied().collect();
    let mut calls: Vec<_> = awards.worked_calls.combinations().iter().cloned().collect();
    worked.sort_unstable();
    confirmed.sort_unstable();
    calls.sort();
    (worked, confirmed, calls)
}

/// Widok i dyplomy po działaniu są takie jak po pełnej przebudowie z bazy.
pub(super) fn assert_equal_to_a_rebuild(app: &mut SpLogApp) {
    settle(app);
    let rebuilt = index_state(&rebuilt_from_db(app));
    assert_eq!(index_state(app.log_index().unwrap()), rebuilt);
    let incremental = awards(app);
    app.rebuild_awards_full();
    settle(app);
    assert_eq!(awards(app), incremental);
}

pub(super) fn text(name: TextKey) -> &'static str {
    tr(name, EN)
}

/// Kryterium Bramki `#2`: edycja, zamknięcie programu, `Ctrl+Z`, `Ctrl+Y`; podpowiedź mówi
/// dokładnie, co się cofnie, a dyplomy i indeks są równe pełnej przebudowie.
#[test]
fn v160_2b_ctrl_z_after_a_restart_equals_a_full_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (id, original) = {
        let (mut app, id) = log_with_two(dir.path());
        let original = stored(&app, id).unwrap();
        edit(&mut app, id, |qso| {
            qso.band = "40m".to_string();
            qso.dxcc = Some(291);
        });
        (id, original)
    };
    let mut app = start(dir.path());
    let edited = stored(&app, id).unwrap();
    let label = reverse_label(&app, true);
    assert!(
        label.starts_with("Undo: edit of SP6ABC, 20m → 40m"),
        "{label}"
    );
    assert_eq!(reverse_label(&app, false), "Redo");
    let before = awards(&app);
    press(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
    assert_eq!(stored(&app, id).unwrap(), original);
    assert_ne!(awards(&app), before);
    assert_equal_to_a_rebuild(&mut app);
    let label = reverse_label(&app, false);
    assert!(
        label.starts_with("Redo: edit of SP6ABC, 20m → 40m"),
        "{label}"
    );
    let message = app.gui.chrome.status_message.clone().unwrap();
    assert!(
        message.starts_with("Undone: edit of SP6ABC, 20m → 40m"),
        "{message}"
    );

    drop(app);
    let mut app = start(dir.path());
    press(&ctx, &mut app, Key::Y, Modifiers::COMMAND);
    assert_eq!(stored(&app, id).unwrap(), edited);
    assert_eq!(awards(&app), before);
    assert_equal_to_a_rebuild(&mut app);
}

/// Usunięte QSO wraca z tym samym `id` i polami dodatkowymi także po restarcie.
#[test]
fn v160_2b_a_deleted_qso_comes_back_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id) = log_with_two(dir.path());
    let original = stored(&app, id).unwrap();
    app.delete_qso_by_id(id);
    assert_eq!(stored(&app, id), None);
    drop(app);
    let mut app = start(dir.path());
    assert_eq!(reverse_label(&app, true), "Undo: deletion of SP6ABC");
    app.perform_undo();
    assert_eq!(stored(&app, id).unwrap(), original);
    assert_equal_to_a_rebuild(&mut app);
    // QSO dodanego ręcznie `Ctrl+Z` nie usuwa.
    app.perform_undo();
    settle(&mut app);
    assert_eq!(app.journal_len(), 2);
    let toast = app
        .gui
        .chrome
        .toasts
        .visible()
        .last()
        .unwrap()
        .message
        .clone();
    assert_eq!(toast, text(key::HISTORY_NOTHING_TO_UNDO));
}

/// Potwierdzenie, które przyszło w trakcie edycji, nie znika po zapisie okna.
#[test]
fn v160_2b_a_confirmation_received_while_editing_stays() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, id) = log_with_two(dir.path());
    app.open_qso_editor(id);
    write_as(&app, ChangeOrigin::Confirmation, id, |qso| {
        qso.lotw_qsl_rcvd = "Y".to_string();
    });
    let remove = Msg::new(key::QSO_EXTRA_REMOVE)
        .arg("field", "NOTES")
        .text(EN);
    click(&ctx, &mut app, &remove);
    app.log_view.editing_qso.as_mut().unwrap().comment = Some("5W".to_string());
    app.save_edited_qso();
    assert!(app.log_view.editing_qso.is_none() && app.log_view.history.conflict.is_none());
    let qso = stored(&app, id).unwrap();
    assert_eq!(qso.lotw_qsl_rcvd, "Y");
    assert_eq!(qso.comment.as_deref(), Some("5W"));
    assert_eq!(qso.extra_fields, [], "a removed field is saved");
    assert_equal_to_a_rebuild(&mut app);
}

/// To samo pole zmienione w międzyczasie: obie wartości i jawna decyzja, także z klawiatury.
#[test]
fn v160_2b_a_conflict_shows_both_values_and_asks() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, id) = log_with_two(dir.path());
    let meet = |app: &mut SpLogApp, mine: &str, current: &str| {
        app.open_qso_editor(id);
        write_as(app, ChangeOrigin::Lan, id, |qso| {
            qso.name = Some(current.to_string());
        });
        let edited = app.log_view.editing_qso.as_mut().unwrap();
        edited.name = Some(mine.to_string());
        edited.comment = Some(format!("{mine} 5W"));
        app.save_edited_qso();
        assert!(app.log_view.editing_qso.is_some(), "nothing is lost");
    };
    meet(&mut app, "Ola", "Jan");
    let texts = shown(&ctx, &mut app).label_texts();
    let line = texts
        .iter()
        .find(|t| t.contains("Ola") && t.contains("Jan"));
    assert!(
        line.is_some_and(|t| t.contains(text(key::HISTORY_NO_VALUE))),
        "{texts:?}"
    );
    assert_eq!(stored(&app, id).unwrap().name.as_deref(), Some("Jan"));
    // `Esc` porzuca zapis, ale nie wpisane wartości.
    press(&ctx, &mut app, Key::Escape, Modifiers::NONE);
    assert!(app.log_view.history.conflict.is_none());
    let open = app.log_view.editing_qso.as_ref().unwrap();
    assert_eq!(open.name.as_deref(), Some("Ola"));
    app.save_edited_qso();
    click(&ctx, &mut app, text(key::CONFLICT_KEEP_CURRENT));
    let kept = stored(&app, id).unwrap();
    assert_eq!(kept.name.as_deref(), Some("Jan"));
    assert_eq!(kept.comment.as_deref(), Some("Ola 5W"));
    assert!(app.log_view.editing_qso.is_none());

    meet(&mut app, "Ela", "Ewa");
    click(&ctx, &mut app, text(key::CONFLICT_USE_MINE));
    assert_eq!(stored(&app, id).unwrap().name.as_deref(), Some("Ela"));
    assert!(app.log_view.editing_qso.is_none());

    // Cofnięcie pola, które ktoś potem zmienił, też pyta.
    write_as(&app, ChangeOrigin::Lan, id, |qso| {
        qso.name = Some("Iza".to_string());
    });
    press(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
    assert!(app.log_view.history.conflict.is_some());
    assert_eq!(stored(&app, id).unwrap().name.as_deref(), Some("Iza"));
    click(&ctx, &mut app, text(key::CONFLICT_USE_MINE));
    assert_eq!(stored(&app, id).unwrap().name.as_deref(), Some("Ewa"));
}

/// Okno historii: skąd, które pola, wartości przed i po; usunięte QSO da się znaleźć i
/// przywrócić, a przywrócenie cofnąć.
#[test]
fn v160_2b_the_history_window_finds_and_restores_a_deleted_qso() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, id) = log_with_two(dir.path());
    edit(&mut app, id, |qso| qso.band = "40m".to_string());
    app.delete_qso_by_id(id);
    app.log_view.history.window.open(None);
    let tree = shown(&ctx, &mut app);
    let texts = tree.label_texts();
    for expected in ["Edit", "Deletion", "QSO form", "Band: 20m → 40m"] {
        assert!(
            texts.iter().any(|t| t.contains(expected)),
            "{expected}: {texts:?}"
        );
    }
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());

    app.log_view.history.window.call = "sp6".to_string();
    let texts = shown(&ctx, &mut app).label_texts();
    assert!(!texts.iter().any(|t| t.contains("DL1XYZ")), "{texts:?}");
    let restore = |app: &mut SpLogApp| {
        let names = shown(&ctx, app).names_with_role(Role::Button);
        let label = text(key::HISTORY_RESTORE_BEFORE);
        let deleted = format!("{label}: {}", text(key::HISTORY_OP_DELETED));
        names.into_iter().find(|n| n.starts_with(&deleted)).unwrap()
    };
    let button = restore(&mut app);
    click(&ctx, &mut app, &button);
    assert_eq!(stored(&app, id).unwrap().band, "40m");
    assert_equal_to_a_rebuild(&mut app);
    app.log_view.history.window.is_open = false;
    press(&ctx, &mut app, Key::Z, Modifiers::COMMAND);
    assert_eq!(stored(&app, id), None, "the restore was undone");

    app.log_view
        .history
        .window
        .open(Some((id, "SP6ABC".to_string())));
    let texts = shown(&ctx, &mut app).label_texts();
    assert!(
        texts.contains(&"QSO history: SP6ABC".to_string()),
        "{texts:?}"
    );
    press(&ctx, &mut app, Key::Escape, Modifiers::NONE);
    assert!(!app.log_view.history.window.is_open);
}

/// Każdy dziennik ma własne cofanie, a zmiana dziennika go nie kasuje.
#[test]
fn v160_2b_every_log_has_its_own_undo() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id) = log_with_two(dir.path());
    let home = app.active_journal.clone();
    edit(&mut app, id, |qso| qso.comment = Some("5W".to_string()));
    let other = Journal {
        id: "DX".to_string(),
        name: "DX".to_string(),
        ..Default::default()
    };
    let db = app.services.log_db.clone();
    db.lock().unwrap().create_journal(&other).unwrap();
    app.switch_active_journal(other);
    settle(&mut app);
    assert!(app.log_view.history.undo_hint().is_none());
    app.perform_undo();
    assert_eq!(stored(&app, id).unwrap().comment.as_deref(), Some("5W"));
    app.switch_active_journal(home);
    settle(&mut app);
    assert!(app.log_view.history.undo_hint().is_some());
    app.perform_undo();
    assert_eq!(stored(&app, id).unwrap().comment, None);
}

/// Działanie, którego nie da się cofnąć, mówi dlaczego i odsłania wcześniejsze.
#[test]
fn v160_2b_a_refused_undo_explains_itself_and_unblocks_the_stack() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id) = log_with_two(dir.path());
    let other = app
        .journal_rows()
        .iter()
        .find_map(|q| q.id.filter(|q| *q != id));
    edit(&mut app, other.unwrap(), |qso| {
        qso.comment = Some("QRP".to_string());
    });
    let original = stored(&app, id).unwrap();
    app.delete_qso_by_id(id);
    {
        let db = app.services.log_db.lock().unwrap();
        db.with_origin(ChangeOrigin::Import, |db| db.insert_qso(&original))
            .unwrap();
    }
    app.perform_undo();
    let toast = app
        .gui
        .chrome
        .toasts
        .visible()
        .last()
        .unwrap()
        .message
        .clone();
    assert!(
        toast.contains("SP6ABC") && toast.contains(text(key::HISTORY_SKIPPED)),
        "{toast}"
    );
    let hint = app.log_view.history.undo_hint().unwrap();
    assert!(action_text(hint, EN).starts_with("edit of DL1XYZ"));
    app.perform_undo();
    assert_eq!(stored(&app, other.unwrap()).unwrap().comment, None);
}

/// Pytanie przed dużym usunięciem uprzedza, że po zamknięciu programu nie da się go cofnąć.
#[test]
fn v160_2b_a_large_delete_warns_before_it_happens() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = log_with_two(dir.path());
    let body = |app: &mut SpLogApp, count: usize| {
        app.log_view.selected_qso_ids = (1..).take(count).collect();
        app.log_view.confirm_bulk_delete = true;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut tree = None;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                crate::gui::logbook_table::render_logbook_body(app, ui);
            });
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        A11yTree::from_update(&tree.unwrap()).label_texts()
    };
    let limit = BATCH_DELTA_LIMIT;
    for (count, warned) in [(limit, false), (limit + 1, true)] {
        let warning = Msg::new(key::LOG_CONFIRM_LARGE_DELETE_BODY)
            .arg("count", count)
            .arg("limit", limit)
            .text(EN);
        let texts = body(&mut app, count);
        assert_eq!(texts.contains(&warning), warned, "{count}: {texts:?}");
    }
}

/// Żadna droga zapisu nie zostawia w historii nieznanego pochodzenia.
#[tokio::test]
async fn v160_2b_every_write_path_names_its_origin() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = start(dir.path());
    let ingestor = app.services.ingestor.clone();
    let origins = [
        QsoOrigin::Form,
        QsoOrigin::Contest,
        QsoOrigin::WsjtX,
        QsoOrigin::Js8Call,
        QsoOrigin::LanPeer,
        QsoOrigin::RestApi,
    ];
    for (n, origin) in origins.into_iter().enumerate() {
        let mut qso = station("SP1AA", "20m", 269);
        qso.time_on = format!("12{n:02}00");
        ingestor.ingest(qso, origin).unwrap();
    }
    let lan = vec![station("SP2BB", "20m", 269)];
    assert_eq!(ingestor.import("DEFAULT", lan).await.unwrap(), 1);
    app.reload_qsos();
    settle(&mut app);
    let ids: Vec<i64> = app.journal_rows().iter().filter_map(|q| q.id).collect();
    edit(&mut app, ids[0], |qso| qso.comment = Some("5W".to_string()));
    app.delete_qso_by_id(ids[1]);
    app.perform_undo();
    app.perform_redo();
    let db = app.services.log_db.lock().unwrap();
    let marked = db.mark_lotw_confirmed("SP2BB", "20m", "CW", "20261224", "20261225");
    assert_eq!(marked.unwrap(), 1);
    let rows = db.history_rows(0).unwrap();
    let mut names: Vec<&str> = Vec::new();
    for row in &rows {
        let origin = ChangeOrigin::parse(&row.6);
        assert_ne!(origin, ChangeOrigin::Unknown, "{row:?}");
        names.push(row.6.split(':').next().unwrap());
    }
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 10, "{names:?}");
}

/// Przywracanie wersji nie rusza potwierdzeń, więc przy zmianie samych potwierdzeń nie ma
/// przycisków, które nic by nie zrobiły.
#[test]
fn v160_7b_a_confirmation_change_offers_no_version_to_restore() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, id) = log_with_two(dir.path());
    write_as(&app, ChangeOrigin::Confirmation, id, |qso| {
        qso.lotw_qsl_rcvd = "Y".to_string();
    });
    app.reload_qsos();
    settle(&mut app);
    app.log_view
        .history
        .window
        .open(Some((id, "SP6ABC".to_string())));
    let tree = shown(&ctx, &mut app);
    let names = tree.names_with_role(Role::Button);
    let before = text(key::HISTORY_RESTORE_BEFORE);
    let offered: Vec<_> = names
        .iter()
        .filter(|name| name.starts_with(before))
        .collect();
    assert_eq!(offered, Vec::<&String>::new());
}

/// `RD-2-MED-01`: dodane pole ADIF nie rusza wpisanej, jeszcze niezapisanej częstotliwości.
#[test]
fn v160_7c_an_added_field_keeps_what_is_typed() {
    use crate::gui::state::log_view::EditingText;
    let mut qso = QsoRecord::new("SP1AAA", "20m", "CW");
    qso.freq = Some(14.025);
    let mut texts = EditingText::of(&qso);
    (texts.frequency, texts.cq_zone) = ("14.075".into(), "14".into());
    for (name, value, frequency) in [("NAME", "Jan", "14.075"), ("FREQ", "14.030", "14.03")] {
        let before = EditingText::of(&qso);
        crate::core::special_fields::add_field(&mut qso, name, value).unwrap();
        texts.refresh(&before, EditingText::of(&qso));
        let typed: f64 = texts.frequency.parse().unwrap();
        assert_eq!(typed, frequency.parse::<f64>().unwrap(), "{name}");
        assert_eq!(texts.cq_zone, "14", "{name}");
    }
}
