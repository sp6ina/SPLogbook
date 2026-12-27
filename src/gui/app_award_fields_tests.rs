// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Referencje obu stron w formularzu i w oknie edycji QSO (`v1.6.0` #2, `2C`).

use super::change_history::{log_with_two, settle, stored, write_as};
use super::spot_status::status_app;
use super::*;
use crate::cluster::award_spots::AwardProgram;
use crate::cluster::spot_awards::SpotAwards;
use crate::core::database::ChangeOrigin;
use crate::core::i18n::{Key, Language, key, tr};
use crate::gui::a11y::audit::A11yTree;

pub(super) const FORM: V150View = |a, ui| crate::gui::qso_entry::render_qso_entry_body(a, ui);
const EDIT: V150View = |a, ui| crate::gui::logbook_table::render_edit_qso_dialog(a, ui.ctx());

/// Pola referencji formularza: identyfikator i nazwa.
const FIELDS: [(&str, Key); 6] = [
    ("qso_entry_pota", key::QSO_POTA),
    ("qso_entry_wwff", key::QSO_WWFF),
    ("qso_entry_sota", key::QSO_SOTA),
    ("qso_entry_my_pota", key::QSO_MY_POTA),
    ("qso_entry_my_wwff", key::QSO_MY_WWFF),
    ("qso_entry_my_sota", key::QSO_MY_SOTA),
];

pub(super) fn value(tree: &A11yTree, id: &str) -> Option<String> {
    let node = tree.node(egui::Id::new(id))?;
    Some(node.value().unwrap_or_default().to_string())
}

/// QSO z tą stacją zapisane w bazie.
pub(super) fn saved(app: &SpLogApp, call: &str) -> QsoRecord {
    let db = app.services.log_db.lock().unwrap();
    let all = db.get_all_qsos_for_journal_with_extras(&app.active_journal.id);
    let mut all = all.unwrap().into_iter();
    all.rfind(|qso| qso.callsign == call).unwrap()
}

/// Wpisuje tekst w pole formularza i zwraca drzewo z następnej klatki.
pub(super) fn type_into(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    view: V150View,
    id: &str,
    text: &str,
) -> A11yTree {
    v150_a11y_tree(ctx, app, Vec::new(), view);
    ctx.memory_mut(|m| m.request_focus(egui::Id::new(id)));
    v150_a11y_tree(ctx, app, vec![egui::Event::Text(text.to_string())], view);
    v150_a11y_tree(ctx, app, Vec::new(), view)
}

/// Ustalenia A i D: każda strona ma swoje pole POTA, WWFF i SOTA, a wartości trafiają do
/// właściwych pól QSO. Po zapisie zostają tylko własne.
#[test]
fn v160_2c_the_form_has_the_references_of_both_sides() {
    let mut app = qso_form_test_app();
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), FORM);
        for (id, name) in FIELDS {
            assert_eq!(tree.name(egui::Id::new(id)), tr(name, lang), "{lang:?}");
        }
    }
    let ctx = egui::Context::default();
    let typed = [
        ("qso_entry_pota", "us-0001"),
        ("qso_entry_wwff", "kff-0001"),
        ("qso_entry_sota", "w7o/cn-001"),
        ("qso_entry_my_pota", "sp-0002"),
        ("qso_entry_my_wwff", "spff-0002"),
        ("qso_entry_my_sota", "sp/bz-002"),
    ];
    for (id, text) in typed {
        let tree = type_into(&ctx, &mut app, FORM, id, text);
        assert_eq!(value(&tree, id), Some(text.to_uppercase()));
    }
    let qso = app.draft_qso_from_entry();
    let refs = [
        qso.pota_ref,
        qso.wwff_ref,
        qso.sota_ref,
        qso.my_pota_ref,
        qso.my_wwff_ref,
        qso.my_sota_ref,
    ];
    for ((_, text), saved) in typed.iter().zip(refs) {
        assert_eq!(saved, Some(text.to_uppercase()));
    }
    app.clear_qso_form();
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), FORM);
    for (index, (id, text)) in typed.iter().enumerate() {
        let left = if index < 3 {
            String::new()
        } else {
            text.to_uppercase()
        };
        assert_eq!(value(&tree, id), Some(left), "{id}");
    }
}

/// Ustalenie B: park ze spotu widać w polu, operator może go poprawić, a zmiana znaku usuwa
/// tylko wartość wpisaną przez program.
#[test]
fn v160_2c_the_park_of_a_spot_is_shown_and_can_be_corrected() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let mut spot = s9_spot("K0TST", 14_062.0, "CW");
    spot.awards = SpotAwards::one(AwardProgram::Pota, "US-0001", 0);
    let click = |app: &mut SpLogApp| {
        app.entry.callsign = "K0TST".to_string();
        app.on_callsign_changed();
        app.apply_spot_award_refs(&spot);
    };
    let other = |app: &mut SpLogApp| {
        app.entry.callsign = "DL0TST".to_string();
        app.on_callsign_changed();
    };
    let ctx = egui::Context::default();
    click(&mut app);
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), FORM);
    assert_eq!(value(&tree, "qso_entry_pota").as_deref(), Some("US-0001"));
    other(&mut app);
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), FORM);
    assert_eq!(value(&tree, "qso_entry_pota").as_deref(), Some(""));

    click(&mut app);
    let tree = type_into(&ctx, &mut app, FORM, "qso_entry_pota", ",US-0002");
    assert_eq!(
        value(&tree, "qso_entry_pota").as_deref(),
        Some("US-0001,US-0002")
    );
    other(&mut app);
    assert_eq!(app.entry.pota, "US-0001,US-0002", "typed by the operator");
}

/// Ustalenie C: okno edycji ma referencje obu stron, a zapis idzie zwykłą drogą edycji.
#[test]
fn v160_2c_the_edit_window_has_the_references_of_both_sides() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id) = log_with_two(dir.path());
    write_as(&app, ChangeOrigin::Edit, id, |qso| {
        qso.pota_ref = Some("US-0001".to_string());
        qso.my_wwff_ref = Some("SPFF-0001".to_string());
    });
    app.reload_qsos();
    settle(&mut app);
    app.open_qso_editor(id);
    let ctx = egui::Context::default();
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), EDIT);
    let shown = |tree: &A11yTree| {
        FIELDS.map(|(field, _)| value(tree, &field.replace("qso_entry", "edit_qso")).unwrap())
    };
    assert_eq!(shown(&tree), ["US-0001", "", "", "", "SPFF-0001", ""]);
    for (field, name) in FIELDS {
        let field = egui::Id::new(field.replace("qso_entry", "edit_qso"));
        assert_eq!(tree.name(field), tr(name, app.lang()));
    }
    for (field, text) in [
        ("edit_qso_pota", ", us-0002"),
        ("edit_qso_wwff", "kff-0002"),
        ("edit_qso_my_pota", "sp-0002"),
    ] {
        type_into(&ctx, &mut app, EDIT, field, text);
    }
    app.save_edited_qso();
    settle(&mut app);
    let saved = stored(&app, id).unwrap();
    assert_eq!(saved.pota_ref.as_deref(), Some("US-0001,US-0002"));
    assert_eq!(saved.wwff_ref.as_deref(), Some("KFF-0002"));
    assert_eq!(saved.my_pota_ref.as_deref(), Some("SP-0002"));
    assert_eq!(saved.my_wwff_ref.as_deref(), Some("SPFF-0001"));
    assert_eq!(saved.sota_ref, None);
    app.perform_undo();
    settle(&mut app);
    let back = stored(&app, id).unwrap();
    assert_eq!(back.pota_ref.as_deref(), Some("US-0001"));
    assert_eq!((back.wwff_ref, back.my_pota_ref), (None, None));
}

/// Kilka parków wklejonych z listy: po wyjściu z pola i w zapisanym QSO jest jedna lista ADIF,
/// a każdy park liczy się w dyplomie osobno.
#[test]
fn v160_2c_pasted_parks_are_saved_as_one_list_and_counted_one_by_one() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = log_with_two(dir.path());
    let ctx = egui::Context::default();
    let list = "US-0001,US-4578@US-WY,US-0003";
    type_into(
        &ctx,
        &mut app,
        FORM,
        "qso_entry_pota",
        "us-0001; us-4578@us-wy US-0001 us-0003,",
    );
    assert_eq!(app.draft_qso_from_entry().pota_ref.as_deref(), Some(list));
    let tree = type_into(&ctx, &mut app, FORM, "qso_entry_my_pota", "sp-0001 sp-0002");
    assert_eq!(value(&tree, "qso_entry_pota").as_deref(), Some(list));

    ready_to_save(&mut app, "K0TST");
    app.save_qso();
    settle(&mut app);
    let awards = app.services.awards();
    let parks = awards.worked_pota();
    for park in ["US-0001", "US-4578", "US-0003"] {
        assert!(parks.contains(park), "{park}");
    }
    assert_eq!(parks.len(), 3, "own parks are not worked parks");
    drop(awards);
    assert_eq!(app.entry.pota, "");
    assert_eq!(
        app.draft_qso_from_entry().my_pota_ref.as_deref(),
        Some("SP-0001,SP-0002")
    );
}

/// Zły format widać przy polu przed zapisem, a zapis i tak się udaje. Czytnik ekranu słyszy
/// uwagę po wyjściu z pola, nie po każdym znaku.
#[test]
fn v160_2c_a_bad_reference_warns_before_the_save_and_does_not_block_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = log_with_two(dir.path());
    let ctx = egui::Context::default();
    let status = |tree: &A11yTree| {
        let id = egui::Id::new(crate::gui::reference_fields::REFS_STATUS_ID);
        tree.node(id)
            .unwrap()
            .value()
            .unwrap_or_default()
            .to_string()
    };
    let line = |app: &SpLogApp, name, value: &str| {
        let warning = crate::core::qso::QsoWarning::Wwff(value.to_string());
        format!(
            "⚠ {}: {}",
            tr(name, app.lang()),
            warning.msg().text(app.lang())
        )
    };
    let tree = type_into(&ctx, &mut app, FORM, "qso_entry_wwff", "spff-1");
    let theirs = line(&app, key::QSO_WWFF, "SPFF-1");
    assert!(tree.has_label(&theirs), "{:?}", tree.label_texts());
    assert_eq!(status(&tree), "", "still typing");
    type_into(&ctx, &mut app, FORM, "qso_entry_my_wwff", "spff");
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    v150_a11y_tree(&ctx, &mut app, Vec::new(), FORM);
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), FORM);
    let both = format!("{theirs}\n{}", line(&app, key::QSO_MY_WWFF, "SPFF"));
    assert_eq!(status(&tree), both);

    ready_to_save(&mut app, "SP9TEST");
    app.save_qso();
    settle(&mut app);
    assert_eq!(saved(&app, "SP9TEST").wwff_ref.as_deref(), Some("SPFF-1"));
}

/// Nowy park i obszar widać przy polu od razu, także po ręcznym wpisaniu; z listy tylko te,
/// których nie ma w dzienniku, a niedokończony wpis nie jest „nowy”.
#[test]
fn v160_2c_a_new_reference_is_marked_next_to_its_field() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id) = log_with_two(dir.path());
    write_as(&app, ChangeOrigin::Edit, id, |qso| {
        qso.pota_ref = Some("US-0001".to_string());
    });
    app.rebuild_awards_full();
    settle(&mut app);
    let ctx = egui::Context::default();
    let marks = |app: &SpLogApp| {
        let new = app.entry.lookup.new_references.iter();
        new.map(|award| award.reference.clone()).collect::<Vec<_>>()
    };
    type_into(&ctx, &mut app, FORM, "qso_entry_pota", "us-000");
    assert_eq!(marks(&app), [] as [&str; 0], "not a reference yet");
    type_into(&ctx, &mut app, FORM, "qso_entry_pota", "1");
    assert_eq!(marks(&app), [] as [&str; 0], "worked before");
    let tree = type_into(&ctx, &mut app, FORM, "qso_entry_pota", ",us-0002");
    assert_eq!(marks(&app), ["US-0002"]);
    let line = |app: &SpLogApp| {
        let award = &app.entry.lookup.new_references[0];
        format!(
            "✨ {}",
            crate::gui::spot_refs::reference_line(award, true, app.lang())
        )
    };
    assert!(tree.has_label(&line(&app)), "{:?}", tree.label_texts());
    assert!(tree.has_label("✨"), "the mark next to the field");
}

/// Ukryte pole znika, a z wartością (spot, profil stacji) wraca, dopóki ją ma. Pole, w którym
/// operator właśnie pisze, nie znika po skasowaniu ostatniego znaku.
#[test]
fn v160_2c_a_hidden_field_is_shown_while_it_has_a_value() {
    let mut app = qso_form_test_app();
    app.config.entry_fields = serde_json::from_str(
        r#"{"pota":false,"wwff":false,"sota":false,"iota":false,"state":false,"pga":false,
            "my_pota":false,"my_wwff":false,"my_sota":false}"#,
    )
    .unwrap();
    let ctx = egui::Context::default();
    let ids = FIELDS.map(|(id, _)| id).into_iter();
    let ids: Vec<&str> = ids
        .chain(["qso_entry_iota", "qso_entry_state", "qso_entry_pga"])
        .collect();
    let shown = |app: &mut SpLogApp| {
        let tree = v150_a11y_tree(&ctx, app, Vec::new(), FORM);
        let on = |id: &&&str| tree.node(egui::Id::new(**id)).is_some();
        ids.iter().filter(on).copied().collect::<Vec<_>>()
    };
    assert_eq!(shown(&mut app), [] as [&str; 0]);
    app.entry.pota = "US-0001".to_string();
    app.entry.my_refs.wwff = "SPFF-0001".to_string();
    app.entry.state = "WY".to_string();
    app.entry.pga = "AB01".to_string();
    app.entry.iota = "EU-001".to_string();
    assert_eq!(
        shown(&mut app),
        [
            "qso_entry_pota",
            "qso_entry_my_wwff",
            "qso_entry_iota",
            "qso_entry_state",
            "qso_entry_pga"
        ]
    );
    app.clear_qso_form();
    app.entry.focus_callsign_requested = false;
    assert_eq!(shown(&mut app), ["qso_entry_my_wwff"], "own area stays");
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_my_wwff")));
    app.entry.my_refs.wwff.clear();
    assert_eq!(shown(&mut app), ["qso_entry_my_wwff"], "being edited");
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_callsign")));
    shown(&mut app);
    assert_eq!(shown(&mut app), [] as [&str; 0]);

    // Mini HUD nie ma tych pól, więc pokazuje wartości.
    app.entry.pota = "US-0001".to_string();
    app.config.compact_hud_mode = true;
    for bar in [false, true] {
        app.config.hud_operating_bar = bar;
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), v150_render_hud);
        let line = format!("{}: US-0001", tr(key::QSO_POTA, app.lang()));
        assert!(tree.has_label(&line), "{bar}: {:?}", tree.label_texts());
    }
}

/// Wybór pól: domyślnie wszystkie, konfiguracja bez tego ustawienia wczytuje się bez zmian,
/// a zmiana w oknie zapisuje się od razu.
#[test]
fn v160_2c_the_choice_of_fields_is_kept_and_old_configs_show_them_all() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let path = app.paths.config_file_path.clone();
    app.save_station_config();
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(
        json.as_object_mut()
            .unwrap()
            .remove("entry_fields")
            .is_some()
    );
    let old: AppConfig = serde_json::from_value(json).unwrap();
    let all = crate::core::station::EntryFieldSettings::default();
    assert!(all.pota && all.wwff && all.my_wwff && all.sota && all.pga && all.iota && all.state);
    assert_eq!(old.entry_fields, all);

    let command = crate::gui::command_palette::COMMANDS
        .iter()
        .find(|command| command.label_key == key::QSO_FIELDS_TITLE)
        .unwrap();
    (command.run)(&mut app);
    assert!(app.gui.windows.show_entry_fields);
    let view: V150View = |a, ui| {
        crate::gui::reference_fields::render_entry_fields_window(a, ui.ctx());
    };
    let ctx = egui::Context::default();
    let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), view);
    let click = tree.click_events(tr(key::QSO_SOTA, app.lang()));
    v150_a11y_tree(&ctx, &mut app, click, view);
    assert!(!app.config.entry_fields.sota);
    let saved = AppConfig::load_from_file(&path).unwrap();
    assert_eq!(saved.entry_fields, app.config.entry_fields);
    app.close_top_modal();
    assert!(!app.gui.windows.show_entry_fields);
}

/// Poprawiony obszar nie zostawia w QSO starej pary `SIG=WWFF` z importu; inna aktywność zostaje.
#[test]
fn v160_2c_correcting_the_area_replaces_the_imported_wwff_sig() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id) = log_with_two(dir.path());
    write_as(&app, ChangeOrigin::Edit, id, |qso| {
        qso.wwff_ref = Some("DLFF-000".to_string());
        qso.sig = Some("WWFF".to_string());
        qso.sig_info = Some("DLFF-0009".to_string());
        qso.my_sig = Some("SP-OTC".to_string());
        qso.my_sig_info = Some("7".to_string());
    });
    app.reload_qsos();
    settle(&mut app);
    app.open_qso_editor(id);
    let ctx = egui::Context::default();
    // Samo przejście przez pola niczego nie zmienia.
    for (field, _) in FIELDS {
        type_into(
            &ctx,
            &mut app,
            EDIT,
            &field.replace("qso_entry", "edit_qso"),
            "",
        );
    }
    let editing = app.log_view.editing_qso.clone().unwrap();
    let base = app.log_view.editing_base.clone().unwrap();
    assert_eq!(crate::core::qso_change::diff(&base, &editing), []);

    type_into(&ctx, &mut app, EDIT, "edit_qso_wwff", "1");
    type_into(&ctx, &mut app, EDIT, "edit_qso_my_wwff", "spff-0001");
    app.save_edited_qso();
    settle(&mut app);
    let saved = stored(&app, id).unwrap();
    assert_eq!(saved.wwff_ref.as_deref(), Some("DLFF-0001"));
    assert_eq!((&saved.sig, &saved.sig_info), (&None, &None));
    assert_eq!(saved.my_sig.as_deref(), Some("SP-OTC"));
    let adif = crate::core::adif::export_adif(&[saved]);
    assert!(adif.contains("<SIG_INFO:9>DLFF-0001"), "{adif}");
    assert!(adif.contains("<MY_SIG:6>SP-OTC"), "{adif}");
}

/// Wtyczka widzi i ustawia te same pola co operator.
#[test]
fn v160_2c_a_plugin_can_use_the_references_of_both_sides() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    app.apply_qso_field("pota_ref", "US-0001");
    app.apply_qso_field("my_wwff_ref", "SPFF-0002");
    let new = &app.entry.lookup.new_references;
    assert_eq!(new.len(), 1, "{new:?}");
    let qso = app.draft_qso_from_entry();
    assert_eq!(qso.my_wwff_ref.as_deref(), Some("SPFF-0002"));
    assert_eq!(qso.wwff_ref, None);
}

/// Panel 340 px w każdym języku: pola obu stron, znaki i uwagi mieszczą się bez ucięcia, a znak
/// przy polu nie przesuwa pól poniżej.
#[test]
fn v160_2c_the_reference_fields_fit_a_narrow_panel_in_every_language() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    for lang in Language::ALL {
        app.entry = crate::gui::state::entry::QsoEntryState::default();
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let frame = |app: &mut SpLogApp| {
            let mut last = Vec::new();
            for _ in 0..3 {
                let size = egui::vec2(340.0, 1400.0);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| FORM(app, ui));
                out.textures_delta.clear();
                last.clear();
                for clipped in &out.shapes {
                    collect_text_shapes(&clipped.shape, &mut last);
                }
            }
            last
        };
        let save_at = |texts: &[(String, egui::Rect)]| {
            let save = format!("💾 {}", tr(key::QSO_SAVE, lang));
            texts
                .iter()
                .find(|(text, _)| *text == save)
                .unwrap()
                .1
                .min
                .y
        };
        let empty = save_at(&frame(&mut app));
        app.entry.wwff = "SPFF-0001".to_string();
        app.refresh_new_references();
        assert_eq!(app.entry.lookup.new_references.len(), 1);
        let one = frame(&mut app);
        assert_eq!(save_at(&one), empty, "{lang:?}: the mark moves nothing");
        app.entry.pota = "US-0001,US-0002".to_string();
        app.entry.my_refs.sota = "SP/BZ-1".to_string();
        app.refresh_new_references();
        for (text, rect) in one.into_iter().chain(frame(&mut app)) {
            assert!(rect.max.x <= 340.5, "{lang:?}: «{text}» {rect:?}");
        }
    }
}

/// Własny obszar WWFF z profilu stacji trafia do formularza tą samą drogą co SOTA i POTA:
/// przy starcie, przy zmianie profilu i do zapisanego QSO. Stary profil wczytuje się bez niego.
#[test]
fn v160_5b_the_station_profile_fills_the_own_wwff_area() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let mut portable = app.config.station.clone();
    portable.id = "portable".to_string();
    portable.sota_ref = Some("SP/BZ-001".to_string());
    portable.wwff_ref = Some("SPFF-0001".to_string());
    let mut home = portable.clone();
    home.id = "home".to_string();
    home.sota_ref = None;
    home.wwff_ref = None;

    let mut json = serde_json::to_value(&portable).unwrap();
    assert_eq!(json["wwff_ref"], "SPFF-0001");
    json.as_object_mut().unwrap().remove("wwff_ref");
    let old: crate::core::station::StationProfile = serde_json::from_value(json).unwrap();
    assert_eq!(
        (old.wwff_ref, old.sota_ref.as_deref()),
        (None, Some("SP/BZ-001"))
    );

    app.config.entry_fields.my_wwff = false;
    app.config.station_profiles = vec![home, portable.clone()];
    app.activate_station_profile("portable");
    assert_eq!(app.entry.my_refs.wwff, "SPFF-0001");
    let ctx = egui::Context::default();
    let shown = |app: &mut SpLogApp| {
        let tree = v150_a11y_tree(&ctx, app, Vec::new(), FORM);
        tree.node(egui::Id::new("qso_entry_my_wwff")).is_some()
    };
    assert!(shown(&mut app), "a hidden field with a value is shown");
    ready_to_save(&mut app, "SP9WFF");
    app.save_qso();
    assert_eq!(
        saved(&app, "SP9WFF").my_wwff_ref.as_deref(),
        Some("SPFF-0001")
    );

    app.activate_station_profile("home");
    assert_eq!(app.entry.my_refs.wwff, "");
    assert!(!shown(&mut app));

    // Zaległe QSO ma własne referencje; profil zmienia tylko te do pracy na żywo.
    app.enter_manual_time();
    app.entry.my_refs.wwff = "DLFF-0009".to_string();
    app.activate_station_profile("portable");
    assert_eq!(app.entry.my_refs.wwff, "DLFF-0009");
    let live = app
        .entry
        .manual
        .as_ref()
        .map(|m| m.live.my_refs.wwff.clone());
    assert_eq!(live.as_deref(), Some("SPFF-0001"));

    let mut config = app.config.clone();
    config.station = portable;
    assert_eq!(
        crate::gui::state::QsoEntryState::new(&config).my_refs.wwff,
        "SPFF-0001"
    );
}
