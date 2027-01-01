// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;
use crate::core::confirm_sync::RemoteConfirmation;
use crate::core::qso::QsoRecord;
use crate::gui::a11y::audit::A11yTree;
use crate::gui::app::tests::seeded_file_app;
use crate::gui::state::SyncTab;

fn app(dir: &std::path::Path) -> SpLogApp {
    let mut app = seeded_file_app(dir, &[("DEFAULT", 0)]);
    app.gui.appearance.language = Language::En;
    app.start_confirmations(dir);
    app.online.show_online_sync_window = true;
    app.online.active_tab = SyncTab::Clublog;
    app
}

fn add(app: &SpLogApp, call: &str, card: &str) -> i64 {
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = "20261201".into();
    qso.time_on = "1200".into();
    qso.qsl_sent = card.into();
    qso.journal_id = Some(app.active_journal.id.clone());
    let added = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&qso));
    added.unwrap()
}

fn card_of(app: &SpLogApp, id: i64) -> String {
    let found = app
        .services
        .db
        .read_blocking(move |db| db.get_qso_by_id(id));
    found.unwrap().unwrap().qsl_sent
}

fn request(call: &str, qso_id: Option<i64>, card: &str) -> CardRequest {
    CardRequest {
        asked: RemoteConfirmation {
            callsign: call.into(),
            band: "20m".into(),
            mode: "CW".into(),
            qso_date: "20261201".into(),
            time_on: Some("1200".into()),
            ..RemoteConfirmation::default()
        },
        qso_id,
        card: qso_id.map(|_| card.to_string()),
    }
}

fn frame(app: &mut SpLogApp) -> String {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 1400.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        crate::gui::online_sync::render_online_sync_window(app, ui.ctx());
    });
    output.textures_delta.clear();
    let tree = A11yTree::from_update(&output.platform_output.accesskit_update.unwrap());
    let mut words = tree.label_texts();
    words.extend(tree.names_with_role(egui::accesskit::Role::Button));
    words.join("\n")
}

/// Nowe ustawienia zaczynają od tokenu, a stare dane działają dalej i nic ich nie kasuje.
#[test]
fn v160_4b_the_clublog_tab_starts_with_the_token_and_keeps_the_old_way() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let text = frame(&mut app);
    assert!(text.contains("Create a new API token"), "{text}");
    assert!(!text.contains("it still works"));
    let file = tr(key::CLUBLOG_FILE_BTN, Language::En);
    assert!(!text.contains(file), "a file needs the token");

    app.config.clublog_email = "test@example.invalid".into();
    app.config.clublog_password = "TEST_SECRET_DO_NOT_USE".into();
    app.config.clublog_api_key = "TEST_SECRET_DO_NOT_USE".into();
    let text = frame(&mut app);
    assert!(text.contains("it still works"), "{text}");
    assert!(!text.contains("TEST_SECRET"));

    app.config.clublog_token = "cl_TEST_SECRET_DO_NOT_USE".into();
    app.config.clublog_callsign = "SP6INA".into();
    app.config.clublog_account_callsign = "SP6INA".into();
    let text = frame(&mut app);
    assert!(text.contains(file), "{text}");
    assert!(text.contains("is not a confirmation"), "{text}");
    assert!(!text.contains("it still works"));
    assert!(!text.contains("TEST_SECRET"));
    assert_eq!(app.config.clublog_password, "TEST_SECRET_DO_NOT_USE");
}

/// Bez tokenu albo znaku konta program mówi, czego brakuje, i nie zaczyna żadnej pracy.
#[test]
fn v160_4b_clublog_commands_need_the_token_and_the_account_callsign() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    app.config.clublog_token = "cl_test".into();
    app.config.clublog_callsign = "SP6INA".into();
    app.test_clublog();
    app.send_clublog_file();
    app.fetch_clublog_cards();
    app.start_confirm_fetch(ConfirmService::ClubLog, true);
    assert!(!app.online.clublog.busy.load(Ordering::SeqCst));
    app.poll_online_sync_logs();
    let missing = tr(key::CLUBLOG_MISSING, Language::En);
    let said = &app.online.online_sync_logs;
    assert_eq!(said.iter().filter(|line| line.contains(missing)).count(), 4);
}

fn whole(requests: Vec<CardRequest>) -> CardRequests {
    CardRequests {
        requests,
        partial: None,
    }
}

/// Lista urwana w połowie mówi o tym w dzienniku zdarzeń i w oknie.
#[test]
fn v160_7b_an_incomplete_list_of_card_requests_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let journal = app.active_journal.id.clone();
    let cut = CardRequests {
        requests: vec![request("K4DD", None, "")],
        partial: Some(ClubLogError::Failed("HTTP 500".into())),
    };
    app.finish_clublog_cards(journal, Ok(cut));
    let text = frame(&mut app);
    let warning = tr(key::CLUBLOG_CARDS_INCOMPLETE, Language::En);
    assert!(text.contains(warning), "{text}");
    app.poll_online_sync_logs();
    let said = app.online.online_sync_logs.join("\n");
    assert!(
        said.contains("incomplete") && said.contains("HTTP 500"),
        "{said}"
    );
}

/// Prośba o kartę zmienia dziennik dopiero po decyzji operatora, i to jednym działaniem.
#[test]
fn v160_4b_card_requests_wait_for_the_operator() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let open = add(&app, "K1AA", "N");
    let sent = add(&app, "K2BB", "Y");
    let ignored = add(&app, "K3CC", "I");
    let requests = vec![
        request("K1AA", Some(open), "N"),
        request("K1AA", Some(open), "N"),
        request("K2BB", Some(sent), "Y"),
        request("K3CC", Some(ignored), "I"),
        request("K4DD", None, ""),
    ];
    let journal = app.active_journal.id.clone();
    app.finish_clublog_cards(journal, Ok(whole(requests)));
    let text = frame(&mut app);
    for expected in [
        "K1AA  20261201 1200, 20m, CW: card not sent",
        "K2BB  20261201 1200, 20m, CW: card already sent",
        "K3CC  20261201 1200, 20m, CW: marked: do not send a card",
        "K4DD  20261201 1200, 20m, CW: there is no such QSO in the log",
        "Mark the cards to be sent (2)",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    assert_eq!(card_of(&app, open), "N");
    app.mark_clublog_cards();
    app.services.db.write_blocking(|_| Ok(())).unwrap();
    assert_eq!(card_of(&app, open), "R");
    assert_eq!(card_of(&app, sent), "Y");
    assert_eq!(card_of(&app, ignored), "I");
    let cards = app.online.clublog.cards.as_ref().unwrap();
    assert!(!cards.requests.iter().any(can_mark));

    // Lista innego dziennika niczego nie zmienia w aktywnym.
    let more = add(&app, "K5EE", "N");
    let requests = vec![request("K5EE", Some(more), "N")];
    app.finish_clublog_cards("OTHER".into(), Ok(whole(requests)));
    app.mark_clublog_cards();
    app.services.db.write_blocking(|_| Ok(())).unwrap();
    assert_eq!(card_of(&app, more), "N");
}

#[test]
fn v160_4b_the_file_result_never_hides_faults() {
    let sent = |state| {
        Ok(FileSent {
            qsos: 3,
            state,
            marked: vec![1, 2, 3],
            held: 0,
        })
    };
    let done = |faults| FileState::Finished {
        accepted: 2,
        duplicates: 1,
        faults,
    };
    let (msg, good) = file_message(&sent(done(0)));
    assert!(good && msg.text(Language::En).contains("New: 2, already there: 1"));
    let (msg, good) = file_message(&sent(done(1)));
    assert!(!good && msg.text(Language::En).contains("refused: 1"));
    let short = FileState::Finished {
        accepted: 1,
        duplicates: 1,
        faults: 0,
    };
    let (msg, good) = file_message(&sent(short));
    assert!(
        !good
            && msg
                .text(Language::En)
                .contains("counted 2 QSOs and the file had 3")
    );
    let (msg, good) = file_message(&Err(ClubLogError::Shape));
    assert!(!good && msg.text(Language::En).contains("wait for your decision"));
    let (msg, _) = file_message(&sent(FileState::Waiting));
    assert!(
        msg.text(Language::En)
            .contains("Nothing was marked as sent")
    );
}
