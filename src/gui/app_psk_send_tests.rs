// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zgłaszanie QSO do PSK Reporter: tylko zapis ręczny i tylko za zgodą. Skrzynka
//! `sending.outbox` to jedyna droga do zadania, które wysyła pakiety.

use super::spot_alerts::{node, send};
use super::*;
use crate::cloud::psk_reporter::NotReported;
use crate::cluster::telnet::parse_dx_spot;
use crate::core::i18n::{Language, key, tr};

const SETTLE: std::time::Duration = std::time::Duration::from_secs(30);

/// Program ze stacją, znaną częstotliwością i włączonym wysyłaniem.
fn sending_app(dir: &std::path::Path) -> Box<SpLogApp> {
    let mut app = Box::new(file_backed_app(dir));
    app.paths.config_file_path = dir.join("station_config.json");
    app.gui.appearance.language = Language::En;
    settle(&mut app);
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = "JO81ha".to_string();
    app.config.data_sources.psk_send.enabled = true;
    app.cat.rig_state.frequency_hz = 14_025_000;
    app.cat.vfo.frequency_known = true;
    app
}

fn save(app: &mut SpLogApp, call: &str) {
    ready_to_save(app, call);
    app.save_qso();
    assert_eq!(app.entry.callsign, "", "the QSO is saved");
}

/// Świeże QSO ze znaną częstotliwością: od ręcznego różni się tylko drogą zapisu.
fn fresh_qso(call: &str) -> QsoRecord {
    let now = jiff::Timestamp::now();
    let mut qso = QsoRecord::new(call, "20m", "CW");
    qso.qso_date = now.strftime("%Y%m%d").to_string();
    qso.time_on = now.strftime("%H%M").to_string();
    qso.freq = Some(14.025);
    qso
}

fn outgoing(app: &SpLogApp) -> Vec<&str> {
    let outbox = &app.hearing.sending.outbox;
    (outbox.iter().map(|r| r.record.callsign.as_str())).collect()
}

const NOTHING: [&str; 0] = [];

#[test]
fn v160_3a_sending_is_off_until_the_operator_agrees() {
    let defaults = crate::core::station::AppConfig::default();
    assert!(!defaults.data_sources.psk_send.enabled);
    let mut old = serde_json::to_value(&defaults).unwrap();
    old["psk_reporter_enabled"] = true.into();
    old.as_object_mut().unwrap().remove("data_sources");
    let read: crate::core::station::AppConfig = serde_json::from_value(old).unwrap();
    assert!(
        !read.data_sources.psk_send.enabled,
        "the old switch is no consent"
    );

    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.config.data_sources.psk_send.enabled = false;
    save(&mut app, "DL8TST");
    app.poll_psk_sending();
    assert_eq!(outgoing(&app), NOTHING);
    assert!(app.hearing.sending.sender.is_none());
    // Podgląd pokazuje, co by wyszło.
    assert!(matches!(&app.hearing.sending.last, Some((call, Ok(_))) if call == "DL8TST"));
}

#[test]
fn v160_3a_a_qso_saved_in_the_form_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    save(&mut app, "DL8TST");
    let report = &app.hearing.sending.outbox[0];
    assert_eq!(report.record.frequency_hz, 14_025_000);
    assert_eq!(report.station.locator, "JO81");
    assert_eq!(report.record.information_source, 2);
    assert!(report.qso_id.is_some());

    // Wyłączenie czyści to, co czekało.
    app.config.data_sources.psk_send.enabled = false;
    app.poll_psk_sending();
    assert_eq!(outgoing(&app), NOTHING);
}

#[test]
fn v160_3a_a_qso_saved_in_the_contest_window_is_reported_without_a_locator() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.open_tile(crate::gui::state::Tile::Contest);
    app.contest.name = "Test Contest".to_string();
    ready_to_save(&mut app, "SP9CON");
    app.entry.grid = "JO90".to_string();
    app.entry.note_typed_locator();
    app.contest.save_requested = true;
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::gui::contest::render_contest_window(&mut app, ui.ctx());
    });
    output.textures_delta.clear();
    assert_eq!(outgoing(&app), ["SP9CON"]);
    assert_eq!(app.hearing.sending.outbox[0].record.locator, None);
}

/// Radio na częstotliwości `hz` i pola gotowe do zapisu; pasmo wynika z częstotliwości.
fn tuned(app: &mut SpLogApp, call: &str, mode: &str, hz: u64) {
    ready_to_save(app, call);
    let band = crate::core::bandplan::get_band_by_freq(hz).unwrap();
    app.entry.band = band.name.to_string();
    app.entry.mode = mode.to_string();
    app.cat.rig_state.frequency_hz = hz;
}

/// Zapis klawiszem Enter w formularzu QSO.
fn save_in_the_form(app: &mut SpLogApp) {
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, app, "qso_entry_callsign");
    let enter = vec![key_press(egui::Key::Enter, egui::Modifiers::NONE)];
    run_qso_form_frame(&ctx, app, enter);
}

fn save_in_the_contest_window(app: &mut SpLogApp) {
    app.open_tile(crate::gui::state::Tile::Contest);
    app.contest.name = "Test Contest".to_string();
    app.contest.save_requested = true;
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        crate::gui::contest::render_contest_window(app, ui.ctx());
    });
    output.textures_delta.clear();
}

pub(super) const SAVES: [(&str, fn(&mut SpLogApp)); 2] = [
    ("form", save_in_the_form),
    ("contest", save_in_the_contest_window),
];

/// Formularz i okno zawodów nie zapisują `SAT_NAME` ani `PROP_MODE`, więc o przemienniku
/// i satelicie mówi tylko emisja i częstotliwość.
#[test]
fn v160_3a1_a_repeater_or_satellite_qso_is_not_reported() {
    use NotReported::{Mode, RelayFrequency};
    for (window, save) in SAVES {
        let dir = tempfile::tempdir().unwrap();
        let mut app = sending_app(dir.path());
        for (n, (mode, hz, why)) in [
            ("FM", 145_650_000, RelayFrequency),
            ("FM", 439_000_000, Mode),
            ("SSB", 435_850_000, RelayFrequency),
            ("SSB", 2_400_250_000, RelayFrequency),
            ("CW", 29_400_000, RelayFrequency),
        ]
        .into_iter()
        .enumerate()
        {
            let call = format!("DL{n}TST");
            tuned(&mut app, &call, mode, hz);
            save(&mut app);
            assert_eq!(app.entry.callsign, "", "{window} {mode} {hz} is saved");
            let last = app.hearing.sending.last.as_ref().unwrap();
            assert_eq!(last, &(call, Err(why)), "{window} {mode} {hz}");
            assert_eq!(outgoing(&app), NOTHING, "{window} {mode} {hz}");
        }
        // Zgoda na FM nie otwiera częstotliwości przemienników.
        app.config.data_sources.psk_send.fm = true;
        tuned(&mut app, "G4TST", "FM", 145_650_000);
        save(&mut app);
        let last = app.hearing.sending.last.as_ref().unwrap();
        assert_eq!(last, &("G4TST".to_string(), Err(RelayFrequency)));
        assert_eq!(outgoing(&app), NOTHING, "{window}");
    }
}

/// Łączności bezpośrednie wychodzą jak dotąd, a FM dopiero po włączeniu FM.
#[test]
fn v160_3a1_a_direct_qso_is_reported_and_fm_after_its_consent() {
    for (window, save) in SAVES {
        let dir = tempfile::tempdir().unwrap();
        let mut app = sending_app(dir.path());
        for (n, (mode, hz)) in [
            ("CW", 14_025_000),
            ("SSB", 14_250_000),
            ("SSB", 144_300_000),
            ("SSB", 432_200_000),
        ]
        .into_iter()
        .enumerate()
        {
            let call = format!("DL{n}TST");
            tuned(&mut app, &call, mode, hz);
            save(&mut app);
            let sent = app.hearing.sending.outbox.pop().unwrap().record;
            assert_eq!(sent.callsign, call, "{window}");
            assert_eq!(
                (sent.mode.as_str(), u64::from(sent.frequency_hz)),
                (mode, hz)
            );
        }
        tuned(&mut app, "G4TST", "FM", 145_500_000);
        save(&mut app);
        let last = app.hearing.sending.last.as_ref().unwrap();
        assert_eq!(last, &("G4TST".to_string(), Err(NotReported::Mode)));
        assert_eq!(outgoing(&app), NOTHING, "{window}");
        app.config.data_sources.psk_send.fm = true;
        tuned(&mut app, "F4TST", "FM", 145_500_000);
        save(&mut app);
        assert_eq!(outgoing(&app), ["F4TST"], "{window}");
    }
}

/// Zgoda na wysyłanie zapisana przed wydzieleniem FM nie obejmuje FM.
#[test]
fn v160_3a1_fm_is_off_in_new_and_in_older_settings() {
    use crate::core::station::PskSendSettings;
    assert!(!PskSendSettings::default().fm);
    let older = r#"{"enabled":true,"fine_locator":true,"rtty":true,"psk":true}"#;
    let read: PskSendSettings = serde_json::from_str(older).unwrap();
    assert!(read.enabled && read.fine_locator && read.rtty && read.psk);
    assert!(!read.fm);
}

/// Ostrzeżenie o FM i granice tego, co program wie, są widoczne przed włączeniem.
#[test]
fn v160_3a1_the_window_explains_fm_and_the_relay_frequencies() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.config.data_sources.psk_send.enabled = false;
    tuned(&mut app, "DL8TST", "SSB", 435_850_000);
    app.save_qso();
    let view: V150View = |app, ui| {
        crate::gui::psk_send_view::render(app, ui);
    };
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), view);
        let texts = tree.label_texts().join("\n");
        for text in [
            key::PSK_SEND_FM_HINT,
            key::PSK_SEND_RELAY_HINT,
            key::PSK_SEND_NOT_RELAY_FREQUENCY,
        ] {
            let text = tr(text, lang);
            assert!(texts.contains(text), "{lang:?} {text}: {texts}");
        }
    }
    app.gui.appearance.language = Language::En;
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| view(app, ui);
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut draw);
    s17g_click_text(&ctx, &mut app, "FM", 0, &mut draw);
    assert!(app.config.data_sources.psk_send.fm);
    assert!(!app.config.data_sources.psk_send.enabled);
}

/// Lokator z klawiatury idzie, a z callbooka, wtyczki i poprzedniego znaku nie.
#[test]
fn v160_3a_only_a_typed_locator_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    let locator = |app: &mut SpLogApp| {
        app.save_qso();
        app.hearing.sending.outbox.pop().unwrap().record.locator
    };
    ready_to_save(&mut app, "DL8TST");
    app.entry.grid = "JO31".to_string();
    assert_eq!(locator(&mut app), None, "filled by the program");

    ready_to_save(&mut app, "G4TST");
    let ctx = egui::Context::default();
    focus_qso_field(&ctx, &mut app, "qso_entry_grid");
    let typed = vec![egui::Event::Text("io91".to_string())];
    run_qso_form_frame(&ctx, &mut app, typed);
    assert_eq!(app.entry.grid, "IO91");
    assert_eq!(locator(&mut app).as_deref(), Some("IO91"));

    ready_to_save(&mut app, "F4TST");
    app.entry.grid = "JN18".to_string();
    app.entry.note_typed_locator();
    app.entry.grid = "JN25".to_string();
    assert_eq!(locator(&mut app), None, "changed by the program later");
}

#[test]
fn v160_3a_an_unknown_frequency_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.cat.vfo.frequency_known = false;
    save(&mut app, "DL8TST");
    assert_eq!(outgoing(&app), NOTHING);
    let last = app.hearing.sending.last.as_ref().unwrap();
    assert_eq!(last.1, Err(NotReported::Frequency));
}

#[test]
fn v160_3a_a_wsjtx_or_jtdx_qso_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.handle_wsjtx_qso(fresh_qso("DL8TST"));
    assert_eq!(all_calls(&app), ["DL8TST"]);
    assert_eq!(outgoing(&app), NOTHING);
}

#[test]
fn v160_3a_a_js8call_qso_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.handle_js8call_qso(fresh_qso("DL8TST"));
    assert_eq!(all_calls(&app), ["DL8TST"]);
    assert_eq!(outgoing(&app), NOTHING);
}

/// QSO emisją programów dekodujących wpisane ręcznie też nie jest zgłaszane.
#[test]
fn v160_3a_modes_of_decoding_programs_are_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    for (n, mode) in ["FT8", "FT4", "JS8", "RTTY", "PSK31"]
        .into_iter()
        .enumerate()
    {
        ready_to_save(&mut app, &format!("DL{n}TST"));
        app.entry.mode = mode.to_string();
        app.save_qso();
        assert_eq!(app.entry.callsign, "", "{mode} is saved");
    }
    assert_eq!(outgoing(&app), NOTHING);
}

#[test]
fn v160_3a_a_lan_qso_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    let mut qso = fresh_qso("DL8TST");
    qso.journal_id = Some(app.active_journal.id.clone());
    app.handle_lan_qso(qso);
    assert_eq!(all_calls(&app), ["DL8TST"]);
    assert_eq!(outgoing(&app), NOTHING);
}

/// Zapis przez REST API nie ma skutków ubocznych w oknie; gdyby je dostał, i tak nie zgłasza.
#[test]
fn v160_3a_a_rest_qso_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    let ingestor = app.services.ingestor.clone();
    let outcome = ingestor.ingest(fresh_qso("DL8TST"), QsoOrigin::RestApi);
    app.apply_post_effects(&outcome.unwrap());
    settle(&mut app);
    assert_eq!(outgoing(&app), NOTHING);
}

#[test]
fn v160_3a_an_imported_qso_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    let adif = crate::core::adif::export_adif(&[fresh_qso("DL8TST")], "test", "SP6INA");
    app.import_adif_content(&adif, "test.adi");
    settle(&mut app);
    assert_eq!(all_calls(&app), ["DL8TST"]);
    assert_eq!(outgoing(&app), NOTHING);
}

/// Poprawka nie jest zgłaszana, a zgłoszenie z błędnym znakiem wypada z kolejki.
#[test]
fn v160_3a_an_edited_qso_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    save(&mut app, "DL8TST");
    save(&mut app, "G4TST");
    settle(&mut app);
    assert_eq!(outgoing(&app), ["DL8TST", "G4TST"]);
    let id = app.hearing.sending.outbox[0].qso_id.unwrap();
    let db = app.services.log_db.lock().unwrap();
    let all = db.get_all_qsos_for_journal_with_extras(&app.active_journal.id);
    drop(db);
    let mut all = all.unwrap().into_iter();
    let mut qso = all.find(|qso| qso.id == Some(id)).unwrap();
    qso.callsign = "DL8TSX".to_string();
    app.log_view.editing_qso = Some(qso);
    app.save_edited_qso();
    settle(&mut app);
    let calls = all_calls(&app);
    assert!(calls.contains(&"DL8TSX".to_string()), "{calls:?}");
    assert_eq!(outgoing(&app), ["G4TST"]);
}

#[test]
fn v160_3a_an_undone_and_a_redone_qso_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    save(&mut app, "DL8TST");
    settle(&mut app);
    app.log_view.selected_qso_ids = app.hearing.sending.outbox[0].qso_id.into_iter().collect();
    app.delete_selected_qso();
    settle(&mut app);
    assert_eq!(all_calls(&app), Vec::<String>::new());
    assert_eq!(outgoing(&app), NOTHING, "deleted before the packet left");
    app.perform_undo();
    settle(&mut app);
    assert_eq!(all_calls(&app), ["DL8TST"]);
    assert_eq!(outgoing(&app), NOTHING);
    app.perform_redo();
    settle(&mut app);
    assert_eq!(outgoing(&app), NOTHING);
}

/// Spoty z klastra i skimmerów, także z własnym znakiem, nie są zgłoszeniami odbioru.
#[test]
fn v160_3a_spots_and_skimmers_are_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    let node = node(&mut app);
    let time = jiff::Timestamp::now().strftime("%H%M");
    let spots: Vec<_> = [
        format!("DX de SP6INA:    14025.0  DL8TST       CQ                             {time}Z"),
        format!("DX de G4TST-#:   14025.0  SP6INA       CW    12 dB  25 WPM  CQ        {time}Z"),
    ]
    .iter()
    .map(|line| parse_dx_spot(line).unwrap())
    .collect();
    send(&mut app, &node, &spots);
    assert_eq!(app.cluster.spots.len(), 2);
    assert_eq!(outgoing(&app), NOTHING);
}

/// Wtyczka może wypełnić pole lokatora, ale nie jest ono wtedy wpisane przez operatora.
#[test]
fn v160_3a_a_locator_from_a_plugin_is_not_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    ready_to_save(&mut app, "DL8TST");
    app.apply_qso_field("grid", "JO31");
    assert_eq!(app.entry.grid, "JO31");
    app.save_qso();
    assert_eq!(app.hearing.sending.outbox[0].record.locator, None);
}

/// Tylko dwie drogi zapisu mają zgodę w tabeli skutków ubocznych.
#[test]
fn v160_3a_only_the_form_and_the_contest_window_may_report() {
    for origin in [
        QsoOrigin::WsjtX,
        QsoOrigin::Js8Call,
        QsoOrigin::LanPeer,
        QsoOrigin::RestApi,
    ] {
        assert!(!origin.policy().effects.psk_report, "{origin:?}");
    }
    assert!(QsoOrigin::Form.policy().effects.psk_report);
    assert!(QsoOrigin::Contest.policy().effects.psk_report);
}

/// Przed zgodą widać dokładnie to, co wyjdzie; bez lokatora stacji zgody nie da się dać.
#[test]
fn v160_3a_the_window_shows_what_leaves_before_the_consent() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.config.data_sources.psk_send.enabled = false;
    save(&mut app, "DL8TST");
    let view: V150View = |app, ui| {
        crate::gui::psk_send_view::render(app, ui);
    };
    let mut draw = |app: &mut SpLogApp, ui: &mut egui::Ui| view(app, ui);
    for lang in Language::ALL {
        app.gui.appearance.language = lang;
        let ctx = egui::Context::default();
        let tree = v150_a11y_tree(&ctx, &mut app, Vec::new(), view);
        assert_eq!(tree.unnamed_controls().len(), 0, "{lang:?}");
        let texts = tree.label_texts().join("\n");
        for part in ["SP6INA", "JO81", "SPLogbook", "DL8TST  14025000 Hz  CW"] {
            assert!(texts.contains(part), "{lang:?} {part}: {texts}");
        }
        assert!(!texts.contains("JO81ha"), "four characters by default");
    }
    app.gui.appearance.language = Language::En;
    app.config.station.gridsquare.clear();
    let ctx = egui::Context::default();
    s17g_warm_up(&ctx, &mut app, &mut draw);
    let switch = tr(key::PSK_SEND_SWITCH, Language::En);
    s17g_click_text(&ctx, &mut app, switch, 0, &mut draw);
    assert!(!app.config.data_sources.psk_send.enabled);
    app.config.station.gridsquare = "JO81".to_string();
    s17g_click_text(&ctx, &mut app, switch, 0, &mut draw);
    assert!(app.config.data_sources.psk_send.enabled);
}

fn settle(app: &mut SpLogApp) {
    assert!(app.settle_log(SETTLE));
}

fn all_calls(app: &SpLogApp) -> Vec<String> {
    let db = app.services.log_db.lock().unwrap();
    let all = db.get_all_qsos_for_journal_with_extras(&app.active_journal.id);
    all.unwrap().into_iter().map(|qso| qso.callsign).collect()
}

/// Zgoda na emisję wycofana, zanim zgłoszenie trafiło do zadania, które wysyła pakiety.
#[test]
fn v160_3b_a_withdrawn_mode_leaves_the_outbox_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sending_app(dir.path());
    app.config.data_sources.psk_send.fm = true;
    save(&mut app, "DL8TST");
    tuned(&mut app, "F4TST", "FM", 145_500_000);
    save_in_the_form(&mut app);
    assert_eq!(outgoing(&app), ["DL8TST", "F4TST"]);
    app.config.data_sources.psk_send.fm = false;
    app.poll_psk_sending();
    assert_eq!(outgoing(&app), ["DL8TST"]);
}
