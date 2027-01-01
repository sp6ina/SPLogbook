// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno Multi-Op: różnice między stacjami i inne dzienniki (`v1.6.0` 7B).

use super::*;
use crate::core::database::departed::Departed;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y::audit::A11yTree;
use crate::gui::state::Difference;
use crate::sync::{HeldQso, JournalTag, ProposedChange, SyncEvent};

fn qso(call: &str) -> QsoRecord {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261228".into();
    qso.time_on = "120000".into();
    qso.freq = Some(14.025);
    qso
}

fn app_with(calls: &[&str]) -> SpLogApp {
    let mut app = crate::gui::cat_settings::gui_test_app();
    app.gui.appearance.language = Language::Pl;
    for call in calls {
        app.ingest_qso(qso(call), QsoOrigin::Form).unwrap();
    }
    app
}

fn held(call: &str) -> SyncEvent {
    let before = qso(call);
    let item = HeldQso {
        identity: before.identity(),
        why: Departed::Deleted {
            before: Box::new(before),
        },
    };
    SyncEvent::Held {
        station: "SP6INA/P".into(),
        items: vec![item],
    }
}

fn proposed(app: &SpLogApp, call: &str, after: Option<QsoRecord>) -> SyncEvent {
    let stored = app.services.db.read_blocking(LogDatabase::get_all_qsos);
    let stored = stored.unwrap();
    let mine = stored.iter().find(|qso| qso.callsign == call).unwrap();
    let change = ProposedChange {
        journal: "DEFAULT".into(),
        before: Box::new(qso(call)),
        after: after.map(Box::new),
    };
    SyncEvent::Proposed {
        station: "SP6INA/P".into(),
        items: vec![(mine.id.unwrap(), change)],
    }
}

fn receive(app: &mut SpLogApp, event: SyncEvent) {
    app.sync_ui.events_tx.send(event).unwrap();
    app.poll_sync_events();
}

fn draw(app: &mut SpLogApp, clicked: Vec<egui::Event>) -> A11yTree {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    app.gui.windows.show_multi_op_window = true;
    let mut tree = None;
    for events in [Vec::new(), Vec::new(), clicked, Vec::new()] {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 1200.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            crate::gui::multi_op_window::render_multi_op_window(app, ui.ctx());
        });
        output.textures_delta.clear();
        tree = Some(A11yTree::from_update(
            &output.platform_output.accesskit_update.unwrap(),
        ));
    }
    tree.unwrap()
}

fn click(app: &mut SpLogApp, name: &str) {
    let events = draw(app, Vec::new()).click_events(name);
    draw(app, events);
}

fn calls(app: &SpLogApp) -> Vec<String> {
    let stored = app.services.db.read_blocking(LogDatabase::get_all_qsos);
    let mut calls: Vec<String> = stored.unwrap().into_iter().map(|q| q.callsign).collect();
    calls.sort();
    calls
}

/// `D-07-HIGH-01`: okno mówi, co ma druga stacja, a pozostawione QSO nie wraca na listę.
#[test]
fn v160_7b_the_window_lists_what_was_deleted_here() {
    let mut app = app_with(&[]);
    receive(&mut app, held("DL1ABC"));
    receive(&mut app, held("DL1ABC"));
    assert_eq!(app.sync_ui.differences.len(), 1);
    let text = Msg::new(key::MULTIOP_DIFF_DELETED)
        .arg("station", "SP6INA/P")
        .arg("qso", "DL1ABC 20m CW 2026-12-28 12:00")
        .text(Language::Pl);
    let tree = draw(&mut app, Vec::new());
    assert!(
        tree.label_texts().contains(&text),
        "{:?}",
        tree.label_texts()
    );
    let status = app.gui.chrome.status_message.clone().unwrap();
    assert!(
        status.contains("SP6INA/P") && status.contains('1'),
        "{status}"
    );
    let leave = tr(key::MULTIOP_DIFF_LEAVE, Language::Pl);
    click(&mut app, &format!("{leave}: {text}"));
    assert_eq!(app.sync_ui.differences.len(), 0);
    receive(&mut app, held("DL1ABC"));
    assert_eq!(app.sync_ui.differences.len(), 0, "the decision stands");
}

/// Usunięcie i poprawka innej stacji zmieniają dziennik dopiero po zgodzie i dają się cofnąć.
#[test]
fn v160_7b_a_proposal_changes_the_log_only_when_accepted() {
    let mut app = app_with(&["DL1ABC", "DL2ABC"]);
    let deletion = proposed(&app, "DL1ABC", None);
    receive(&mut app, deletion);
    let mut after = qso("DL2ABC");
    after.callsign = "DL2ABD".into();
    let change = proposed(&app, "DL2ABC", Some(after));
    receive(&mut app, change);
    assert_eq!(calls(&app), ["DL1ABC", "DL2ABC"]);
    let tree = draw(&mut app, Vec::new());
    assert!(
        tree.label_texts()
            .iter()
            .any(|text| text.contains("DL2ABC → DL2ABD")),
        "{:?}",
        tree.label_texts()
    );
    app.accept_difference(1);
    assert_eq!(calls(&app), ["DL1ABC", "DL2ABD"]);
    app.accept_difference(0);
    assert_eq!(calls(&app), ["DL2ABD"]);
    assert_eq!(app.sync_ui.differences.len(), 0);
    app.perform_undo();
    app.perform_undo();
    assert_eq!(calls(&app), ["DL1ABC", "DL2ABC"]);
}

/// Propozycja dla QSO, które operator zdążył zmienić, niczego nie nadpisuje.
#[test]
fn v160_7b_a_late_proposal_does_not_touch_a_changed_contact() {
    let mut app = app_with(&["DL1ABC"]);
    let deletion = proposed(&app, "DL1ABC", None);
    receive(&mut app, deletion);
    app.services
        .db
        .write_blocking(|db| {
            let mut mine = db.get_all_qsos()?.remove(0);
            mine.callsign = "DL1ABD".into();
            db.update_qso(mine.id.unwrap(), &mine)
        })
        .unwrap();
    app.accept_difference(0);
    assert_eq!(calls(&app), ["DL1ABD"]);
    let status = app.gui.chrome.status_message.clone().unwrap();
    assert_eq!(status, tr(key::MULTIOP_DIFF_GONE, Language::Pl));
}

/// `D-07-HIGH-02`: obie nazwy dzienników i przycisk decyzji. Zmiana dziennika zaczyna od nowa.
#[test]
fn v160_7b_the_window_names_both_journals() {
    let mut app = app_with(&[]);
    let tag = |id: &str, name: &str| JournalTag {
        id: id.into(),
        name: name.into(),
    };
    let other = || SyncEvent::OtherJournal {
        station: "SP6INA/P".into(),
        theirs: tag("CONTEST", "Zawody"),
        ours: tag("DEFAULT", "Main"),
    };
    receive(&mut app, other());
    receive(&mut app, other());
    assert_eq!(app.sync_ui.other_journals.len(), 1);
    let ours = app.active_journal.shown_name(Language::Pl).to_string();
    let tree = draw(&mut app, Vec::new());
    let shown = tree.label_texts().join("\n");
    assert!(shown.contains("Zawody") && shown.contains(&ours), "{shown}");
    let join = Msg::new(key::MULTIOP_JOURNALS_JOIN)
        .arg("ours", &ours)
        .text(Language::Pl);
    click(&mut app, &join);
    assert_eq!(app.sync_ui.other_journals.len(), 0);

    receive(&mut app, other());
    receive(&mut app, held("DL1ABC"));
    app.sync_ui.change_journal(tag("CONTEST", "Zawody"));
    assert_eq!(app.sync_ui.other_journals.len(), 0);
    assert_eq!(app.sync_ui.differences, Vec::new());
}

/// `D-07-MED-06`: nieudany zapis QSO z sieci widać w oknie i w pasku stanu.
#[test]
fn v160_7b_a_failed_lan_save_is_shown() {
    let mut app = app_with(&[]);
    app.services
        .db
        .write_blocking(|db| {
            let tx = db.write_tx()?;
            tx.execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON qso_records \
                 BEGIN SELECT RAISE(ABORT, 'test'); END",
            )?;
            tx.commit()
        })
        .unwrap();
    receive(&mut app, SyncEvent::IncomingQso(Box::new(qso("DL1ABC"))));
    let status = app.gui.chrome.status_message.clone().unwrap_or_default();
    assert!(status.contains("DL1ABC"), "{status}");
    assert!(app.sync_ui.log.contains(&status));
    receive(
        &mut app,
        SyncEvent::CatchUpDoubts {
            similar: 2,
            rejected: 1,
        },
    );
    assert_eq!(app.sync_ui.log.len(), 3);
}

/// Własna edycja wychodzi jako propozycja, a samo potwierdzenie nie.
#[test]
fn v160_7b_only_a_correction_is_proposed() {
    let mut confirmed = qso("DL1ABC");
    confirmed.lotw_qsl_rcvd = "Y".into();
    assert_eq!(crate::sync::proposed_fields(&qso("DL1ABC"), &confirmed), []);
    let mut row = qso("DL1ABC");
    row.comment = Some("x".into());
    let fields = crate::sync::proposed_fields(&qso("DL1ABC"), &row);
    assert_eq!(fields.len(), 1);
    let what = Difference::Proposed {
        id: 1,
        change: ProposedChange {
            journal: "DEFAULT".into(),
            before: Box::new(qso("DL1ABC")),
            after: Some(Box::new(row)),
        },
    };
    let mut ui = crate::gui::SyncUiState::new();
    assert_eq!(
        ui.add_differences("DEFAULT", "A", vec![what.clone(), what]),
        1
    );
}

/// `RD-3-LOW-01`: stacja wróciła do wspólnego dziennika, więc ostrzeżenie znika.
/// `RG-3-LOW-03`: „Zostaw” dotyczy tylko dziennika, w którym operator tak zdecydował.
#[test]
fn v160_7c_the_list_follows_the_journal() {
    let mut ui = crate::gui::SyncUiState::new();
    let other = JournalTag {
        id: "CONTEST".into(),
        name: "Zawody".into(),
    };
    ui.other_journals.push(("A".into(), other));
    ui.same_journal("B");
    assert_eq!(ui.other_journals.len(), 1);
    ui.same_journal("A");
    assert_eq!(ui.other_journals.len(), 0);

    let held = || {
        vec![Difference::Held(HeldQso {
            identity: qso("DL1ABC").identity(),
            why: Departed::Unknown,
        })]
    };
    assert_eq!(ui.add_differences("DEFAULT", "A", held()), 1);
    ui.leave("DEFAULT", &[0]);
    assert_eq!(ui.add_differences("DEFAULT", "A", held()), 0);
    assert_eq!(ui.add_differences("CONTEST", "A", held()), 1);
}

/// `RD-6-MED-01`: cofnięte usunięcie odwołuje pytanie o nie.
#[test]
fn v160_7c_a_withdrawn_deletion_is_not_asked_about() {
    let mut ui = crate::gui::SyncUiState::new();
    let deleted = Difference::Proposed {
        id: 1,
        change: ProposedChange {
            journal: "DEFAULT".into(),
            before: Box::new(qso("DL1ABC")),
            after: None,
        },
    };
    ui.add_differences("DEFAULT", "A", vec![deleted]);
    ui.withdraw_deletions(&[qso("DL2ABC").identity()]);
    assert_eq!(ui.differences.len(), 1);
    ui.withdraw_deletions(&[qso("DL1ABC").identity()]);
    assert_eq!(ui.differences.len(), 0);
}

/// `RG-3-LOW-03`: lista różnic ma granicę, a po decyzji o nich jest miejsce na następne.
#[test]
fn v160_7c_the_list_of_differences_has_a_limit() {
    let held = |from: usize| {
        let calls = (from..from + 9_000).map(|n| qso(&format!("DL{n}ABC")).identity());
        let item = |identity| HeldQso {
            identity,
            why: Departed::Unknown,
        };
        calls
            .map(|identity| Difference::Held(item(identity)))
            .collect::<Vec<_>>()
    };
    let mut ui = crate::gui::SyncUiState::new();
    assert_eq!(ui.add_differences("DEFAULT", "A", held(0)), 9_000);
    assert_eq!(ui.add_differences("DEFAULT", "A", held(9_000)), 1_000);
    let all: Vec<usize> = (0..ui.differences.len()).collect();
    ui.leave("DEFAULT", &all);
    assert_eq!(ui.add_differences("DEFAULT", "A", held(9_000)), 8_000);
}
