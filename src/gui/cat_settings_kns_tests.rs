// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Logowanie do radia Kenwood w sieci (`v1.6.0`, `5B`, ustalenie H). Radio-atrapa słucha na
//! `127.0.0.1`.

use super::*;
use crate::cat::frame_log::FrameLogRegistry;
use crate::cat::rig::LoginProblem;
use crate::cat::runtime::CatRuntime;
use crate::core::cat_config::KnsLogins;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const USER: &str = "konto5Bx";
const PASS: &str = "haslo5Bz";
const BOTH: [&str; 2] = ["TS-890S", "TS-990S"];

/// Radio z siecią: przyjmuje jedno hasło i zapamiętuje każde logowanie.
struct Radio {
    port: u16,
    logins: Arc<Mutex<Vec<String>>>,
    password: Arc<Mutex<String>>,
    /// Radio zrywa wszystkie połączenia.
    drop_all: Arc<tokio::sync::Notify>,
}

impl Radio {
    async fn start(model: &str) -> Self {
        let utf16 = model.contains("990");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let radio = Self {
            port: listener.local_addr().unwrap().port(),
            logins: Arc::default(),
            password: Arc::new(Mutex::new(PASS.to_string())),
            drop_all: Arc::default(),
        };
        let (logins, password) = (Arc::clone(&radio.logins), Arc::clone(&radio.password));
        let drop_all = Arc::clone(&radio.drop_all);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (logins, password) = (Arc::clone(&logins), Arc::clone(&password));
                let drop_all = Arc::clone(&drop_all);
                tokio::spawn(async move {
                    let mut buffer = [0_u8; 512];
                    loop {
                        let read = tokio::select! {
                            read = socket.read(&mut buffer) => read,
                            () = drop_all.notified() => return,
                        };
                        let Ok(n @ 1..) = read else {
                            return;
                        };
                        let text: String = buffer[..n]
                            .iter()
                            .filter(|b| **b != 0)
                            .map(|b| *b as char)
                            .collect();
                        let mut reply = String::new();
                        for frame in text.split_inclusive(';') {
                            let frame = frame.trim();
                            reply += &answer(frame, &logins, &password);
                        }
                        let bytes = if utf16 {
                            reply.encode_utf16().flat_map(u16::to_le_bytes).collect()
                        } else {
                            reply.clone().into_bytes()
                        };
                        if socket.write_all(&bytes).await.is_err() || reply == "##ID0;" {
                            return;
                        }
                    }
                });
            }
        });
        radio
    }

    fn logins(&self) -> usize {
        self.logins.lock().unwrap().len()
    }
}

fn answer(frame: &str, logins: &Mutex<Vec<String>>, password: &Mutex<String>) -> String {
    match frame {
        "" => String::new(),
        "##CN;" => "##CN1;".into(),
        login if login.starts_with("##ID") => {
            logins.lock().unwrap().push(login.to_string());
            let right = login.ends_with(&format!("{};", password.lock().unwrap()));
            format!("##ID{};", u8::from(right))
        }
        "FA;" => "FA00014074000;".into(),
        "ID;" => "ID024;".into(),
        "AI2;" => "AI2;".into(),
        _ => "?;".into(),
    }
}

fn rig(id: &str, model: &str, port: u16) -> RigConfig {
    RigConfig {
        id: RigId::new(id).unwrap(),
        enabled: true,
        display_name: id.to_uppercase(),
        poll_interval_ms: 50,
        command_timeout_ms: 4000,
        backend: RigBackendConfig::Kenwood(KenwoodBackendConfig {
            transport: KenwoodTransportConfig::Lan {
                host: "127.0.0.1".into(),
                port,
            },
            model: model.into(),
        }),
    }
}

fn login(password: &str) -> KnsLogin {
    KnsLogin {
        account: USER.into(),
        password: password.into(),
    }
}

fn station(rigs: Vec<RigConfig>) -> CatStationConfig {
    CatStationConfig {
        active_rx: Some(RigTargetConfig::rig_only(rigs[0].id.clone())),
        rigs,
        ..CatStationConfig::default()
    }
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what}");
}

fn ready(runtime: &CatRuntime, id: &RigId) -> bool {
    let snapshot = runtime.snapshot();
    let rig = snapshot.rigs.get(id);
    rig.is_some_and(|rig| rig.lifecycle == RigServiceState::Ready)
}

/// Ustalenie H: konto i hasło z ustawień docierają do radia, a trzy powody niepowodzenia są
/// rozróżnione.
#[tokio::test]
async fn v160_5b_kns_login_reaches_the_radio_and_failures_differ() {
    for model in BOTH {
        let radio = Radio::start(model).await;
        let rig = rig("kns", model, radio.port);
        let probe =
            async |login: Option<&KnsLogin>| RigProbeRunner::probe_with_login(&rig, login).await;
        assert!(probe(Some(&login(PASS))).await.is_ok(), "{model}");
        let sent = radio.logins.lock().unwrap()[0].clone();
        assert!(sent.ends_with(&format!("{USER}{PASS};")), "{model}: {sent}");

        let refused = probe(Some(&login("zlehaslo"))).await.unwrap_err();
        assert_eq!(refused.login_problem(), Some(LoginProblem::Refused));
        let empty = KnsLogin::default();
        for none in [None, Some(&empty)] {
            let required = probe(none).await.unwrap_err();
            assert_eq!(required.login_problem(), Some(LoginProblem::Required));
        }
        assert_eq!(radio.logins(), 2, "{model}: no login without an account");

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let offline_rig = self::rig("kns", model, port);
        let right = login(PASS);
        let offline = RigProbeRunner::probe_with_login(&offline_rig, Some(&right));
        let offline = offline.await.unwrap_err();
        assert!(matches!(offline, RigError::Connect { .. }), "{offline:?}");
        let texts = [&refused, &offline, &probe(None).await.unwrap_err()];
        let texts = texts.map(|e| e.msg().text(Language::Pl));
        assert!(texts[0] != texts[1] && texts[1] != texts[2] && texts[0] != texts[2]);
    }
}

/// Odrzucone logowanie nie powtarza się w kółko: ani na starcie, ani po zerwaniu sesji.
#[tokio::test]
async fn v160_5b_a_refused_login_is_not_repeated() {
    let radio = Radio::start("TS-890S").await;
    let config = station(vec![rig("kns", "TS-890S", radio.port)]);
    let id = config.rigs[0].id.clone();
    let start = async |password: &str| {
        let logins = KnsLogins::from([(id.clone(), login(password))]);
        CatRuntime::start_with_logins(&config, logins, FrameLogRegistry::default())
            .await
            .unwrap()
    };
    let refused = |runtime: &CatRuntime| {
        let snapshot = runtime.snapshot();
        let rig = snapshot.rigs.get(&id);
        rig.is_some_and(|rig| rig.login_problem == Some(LoginProblem::Refused))
    };
    let mut runtime = start("zlehaslo").await;
    until("refused at start", || refused(&runtime)).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(radio.logins(), 1);
    runtime.shutdown(Duration::from_secs(1)).await.unwrap();

    // Hasło zmienione w radiu podczas pracy: jedna próba po zerwaniu sesji i koniec.
    let mut runtime = start(PASS).await;
    until("connected", || ready(&runtime, &id)).await;
    *radio.password.lock().unwrap() = "zmienione".into();
    radio.drop_all.notify_waiters();
    until("refused after the session broke", || refused(&runtime)).await;
    let tried = radio.logins();
    assert_eq!(tried, 3);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(radio.logins(), tried);
    runtime.shutdown(Duration::from_secs(1)).await.unwrap();
}

/// Zmiana hasła łączy ponownie tylko to radio, a zmiana czegokolwiek innego całość.
#[tokio::test]
async fn v160_5b_a_new_password_reconnects_only_its_radio() {
    let radios = [Radio::start("TS-890S").await, Radio::start("TS-990S").await];
    let mut app = gui_test_app();
    let config = station(vec![
        rig("one", "TS-890S", radios[0].port),
        rig("two", "TS-990S", radios[1].port),
    ]);
    let ids: Vec<RigId> = config.rigs.iter().map(|rig| rig.id.clone()).collect();
    app.config.cat_station = Some(config);
    app.config.kenwood_lan_logins = ids.iter().map(|id| (id.clone(), login(PASS))).collect();
    let ctx = egui::Context::default();
    app.start_cat_service();
    for _ in 0..1000 {
        app.poll_main_async_events(&ctx);
        if ids.iter().all(|id| ready(&app.cat.runtime, id)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(ids.iter().all(|id| ready(&app.cat.runtime, id)));
    assert_eq!(radios.each_ref().map(Radio::logins), [1, 1]);

    *radios[1].password.lock().unwrap() = "nowe5Bzz".into();
    let changed = app.config.kenwood_lan_logins.get_mut(&ids[1]).unwrap();
    changed.password = "nowe5Bzz".into();
    app.apply_saved_cat();
    until("the second radio logs in again", || radios[1].logins() == 2).await;
    until("both radios work", || {
        ids.iter().all(|id| ready(&app.cat.runtime, id))
    })
    .await;
    assert_eq!(radios.each_ref().map(Radio::logins), [1, 2]);
    let rx = app.cat.runtime.snapshot().active_rx;
    assert!(rx.is_some_and(|rx| rx.rig_id() == &ids[0]));

    app.apply_saved_cat();
    until("saving again reconnects all", || {
        radios.each_ref().map(Radio::logins) == [2, 3]
    })
    .await;
    app.stop_cat_service();
}

/// Okno: konto i hasło tylko przy połączeniu sieciowym, z limitem modelu; hasło ukryte;
/// usunięcie radia po zgodzie operatora kasuje jego logowanie, a zmiana nazwy nie.
#[test]
fn v160_5b_the_radio_window_holds_the_login() {
    use crate::gui::a11y::audit::A11yTree;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let mut app = gui_test_app();
    app.gui.appearance.language = Language::En;
    app.gui.windows.show_cat_settings_window = true;
    let config = station(vec![rig("one", "TS-890S", 1), rig("two", "TS-990S", 1)]);
    let ids: Vec<RigId> = config.rigs.iter().map(|rig| rig.id.clone()).collect();
    app.config.cat_station = Some(config);
    app.config.kenwood_lan_logins = ids.iter().map(|id| (id.clone(), login(PASS))).collect();
    app.cat.selected_rig_idx = 1;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let frame = |app: &mut SpLogApp, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 1600.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| render_cat_settings_window(app, ui.ctx()));
        output.textures_delta.clear();
        let update = output.platform_output.accesskit_update.take().unwrap();
        let said = format!("{:?} {update:?}", output.shapes);
        (A11yTree::from_update(&update), said)
    };
    for _ in 0..3 {
        frame(&mut app, Vec::new());
    }
    let (tree, said) = frame(&mut app, Vec::new());
    assert!(!said.contains(PASS));
    let texts = tree.label_texts().join("\n");
    assert!(texts.contains("up to 8 characters"), "{texts}");
    assert!(tree.has_label("Show: KNS password"));

    let station = app.config.cat_station.as_mut().unwrap();
    station.rigs[1].display_name = "Nowa nazwa".into();
    let second = Some(RigTargetConfig::rig_only(ids[1].clone()));
    (station.active_rx, station.active_tx) = (second.clone(), second);
    app.config
        .kenwood_lan_logins
        .get_mut(&ids[1])
        .unwrap()
        .password = "za-dlugie".into();
    let (tree, _) = frame(&mut app, Vec::new());
    assert!(tree.label_texts().join("\n").contains("⚠"));
    assert_eq!(app.config.kenwood_lan_logins.len(), 2);

    let (tree, _) = frame(&mut app, Vec::new());
    frame(&mut app, tree.click_events("Delete"));
    let (tree, _) = frame(&mut app, Vec::new());
    assert_eq!(app.config.kenwood_lan_logins.len(), 2, "only a question");
    frame(&mut app, tree.click_events("Remove the radio"));
    let left = app.config.cat_station.as_ref().unwrap();
    assert_eq!(left.rigs.len(), 1);
    let rx = left.active_rx.as_ref().map(|rx| &rx.rig_id);
    assert_eq!((rx, &left.active_tx), (Some(&ids[0]), &None));
    left.validate().unwrap();
    assert_eq!(
        app.config.kenwood_lan_logins.keys().collect::<Vec<_>>(),
        [&ids[0]]
    );
}

/// Niezmiennik 5: hasła nie ma w pliku konfiguracji, w diagnostyce, w raporcie ani w `Debug`.
/// Log programu przeszukuje `tests/cat_v160_kns_log.rs`.
#[tokio::test]
async fn v160_5b_the_kns_password_stays_in_the_secret_store() {
    use crate::cat::diagnostics_report::{ReportInput, build_report};
    use crate::core::credentials::tests::FakeStore;
    use crate::core::profile_links::{CatSettings, NamedSet};
    use crate::core::station::AppConfig;
    for model in BOTH {
        let radio = Radio::start(model).await;
        let mut config = gui_test_app().config.clone();
        config.cat_station = Some(station(vec![rig("kns", model, radio.port)]));
        let id = RigId::new("kns").unwrap();
        config.kenwood_lan_logins.insert(id.clone(), login(PASS));
        let mut other = CatSettings::of(&config);
        other
            .kenwood_lan_logins
            .insert(id.clone(), login("inne5Bzz"));
        config.station_sets.cat.push(NamedSet {
            name: "Teren".into(),
            settings: other,
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("station_config.json");
        let store = FakeStore::default();
        config.save_with_store(&path, &store).unwrap();
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(file.contains(USER), "the account is in the file");
        let loaded = AppConfig::load_with_store(&path, &store).unwrap();
        assert_eq!(loaded.kenwood_lan_logins, config.kenwood_lan_logins);
        assert_eq!(
            loaded.station_sets, config.station_sets,
            "each set has its own"
        );

        let registry = FrameLogRegistry::default();
        registry.set_enabled(true);
        let station = loaded.cat_station.clone().unwrap();
        let logins = loaded.kenwood_lan_logins.clone();
        let runtime = CatRuntime::start_with_logins(&station, logins, registry.clone());
        let mut runtime = runtime.await.unwrap();
        until("connected", || ready(&runtime, &id)).await;
        let hub = runtime.snapshot();
        let frames = registry.snapshot();
        let redactor = crate::core::crash_report::Redactor::new(Vec::new(), None);
        let input = ReportInput {
            identity: crate::core::build_info::BuildIdentity::current(),
            os: "Linux".into(),
            generated_utc: jiff::Timestamp::UNIX_EPOCH,
            rigs: &station.rigs,
            hub: &hub,
            frames: &frames,
        };
        let report = build_report(&input, &redactor);
        let frames = format!("{frames:?}");
        assert!(frames.contains("##CN"), "the login was recorded");
        let debug = format!("{loaded:?} {:?} {hub:?}", loaded.kenwood_lan_logins);
        for (place, text) in [
            ("file", file),
            ("report", report),
            ("frames", frames),
            ("Debug", debug),
        ] {
            for secret in [PASS, "inne5Bzz"] {
                assert!(!text.contains(secret), "{model}: {place}");
            }
        }
        runtime.shutdown(Duration::from_secs(1)).await.unwrap();
    }
}

/// CI na `5b5a020`: bez Hamliba okno dostaje wskazówkę instalacji i „Zapisz” wypadał poza
/// ekran. Przyciski są widoczne zawsze: z Hamlibem, bez niego, w każdym języku i na małym
/// ekranie, a powód odmowy zapisu stoi obok nich.
#[test]
fn v160_5b_save_is_visible_without_hamlib_and_on_a_small_screen() {
    use crate::cat::hamlib_tools::{DaemonLookup, DaemonLookupKey, DaemonProbe};
    use crate::gui::a11y::audit::A11yTree;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _guard = runtime.enter();
    let installed = DaemonLookup {
        rigctld: Some("/usr/bin/rigctld".into()),
        rotctld: Some("/usr/bin/rotctld".into()),
        flatpak: false,
    };
    let hamlib = RigConfig {
        backend: RigBackendConfig::Hamlib(HamlibBackendConfig::default()),
        ..rig("hamlib", "TS-890S", 1)
    };
    for lookup in [DaemonLookup::default(), installed] {
        // Ostatnie trzy: najmniejsze okno, 1366×768 i 1024×600 przy tekście 150%.
        for screen in [
            egui::vec2(1024.0, 600.0),
            egui::vec2(1920.0, 1080.0),
            egui::vec2(540.0, 520.0),
            egui::vec2(910.0, 512.0),
            egui::vec2(682.0, 400.0),
        ] {
            for lang in Language::ALL {
                let mut app = gui_test_app();
                app.gui.appearance.language = lang;
                app.gui.windows.show_cat_settings_window = true;
                let mut station = station(vec![hamlib.clone()]);
                station.active_rx = Some(RigTargetConfig::rig_only(RigId::new("obce").unwrap()));
                app.config.cat_station = Some(station);
                let key = DaemonLookupKey::new(
                    &app.config.cat_hamlib_source,
                    &app.config.cat_custom_rigctld_path,
                );
                app.cat.hamlib.daemons = DaemonProbe::with_result(key, lookup.clone());
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, screen);
                let frame = |app: &mut SpLogApp, events: Vec<egui::Event>| {
                    let input = egui::RawInput {
                        screen_rect: Some(bounds),
                        events,
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        render_cat_settings_window(app, ui.ctx());
                    });
                    output.textures_delta.clear();
                    let update = output.platform_output.accesskit_update.take().unwrap();
                    (A11yTree::from_update(&update), output.shapes)
                };
                for _ in 0..4 {
                    frame(&mut app, Vec::new());
                }
                let (tree, shapes) = frame(&mut app, Vec::new());
                for label in [key::BTN_SAVE, key::BTN_CLOSE] {
                    let label = tr(label, lang);
                    let seen = shapes.iter().any(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            let place = text.galley.rect.translate(text.pos.to_vec2());
                            bounds.intersect(clipped.clip_rect).contains_rect(place)
                        }
                        _ => false,
                    });
                    assert!(seen, "{lang:?} {screen} {label} {lookup:?}");
                }
                frame(&mut app, tree.click_events(tr(key::BTN_SAVE, lang)));
                for _ in 0..3 {
                    frame(&mut app, Vec::new());
                }
                let (_, shapes) = frame(&mut app, Vec::new());
                let refusal = tr(key::CAT_SETTINGS_VALIDATION_FAILED, lang);
                let shown = shapes.iter().any(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => {
                        let place = text.galley.rect.translate(text.pos.to_vec2());
                        text.galley.text().starts_with(&format!("⚠ {refusal}"))
                            && !text.galley.elided
                            && bounds.intersect(clipped.clip_rect).contains_rect(place)
                    }
                    _ => false,
                });
                assert!(shown, "the whole reason: {lang:?} {screen}");
                assert!(app.gui.windows.show_cat_settings_window, "nothing is saved");
            }
        }
    }
}
