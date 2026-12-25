// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! WWFF w całym programie (`v1.6.0` `3A`): lista spotów, formularz, zapis QSO, alerty, dyplom.

use super::spot_alerts::{heard, history, node, now, only_rule, send};
use super::spot_status::status_app;
use super::*;
use crate::cluster::award_spots::{AwardProgram, AwardSpotError};
use crate::cluster::spot_awards::SpotAwards;
use crate::cluster::telnet::DxSpot;
use crate::cluster::wwff::Agenda;
use crate::core::feed::FeedError;
use crate::core::i18n::{Language, key, tr};
use crate::core::spot_alert::AlertConditions;

fn activation(call: &str, khz: f64, program: AwardProgram, reference: &str) -> DxSpot {
    let mut spot = heard(call, khz, &format!("{} {reference} CW", program.label()));
    spot.awards = SpotAwards::one(program, reference, spot.received_at);
    spot.origin = crate::cluster::aggregator::SpotOrigin::new(program.source());
    spot
}

fn names(app: &mut SpLogApp) -> Vec<Vec<(String, bool)>> {
    app.refresh_spot_refs();
    let rows = app.cluster.awards.refs.list.iter();
    rows.map(|row| {
        let refs = row.iter();
        refs.map(|(award, new)| (award.reference.clone(), *new))
            .collect()
    })
    .collect()
}

/// Stacja jednocześnie w POTA, WWFF i (w uwagach) SOTA: niezależnie od kolejności zgłoszeń
/// klik wpisuje wszystkie trzy referencje, zapis ma je w polach ADIF, a własna referencja WWFF
/// zostaje bez zmian.
#[test]
fn v160_3a_all_programmes_of_a_station_reach_the_saved_qso() {
    let pota = activation("K0TST", 14_062.0, AwardProgram::Pota, "US-0001");
    let mut wwff = activation("K0TST", 14_062.0, AwardProgram::Wwff, "KFF-0001");
    wwff.comment = "WWFF KFF-0001 CW also SOTA W7O/CN-001".to_string();
    for order in [[&pota, &wwff], [&wwff, &pota]] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = status_app(dir.path());
        let node = node(&mut app);
        for spot in order {
            send(&mut app, &node, std::slice::from_ref(spot));
        }
        assert_eq!(app.cluster.spots.len(), 1);
        let mut spot = app.cluster.spots[0].clone();
        assert!(spot.awards.iter().count() == 2, "{:?}", spot.awards);
        spot.comment.clone_from(&wwff.comment);
        app.entry.callsign = "K0TST".to_string();
        app.on_callsign_changed();
        app.apply_spot_award_refs(&spot);
        let qso = app.draft_qso_from_entry();
        assert_eq!(qso.pota_ref.as_deref(), Some("US-0001"));
        assert_eq!(qso.sota_ref.as_deref(), Some("W7O/CN-001"));
        assert_eq!(qso.wwff_ref.as_deref(), Some("KFF-0001"));
        assert_eq!(qso.my_wwff_ref, None);
        let adif = crate::core::adif::export_adif(&[qso], "", "");
        assert!(adif.contains("<WWFF_REF:8>KFF-0001"), "{adif}");
        assert!(!adif.contains("MY_WWFF_REF"), "{adif}");

        // Inny znak: referencje spotu znikają razem z poprzednią stacją.
        app.entry.callsign = "DL0TST".to_string();
        app.on_callsign_changed();
        assert_eq!(app.entry.wwff, "");
        assert_eq!(app.entry.lookup.new_references, []);
    }
}

/// „Nowa” jest tylko referencja, której nie ma w dzienniku, i dopiero po wczytaniu dyplomów.
#[test]
fn v160_3a_a_new_reference_is_marked_until_it_is_worked() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    let known = activation("DL0TST", 14_044.0, AwardProgram::Wwff, "DLFF-0001");
    send(&mut app, &node, std::slice::from_ref(&known));
    let row = |new| vec![vec![("DLFF-0001".to_string(), new)]];
    assert_eq!(names(&mut app), row(true));
    let line = &app.reference_lines(&known)[0];
    assert_eq!(line, "WWFF DLFF-0001: new for the award");

    app.log.pending_steps |= crate::core::log_index::loader::steps::AWARDS;
    assert_eq!(names(&mut app), row(false), "the log is still loading");
    app.log.pending_steps = 0;
    assert_eq!(names(&mut app), row(true));

    let mut qso = QsoRecord::new("DL0TST", "20m", "CW");
    qso.qso_date = "20260102".to_string();
    qso.time_on = "120000".to_string();
    qso.wwff_ref = Some("DLFF-0001".to_string());
    qso.journal_id = Some(app.active_journal.id.clone());
    app.services
        .db
        .write_blocking(move |db| db.insert_qso(&qso))
        .unwrap();
    app.rebuild_awards_full();
    assert!(app.settle_log(SETTLE));
    assert_eq!(names(&mut app), row(false));
    assert_eq!(app.reference_lines(&known), ["WWFF DLFF-0001"]);
    app.entry.callsign = "DL0TST".to_string();
    app.on_callsign_changed();
    app.apply_spot_award_refs(&known);
    assert_eq!(app.entry.lookup.new_references, []);
}

/// Klatka nie czyta komentarzy: bierze gotową listę, dopóki nie zmienią się spoty ani dziennik.
#[test]
fn v160_3a_a_frame_does_not_parse_the_comments_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    let spot = activation("DL0TST", 14_044.0, AwardProgram::Wwff, "DLFF-0001");
    send(&mut app, &node, &[spot]);
    let ctx = egui::Context::default();
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| {
        crate::gui::cluster_panel::render_cluster_body(app, ui);
    };
    s17g_warm_up(&ctx, &mut app, &mut draw);
    app.cluster.awards.refs.list[0][0].0.reference = "FROM-CACHE".to_string();
    let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut draw);
    assert_eq!(s17g_text_rects(&shapes, "🌿 FROM-CACHE ✨").len(), 1);
}

/// Reguła „aktywacja WWFF” reaguje na spot WWFF, a nie na sam park POTA; zapowiedź nie jest
/// spotem.
#[test]
fn v160_3a_a_wwff_rule_alerts_only_for_wwff_spots() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let when = AlertConditions {
        awards: vec![AwardProgram::Wwff],
        ..AlertConditions::default()
    };
    only_rule(&mut app, when);
    let node = node(&mut app);
    let agenda = Agenda {
        call: "SP0AAA/P".to_string(),
        reference: "SPFF-0001".to_string(),
        start: now() - 60,
        end: now() + 3600,
        bands: vec!["20m".to_string()],
        modes: Vec::new(),
        remarks: String::new(),
    };
    app.cluster.awards.agendas = std::sync::Arc::new(vec![agenda]);
    let pota = activation("K0TST", 14_062.0, AwardProgram::Pota, "US-0001");
    let wwff = activation("DL0TST", 14_044.0, AwardProgram::Wwff, "DLFF-0001");
    send(&mut app, &node, &[pota, wwff]);
    assert_eq!(
        history(&app),
        [("DL0TST".to_string(), vec!["Mine".to_string()])]
    );
    assert_eq!(app.cluster.spots.len(), 2, "an agenda is not a spot");
}

/// Położenie obszaru podane przez serwis zostaje; spot bez położenia dostaje środek kraju.
#[test]
fn v160_3a_the_place_given_by_wwff_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let node = node(&mut app);
    let mut exact = activation("DL0TST", 14_044.0, AwardProgram::Wwff, "DLFF-0001");
    exact.coords = Some([53.5, 9.25]);
    send(&mut app, &node, &[exact]);
    assert_eq!(app.cluster.spots[0].coords, Some([53.5, 9.25]));
}

/// Bez katalogu danych nic nie rusza, a w ustawieniach jest jeden przełącznik WWFF; błąd
/// każdej usługi jest osobno.
#[test]
fn v160_3a_wwff_settings_are_named_and_show_every_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.config.cluster_spots.wwff_spots = true;
    app.poll_cluster_events();
    assert!(app.cluster.awards.poller.is_none(), "no network in tests");
    let errors = [
        (
            AwardProgram::Pota,
            AwardSpotError::Feed(FeedError::Status(503)),
        ),
        (AwardProgram::Wwff, AwardSpotError::Feed(FeedError::Format)),
    ];
    for lang in Language::ALL {
        let ctx = egui::Context::default();
        let shapes = s17g_frame(&ctx, &mut app, Vec::new(), &mut |a, ui| {
            let spots = &mut a.config.cluster_spots;
            let keys = &a.gui.shortcuts.registry;
            crate::gui::cluster_panel::render_spot_settings(ui, false, spots, &errors, keys, lang);
        });
        assert_eq!(
            s17g_text_rects(&shapes, tr(key::CLUSTER_AWARD_WWFF, lang)).len(),
            1,
            "{lang:?}"
        );
        for (program, error) in &errors {
            let text = crate::core::i18n::Msg::new(key::CLUSTER_AWARD_FAILED)
                .arg("service", program.label())
                .arg("err", error.msg().text(lang))
                .text(lang);
            assert_eq!(s17g_text_rects(&shapes, &text).len(), 1, "{lang:?} {text}");
        }
    }
}
