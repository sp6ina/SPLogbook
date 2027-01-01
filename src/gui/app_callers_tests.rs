// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Lista stacji słyszanych przez WSJT-X / JTDX w aplikacji (`v1.6.0` #4, `4A` commit 3): ocena,
//! filtry, lista eQSL AG, alerty i bezpieczne kliknięcie.

use super::hearing::{psk, reports};
use super::spot_status::{prefixes, status_app};
use super::*;
use crate::cloud::updater::DatabaseUpdater;
use crate::core::awards::views::SlotStatus;
use crate::core::feed::testing::ManualClock;
use crate::core::i18n::{Key, Language, key, tr};
use crate::core::lotw_users::LotwListError;
use crate::core::spot_alert::{AgCondition, AlertConditions, SpotAlertSettings, StarterRule};
use crate::digital::callers::{Direction, Doing};
use crate::digital::callers_view::{CallerColumn, CallerFilter, CallerSettings, HiddenBy};
use crate::digital::wsjtx_queue::CommandReceiver;
use crate::gui::state::callers::{CallerRow, WsjtxView};
use crate::gui::state::online_sync::SyncEffect;
use crate::gui::state::{SpotBadgeKind, Tile};
use std::sync::Arc;

/// 2026-12-24 12:00:00 UTC: godzina dekodów z [`s8_decode`].
pub(super) const NOON: i64 = 1_798_113_600;

pub(super) struct Station {
    pub(super) app: Box<SpLogApp>,
    pub(super) rx: CommandReceiver,
    pub(super) clock: Arc<ManualClock>,
    pub(super) _dir: tempfile::TempDir,
}

/// Program `SP6INA` z JO81 z wczytanym dziennikiem i otwartym oknem WSJT-X.
pub(super) fn station() -> Station {
    let dir = tempfile::tempdir().unwrap();
    let mut app = status_app(dir.path());
    let clock = ManualClock::at(NOON);
    app.feeds.clock = clock.clone();
    app.config.station.callsign = "SP6INA".to_string();
    app.config.station.gridsquare = "JO81".to_string();
    app.config.wsjtx.highlight = false;
    app.config.spot_alerts = SpotAlertSettings::default();
    app.open_tile(Tile::Wsjtx);
    let rx = super::spot_alerts::wsjtx_app(&mut app);
    let _ = std::mem::take(&mut app.gui.chrome.toasts);
    Station {
        app,
        rx,
        clock,
        _dir: dir,
    }
}

pub(super) fn hear(app: &mut SpLogApp, id: &str, dial: u64, messages: &[&str]) {
    let mut feed = vec![s8_status(id, dial)];
    for message in messages {
        feed.push(WsjtxMessage::Decode(s8_decode(id, message)));
    }
    s8_feed(app, feed);
}

/// Pokazywane stacje po ułożeniu listy.
fn shown(app: &mut SpLogApp) -> Vec<String> {
    let now = app.feeds.clock.now().unix;
    app.refresh_caller_view(now, false);
    let rows = app.digital.wsjtx.callers.shown.iter();
    rows.map(|row| row.call.clone()).collect()
}

pub(super) fn row<'a>(app: &'a SpLogApp, call: &str) -> &'a CallerRow {
    let rows = app.digital.wsjtx.callers.list.rows();
    rows.iter().find(|row| row.call == call).unwrap()
}

pub(super) fn en(name: Key) -> &'static str {
    tr(name, Language::En)
}

pub(super) fn window(app: &mut SpLogApp, ui: &mut egui::Ui) {
    crate::gui::wsjtx_window::render_wsjtx_window(app, ui.ctx());
}

pub(super) fn draw(
    ctx: &egui::Context,
    app: &mut SpLogApp,
    events: Vec<egui::Event>,
) -> Vec<egui::epaint::ClippedShape> {
    s17g_frame(ctx, app, events, &mut window)
}

pub(super) fn reply_to(id: &str, message: &str) -> WsjtxOutgoing {
    WsjtxOutgoing {
        client_id: id.to_string(),
        packet: wsjtx_proto::encode_reply(&s8_decode(id, message), 0),
    }
}

/// Jeden wiersz na stację, instancję i pasmo; ocena, kraj, lokator i odległość jak w klastrze.
#[tokio::test]
async fn v160_4a_one_row_per_station_with_the_same_rating_as_a_spot() {
    let Station { mut app, _dir, .. } = station();
    let first = ["CQ JA1XX PM95", "CQ DL1AA JO62", "JA1XX K2XX FN31"];
    hear(&mut app, "WSJT-X", 14_074_000, &first);
    hear(&mut app, "WSJT-X", 14_074_000, &["K2XX JA1XX -05"]);
    hear(&mut app, "JTDX", 7_074_000, &["CQ JA1XX PM95"]);
    assert_eq!(app.digital.wsjtx.callers.list.rows().len(), 4);
    let japan = row(&app, "JA1XX");
    assert_eq!(
        japan.doing,
        Doing::InQso {
            with: "K2XX".into()
        }
    );
    assert_eq!(japan.grid.as_deref(), Some("PM95"), "from the earlier CQ");
    assert_eq!(japan.info.country.as_deref(), Some("Japan"));
    let place = japan.info.place.unwrap();
    assert!(
        place.exact && (8_000.0..9_500.0).contains(&place.km),
        "{place:?}"
    );
    for call in ["JA1XX", "DL1AA", "K2XX"] {
        let spot = s9_spot(call, 14_074.0, "FT8");
        let rating = app.spot_rating(&spot);
        assert_eq!(row(&app, call).info.rating, rating, "{call}");
    }
    // Zapisane QSO zmienia ocenę bez nowego dekodu.
    let mut qso = QsoRecord::new("JA1XX", "20m", "FT8");
    qso.qso_date = "20261224".to_string();
    qso.time_on = "115900".to_string();
    qso.dxcc = Some(339);
    qso.gridsquare = Some("PM95".to_string());
    qso.journal_id = Some(app.active_journal.id.clone());
    let write = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&qso));
    write.unwrap();
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_wsjtx();
    let need = row(&app, "JA1XX").info.rating.assessment.need;
    assert_eq!(SpotBadgeKind::from(need), SpotBadgeKind::Worked);
}

/// Nowy kwadrat to osobna informacja: na tym paśmie, a przed wczytaniem dziennika „nieznane”.
#[tokio::test]
async fn v160_4a_a_new_square_is_known_per_band_only_with_the_log() {
    let Station { mut app, _dir, .. } = station();
    let mut qso = QsoRecord::new("JA9ZZ", "20m", "FT8");
    qso.qso_date = "20250101".to_string();
    qso.time_on = "115900".to_string();
    qso.dxcc = Some(339);
    qso.gridsquare = Some("PM95AA".to_string());
    qso.journal_id = Some(app.active_journal.id.clone());
    let write = app
        .services
        .db
        .write_blocking(move |db| db.insert_qso(&qso));
    write.unwrap();
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    hear(
        &mut app,
        "WSJT-X",
        14_074_000,
        &["CQ JA1XX PM95", "CQ JA2XX PM96"],
    );
    hear(&mut app, "JTDX", 7_074_000, &["CQ JA3XX PM95"]);
    let square = |app: &SpLogApp, call: &str| {
        let info = &row(app, call).info;
        (info.square.unwrap().1, info.new_square().is_some())
    };
    assert_eq!(square(&app, "JA1XX"), (Some(SlotStatus::Worked), false));
    assert_eq!(square(&app, "JA2XX"), (Some(SlotStatus::Needed), true));
    assert_eq!(
        square(&app, "JA3XX"),
        (Some(SlotStatus::Needed), true),
        "40 m"
    );

    // Świeże wczytanie z bazy daje to samo co zmiany przyrostowe.
    app.rebuild_awards_full();
    assert!(app.settle_log(SETTLE) && app.settle_needed(SETTLE));
    app.poll_wsjtx();
    assert_eq!(square(&app, "JA1XX"), (Some(SlotStatus::Worked), false));

    app.active_journal.id = "PORTABLE".to_string();
    app.rebuild_awards_full();
    app.poll_wsjtx();
    assert_eq!(square(&app, "JA2XX"), (None, false), "the log is loading");
}

/// CQ skierowane do kogoś innego jest oznaczone, a odpowiedzieć i tak można.
#[tokio::test]
async fn v160_4a_a_directed_cq_is_marked_and_still_answered() {
    let Station {
        mut app, mut rx, ..
    } = station();
    let heard = ["CQ NA JA1XX PM95", "CQ EU JA2XX PM96", "CQ DX DL1AA JO62"];
    hear(&mut app, "WSJT-X", 14_074_000, &heard);
    let direction = |app: &SpLogApp, call: &str| row(app, call).info.direction;
    assert_eq!(direction(&app, "JA1XX"), Direction::NotForMe);
    assert_eq!(direction(&app, "JA2XX"), Direction::ForMe);
    assert_eq!(
        direction(&app, "DL1AA"),
        Direction::NotForMe,
        "same continent"
    );
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..3 {
        texts = super::map::texts(&draw(&ctx, &mut app, Vec::new()));
    }
    let marked = texts
        .iter()
        .filter(|text| text.contains(en(key::CALLERS_NOT_FOR_ME)));
    assert_eq!(marked.count(), 2, "{texts:?}");
    let number = row(&app, "JA1XX").number;
    app.reply_to_caller(number);
    assert_eq!(s8_sent(&mut rx), [reply_to("WSJT-X", heard[0])]);
}

/// Kliknięcie dotyczy stacji, na której wciśnięto przycisk, choć lista się zmienia.
#[tokio::test]
async fn v160_4a_a_click_in_the_station_list_answers_the_pressed_station() {
    let Station {
        mut app,
        mut rx,
        clock,
        ..
    } = station();
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ DL1AA JO62"]);
    let ctx = egui::Context::default();
    for _ in 0..3 {
        draw(&ctx, &mut app, Vec::new());
    }
    let shapes = draw(&ctx, &mut app, Vec::new());
    let at = s17g_text_rects(&shapes, en(key::WSJTX_REPLY))[0].center();
    draw(&ctx, &mut app, vec![egui::Event::PointerMoved(at)]);
    draw(&ctx, &mut app, vec![s17g_pointer(at, true)]);
    // Nowy kraj byłby pierwszy, a dawna stacja ucichła.
    clock.advance(400);
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    let shapes = draw(&ctx, &mut app, Vec::new());
    let lists = |shapes: &[egui::epaint::ClippedShape], call: &str| {
        let texts = super::map::texts(shapes);
        texts.iter().any(|text| text.starts_with(call))
    };
    let held = en(key::WSJTX_LIST_HELD);
    assert_eq!(s17g_text_rects(&shapes, held).len(), 1);
    assert!(lists(&shapes, "DL1AA") && !lists(&shapes, "JA1XX"));
    draw(&ctx, &mut app, vec![s17g_pointer(at, false)]);
    assert_eq!(s8_sent(&mut rx), [reply_to("WSJT-X", "CQ DL1AA JO62")]);
    let away = egui::Event::PointerMoved(egui::pos2(1270.0, 890.0));
    draw(&ctx, &mut app, vec![away]);
    let shapes = draw(&ctx, &mut app, Vec::new());
    assert!(lists(&shapes, "JA1XX"), "after the pointer left");
}

/// Każdy filtr mówi, ile stacji ukrył; ukrycie stacji można cofnąć i samo wygasa.
#[tokio::test]
async fn v160_4a_an_empty_list_says_which_filter_hid_what() {
    let Station { mut app, clock, .. } = station();
    let heard = [
        "CQ JA1XX PM95",
        "CQ DL1AA JO62",
        "SP6INA K2XX FN31",
        "K2XX DL9XX RR73",
    ];
    hear(&mut app, "WSJT-X", 14_074_000, &heard);
    hear(&mut app, "JTDX", 7_074_000, &["CQ SP9ABC JO90"]);
    assert_eq!(shown(&mut app).len(), 5);
    let hidden = |app: &mut SpLogApp| {
        shown(app);
        let hidden = app.digital.wsjtx.callers.hidden.clone();
        hidden.into_iter().collect::<Vec<_>>()
    };
    app.config.callers.filter.only_cq = true;
    assert_eq!(hidden(&mut app), [(HiddenBy::OnlyCq, 2)]);
    app.config.callers.filter = CallerFilter::default();
    app.config.callers.filter.calls_me = true;
    assert_eq!(shown(&mut app), ["K2XX"]);
    app.config.callers.filter = CallerFilter::default();
    app.config.callers.filter.program = Some("JTDX".to_string());
    app.config.callers.filter.continent = Some(crate::core::spot_alert::Continent::As);
    assert_eq!(
        hidden(&mut app),
        [(HiddenBy::Program, 4), (HiddenBy::Continent, 1)]
    );
    app.gui.appearance.language = Language::En;
    let ctx = egui::Context::default();
    let mut texts = Vec::new();
    for _ in 0..3 {
        texts = super::map::texts(&draw(&ctx, &mut app, Vec::new()));
    }
    let all = texts.join("\n");
    assert!(all.contains(en(key::CALLERS_ALL_HIDDEN)), "{all}");
    assert!(all.contains("Continent: 1"), "{all}");

    // Bez list LoTW i eQSL AG ich filtry niczego nie ukrywają.
    app.config.callers.filter = CallerFilter::default();
    app.config.callers.filter.lotw = true;
    app.config.callers.filter.eqsl_ag = true;
    assert_eq!(shown(&mut app).len(), 5);
    app.config.callers.filter = CallerFilter::default();

    app.hide_caller("JA1XX", Some(NOON + 3600));
    app.hide_caller("DL1AA", None);
    assert_eq!(hidden(&mut app), [(HiddenBy::Operator, 2)]);
    app.config.callers.show("DL1AA");
    assert_eq!(hidden(&mut app), [(HiddenBy::Operator, 1)]);
    clock.advance(3600);
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    assert_eq!(shown(&mut app), ["JA1XX"], "the hour has passed");
}

/// Stacja, której nie słychać, znika po ustawionym czasie, a `Clear` w WSJT-X jej nie usuwa.
#[tokio::test]
async fn v160_4a_silent_stations_leave_after_the_chosen_time() {
    let Station { mut app, clock, .. } = station();
    app.config.callers.max_age_minutes = 2;
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    clock.advance(100);
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ DL1AA JO62"]);
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Clear {
            id: "WSJT-X".into(),
        }],
    );
    assert_eq!(shown(&mut app).len(), 2);
    clock.advance(30);
    app.poll_wsjtx();
    assert_eq!(shown(&mut app), ["DL1AA"]);
    s8_feed(
        &mut app,
        vec![WsjtxMessage::Close {
            id: "WSJT-X".into(),
        }],
    );
    assert!(app.digital.wsjtx.callers.list.rows().is_empty());
}

/// „Słyszy mnie” to zgłoszenie z tego samego pasma z ostatniej godziny.
#[tokio::test]
async fn v160_4a_the_list_says_who_hears_me_on_this_band() {
    let Station { mut app, clock, .. } = station();
    app.config.data_sources.psk_reception = true;
    app.config.world_map.heard = true;
    app.poll_hearing();
    let at = |mut report: crate::core::hearing::Heard, at: i64, hz: u64| {
        (report.at, report.frequency_hz) = (at, hz);
        report
    };
    let heard = vec![
        at(psk("JA1XX", "SP6INA", "PM95"), NOON - 60, 14_075_000),
        at(psk("DL1AA", "SP6INA", "JO62"), NOON - 60, 7_075_000),
    ];
    app.accept_reports(reports("SP6INA", heard), NOON);
    hear(
        &mut app,
        "WSJT-X",
        14_074_000,
        &["CQ JA1XX PM95", "CQ DL1AA JO62"],
    );
    let hears = |app: &mut SpLogApp| -> Vec<String> {
        shown(app);
        let rows = app.digital.wsjtx.callers.shown.iter();
        let hearing = rows.filter(|row| row.info.hears_me.is_some());
        hearing.map(|row| row.call.clone()).collect()
    };
    assert_eq!(hears(&mut app), ["JA1XX"]);
    clock.advance(3600);
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    assert_eq!(hears(&mut app), Vec::<String>::new(), "an hour ago");
}

fn toasts(app: &mut SpLogApp) -> Vec<String> {
    let toasts = std::mem::take(&mut app.gui.chrome.toasts);
    crate::media::sounds::played::take();
    toasts.iter().map(|toast| toast.message.clone()).collect()
}

/// Alert „woła mnie” ma osobny przełącznik, przychodzi raz i niczego nie nadaje.
#[tokio::test]
async fn v160_4a_a_station_calling_me_raises_one_alert_and_no_transmission() {
    let Station {
        mut app, mut rx, ..
    } = station();
    let when = AlertConditions {
        calls_me: true,
        ..AlertConditions::default()
    };
    super::spot_alerts::only_rule(&mut app, when);
    let calling = ["SP6INA JA1XX PM95", "SP6INA JA1XX -05"];
    hear(&mut app, "WSJT-X", 14_074_000, &calling);
    assert_eq!(toasts(&mut app), Vec::<String>::new(), "off by default");
    app.config.callers.alerts = true;
    for _ in 0..200 {
        hear(&mut app, "WSJT-X", 14_074_000, &calling);
        hear(&mut app, "WSJT-X", 14_074_000, &["CQ DL1AA JO62"]);
    }
    let shown = toasts(&mut app);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains("JA1XX is calling you"), "{shown:?}");
    assert_eq!(s8_sent(&mut rx), Vec::<WsjtxOutgoing>::new());
    let starter = StarterRule::CallsMe.rule();
    assert!(starter.when.calls_me && !starter.enabled);
}

/// Nowy kraj z dekodu alarmuje bez listy spotów, a gdy działają obie drogi — raz.
#[tokio::test]
async fn v160_4a_one_decode_never_raises_two_alerts() {
    use crate::cluster::aggregator::SpotSource;
    for spots in [false, true] {
        let Station { mut app, .. } = station();
        let when = AlertConditions {
            sources: vec![SpotSource::Wsjtx],
            ..AlertConditions::default()
        };
        super::spot_alerts::only_rule(&mut app, when);
        app.config.callers.alerts = true;
        app.config.cluster_spots.wsjtx_cq_spots = spots;
        hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
        assert_eq!(toasts(&mut app).len(), 1, "spots: {spots}");
        assert_eq!(app.cluster.spots.len(), usize::from(spots));
        // Ta sama stacja dalej w łączności.
        hear(&mut app, "WSJT-X", 14_074_000, &["K2XX JA1XX -05"]);
        assert_eq!(toasts(&mut app).len(), 0, "spots: {spots}");
    }
}

/// Lista eQSL AG: brak to „nieznane”, dobry plik zmienia listę stacji, klaster i reguły, a strona
/// błędu go nie zastępuje.
#[tokio::test]
async fn v160_4a_the_eqsl_ag_list_is_used_everywhere_and_a_bad_file_never_replaces_it() {
    let Station { mut app, .. } = station();
    hear(
        &mut app,
        "WSJT-X",
        14_074_000,
        &["CQ JA1XX PM95", "CQ DL1AA JO62"],
    );
    super::spot_alerts::settle_lotw(&mut app);
    assert_eq!(
        app.cluster.alerts.eqsl_ag.error(),
        Some(&LotwListError::Missing)
    );
    assert_eq!(app.ag_text("JA1XX"), "?");
    assert!(app.ag_list_text().1, "a warning");
    app.config.cluster_spots.eqsl_ag_only = true;
    assert!(
        !app.hides_without_ag("DL1AA"),
        "nothing is hidden without the list"
    );

    let path = app.database_dir().join(crate::core::eqsl_ag::FILE_NAME);
    let list = "List of AG members as of 25-Dec-2026 11:15 UTC - Dated\r\n\
                ja1xx, 2026-12-01\r\nK1AA, 0000-00-00\r\nSP9ABC, 2020-05-06\r\n";
    DatabaseUpdater::store_eqsl_ag(&path, list.as_bytes()).unwrap();
    app.online
        .sync_effect_tx
        .send(SyncEffect::ReloadEqslAg)
        .unwrap();
    app.poll_online_sync_logs();
    super::spot_alerts::settle_lotw(&mut app);
    app.poll_wsjtx();
    assert_eq!(
        row(&app, "JA1XX").info.eqsl_ag.map(|ag| ag.base_call),
        Some(false)
    );
    assert_eq!((app.ag_text("JA1XX"), app.ag_text("DL1AA")), ("✔", "—"));
    assert!(app.ag_line("JA1XX").unwrap().contains("2026-12-01"));
    assert!(
        app.ag_list_text().0.contains("2026-12-25"),
        "the date of the list"
    );
    assert!(app.hides_without_ag("DL1AA") && !app.hides_without_ag("JA1XX"));
    app.config.callers.filter.eqsl_ag = true;
    assert_eq!(shown(&mut app), ["JA1XX"]);

    let when = AlertConditions {
        eqsl_ag: Some(AgCondition::default()),
        ..AlertConditions::default()
    };
    let spot = |call| super::spot_alerts::heard(call, 14_010.0, "CW");
    let now = super::spot_alerts::now();
    assert_eq!(app.unmet_conditions(&when, &spot("JA1XX"), now), []);
    assert_eq!(app.unmet_conditions(&when, &spot("DL1AA"), now).len(), 1);

    let refused = DatabaseUpdater::store_eqsl_ag(&path, b"<html>error 503</html>\n");
    assert!(refused.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), list);
    std::fs::write(&path, "<html>\n").unwrap();
    app.cluster.alerts.eqsl_ag.reload();
    super::spot_alerts::settle_lotw(&mut app);
    assert!(app.cluster.alerts.eqsl_ag.error().is_some());
    assert_eq!(app.ag_text("JA1XX"), "✔", "the good list still works");
}

/// Powtórzone dekody (`Replay`) zapełniają listę z dawną godziną; stare nie wracają.
#[tokio::test]
async fn v160_4a_replayed_decodes_get_their_own_time() {
    let Station { mut app, .. } = station();
    app.config.callers.alerts = true;
    let replayed = |message: &str, minutes: u32| {
        let mut decode = s8_decode("WSJT-X", message);
        decode.is_new = false;
        decode.time_ms -= minutes * 60_000;
        WsjtxMessage::Decode(decode)
    };
    let feed = vec![
        s8_status("WSJT-X", 14_074_000),
        replayed("CQ JA1XX PM95", 3),
        replayed("CQ K2XX FN31", 30),
    ];
    s8_feed(&mut app, feed);
    assert_eq!(shown(&mut app), ["JA1XX"]);
    assert_eq!(row(&app, "JA1XX").last_at, NOON - 180);
    assert_eq!(toasts(&mut app), Vec::<String>::new());
}

/// Kolumny, kolejność i filtry są w konfiguracji; plik sprzed zmiany daje ustawienia domyślne, a
/// kolumna z nowszej wersji niczego nie psuje.
#[test]
fn v160_4a_the_list_settings_are_saved() {
    let mut value = serde_json::to_value(AppConfig::default()).unwrap();
    value.as_object_mut().unwrap().remove("callers");
    let mut config: AppConfig = serde_json::from_value(value).unwrap();
    assert_eq!(config.callers, CallerSettings::default());
    assert!(!config.callers.alerts);
    config.callers.move_column(CallerColumn::Lotw, false);
    config.callers.show_column(CallerColumn::Azimuth, false);
    config.callers.sort_by(CallerColumn::Snr);
    let saved = serde_json::to_string(&config).unwrap();
    let again: AppConfig = serde_json::from_str(&saved).unwrap();
    assert_eq!(again.callers, config.callers);
}

/// Przycisk nagłówka sortuje, a czytnik ekranu zna kolejność i stację każdego przycisku.
#[tokio::test]
async fn v160_4a_the_station_list_is_named_for_a_screen_reader() {
    let Station { mut app, .. } = station();
    hear(
        &mut app,
        "WSJT-X",
        14_074_000,
        &["CQ JA1XX PM95", "CQ DL1AA JO62"],
    );
    let ctx = egui::Context::default();
    let tree = v150_settle(&ctx, &mut app, window);
    assert_eq!(tree.unnamed_controls(), Vec::<String>::new());
    let names = tree.names_with_role(egui::accesskit::Role::Button);
    let of = |call: &str| {
        names
            .iter()
            .filter(|name| name.contains(en(key::WSJTX_REPLY)) && name.contains(call))
            .count()
    };
    assert_eq!((of("JA1XX"), of("DL1AA")), (1, 1), "{names:?}");
    let sorted = en(key::CALLERS_SORTED_UP);
    assert!(names.iter().any(|name| name.contains(sorted)), "{names:?}");
}

/// Paczka 100 dekodów: jedna ocena na stację i jedno ułożenie listy, potem żadnego bez zmian.
#[tokio::test]
async fn v160_4a_a_batch_of_decodes_is_rated_and_sorted_once() {
    let Station { mut app, .. } = station();
    app.config.callers.alerts = true;
    let ctx = egui::Context::default();
    for _ in 0..3 {
        draw(&ctx, &mut app, Vec::new());
    }
    let rated = app.cluster.badge_cache.len();
    for (n, id) in ["WSJT-X", "WSJT-X - 2", "JTDX"].into_iter().enumerate() {
        let calls: Vec<String> = (0..34)
            .map(|k| format!("CQ JA{n}{}{} PM95", letter(k / 26), letter(k)))
            .collect();
        let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
        hear(&mut app, id, 14_074_000, &calls);
    }
    assert_eq!(app.digital.wsjtx.callers.list.rows().len(), 102);
    assert_eq!(
        app.cluster.badge_cache.len() - rated,
        102,
        "one rating each"
    );
    let before = app.digital.wsjtx.callers.rebuilds;
    let shapes = draw(&ctx, &mut app, Vec::new());
    assert_eq!(app.digital.wsjtx.callers.rebuilds, before + 1);
    let drawn = s17g_text_rects(&shapes, en(key::WSJTX_REPLY)).len();
    assert!((1..60).contains(&drawn), "only visible rows: {drawn}");
    for _ in 0..5 {
        app.poll_wsjtx();
        draw(&ctx, &mut app, Vec::new());
    }
    assert_eq!(app.digital.wsjtx.callers.rebuilds, before + 1, "no change");
}

fn letter(n: u32) -> char {
    char::from(b'A' + (n % 26) as u8)
}

/// Widok „Stacje” jest domyślny, a „Dekody” zostają pod ręką.
#[tokio::test]
async fn v160_4a_stations_are_the_default_view() {
    let Station { mut app, .. } = station();
    assert_eq!(app.digital.wsjtx.callers.view, WsjtxView::Stations);
    app.services.prefix_matcher.replace_rules_from(prefixes());
    hear(&mut app, "WSJT-X", 14_074_000, &["CQ JA1XX PM95"]);
    let ctx = egui::Context::default();
    for (view, message) in [(WsjtxView::Stations, 0), (WsjtxView::Decodes, 1)] {
        app.digital.wsjtx.callers.view = view;
        let mut shapes = Vec::new();
        for _ in 0..3 {
            shapes = draw(&ctx, &mut app, Vec::new());
        }
        let texts = s17g_text_rects(&shapes, "CQ JA1XX PM95").len();
        assert_eq!(texts, message, "{view:?}");
    }
}
