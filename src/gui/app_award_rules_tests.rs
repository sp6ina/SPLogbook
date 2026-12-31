// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Testy okna dyplomów i statystyk QSL (`v1.6.0`, bramka 7B).

use super::*;
use crate::core::i18n::{Language, key, tr};

fn qso(call: &str, dxcc: u32, continent: &str) -> QsoRecord {
    let mut q = QsoRecord::new(call, "20m", "CW");
    q.qso_date = "20260105".to_string();
    q.time_on = "120000".to_string();
    q.journal_id = Some("DEFAULT".to_string());
    q.dxcc = Some(dxcc);
    q.continent = Some(continent.to_string());
    q
}

fn app_with(rows: Vec<QsoRecord>) -> SpLogApp {
    let mut app = qso_form_test_app();
    app.gui.appearance.language = Language::En;
    app.services
        .db
        .write_blocking(move |db| db.batch_insert_qsos(&rows).map(|_| ()))
        .unwrap();
    assert!(app.settle_log(SETTLE));
    app
}

/// `U1`: WAC ma sześć kontynentów, a Antarktyda jest tylko informacją z prawdziwym stanem.
#[test]
fn v160_7b_wac_has_six_continents_and_antarctica_is_only_information() {
    let mut polar = qso("RI1ANC", 13, "AN");
    polar.lotw_qsl_rcvd = "Y".to_string();
    let mut app = app_with(vec![qso("DL1ABC", 230, "EU"), polar]);
    app.gui.windows.awards_matrix_tab = 3;
    let texts = v150_awards_texts_until(&mut app, tr(key::AWARDS_WAC_TITLE, Language::En));
    assert!(texts.contains("/ 6"), "{texts}");
    assert!(!texts.contains("/ 7"), "{texts}");
    let (counted, info) = texts
        .split_once(tr(key::AWARDS_WAC_ANTARCTICA, Language::En))
        .unwrap();
    let rows = |text: &str, code: &str| text.lines().filter(|line| *line == code).count();
    for code in crate::core::awards::CONTINENTS {
        assert_eq!((rows(counted, code), rows(info, code)), (1, 0), "{code}");
    }
    assert_eq!((rows(counted, "AN"), rows(info, "AN")), (0, 1));
    assert!(
        info.contains(tr(key::AWARDS_BADGE_CONFIRMED, Language::En)),
        "{info}"
    );
}

/// `D-05-MED-14`: nazwa kilku gmin daje listę, a nie pierwszą z brzegu.
#[test]
fn v160_7b_a_name_shared_by_communes_is_chosen_by_the_operator() {
    let mut app = app_with(Vec::new());
    app.gui.appearance.language = Language::En;
    app.entry.callsign = "SP6ABC".to_string();
    let shared = crate::core::pga::find_by_code("BE02").unwrap().name;
    app.entry.qth = shared.to_string();
    let ctx = egui::Context::default();
    let mut texts = String::new();
    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::gui::qso_entry::render_qso_entry_body(&mut app, ui);
        });
        out.textures_delta.clear();
        texts = v141_frame_texts(&out.shapes);
    }
    assert_eq!(app.entry.pga, "", "nothing is guessed");
    let found = crate::core::pga::search_pga(shared).len();
    let title = Msg::new(key::QSO_PGA_CHOOSE)
        .arg("count", found)
        .text(Language::En);
    assert!(texts.contains(&title), "{texts}");
}

/// `D-13-MED-02`: „niepotwierdzone” to QSO bez żadnego potwierdzenia, tak jak lista po
/// kliknięciu.
#[test]
fn v160_7b_unconfirmed_qsos_agree_with_the_list_behind_the_number() {
    // Każdy serwis potwierdza inne QSO, a jedno potwierdza dwa: dawny wzór dawał tu 3.
    let mut both = qso("DL1ABC", 230, "EU");
    both.qsl_rcvd = "Y".to_string();
    both.lotw_qsl_rcvd = "Y".to_string();
    let mut card = qso("DL4ABC", 230, "EU");
    card.eqsl_qsl_rcvd = "Y".to_string();
    let app = app_with(vec![
        both,
        card,
        qso("DL2ABC", 230, "EU"),
        qso("DL3ABC", 230, "EU"),
    ]);
    let qsl = app
        .services
        .db
        .read_blocking(|db| db.stats_qsl_summary_for_journal("DEFAULT"));
    assert_eq!(qsl.unwrap(), (4, 1, 1, 1, 2));
}
