// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Telegrafia z okna (`v1.6.0` 7A): klucz nadaje przez radio stacji, a blokada i limit czasu
//! obejmują cały tekst. `rigctld` to gniazdo testowe na `127.0.0.1`.

use super::*;
use crate::cat::config::{CatStationConfig, HamlibConfig, RigBackendConfig, RigConfig};
use crate::cat::cw_keyer::CwKeyerKind;
use crate::cat::routing::{RigId, RigTarget};
use crate::cat::test_support::scripted_station;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// `rigctld`, który przyjmuje wszystko; zapisuje polecenia.
async fn rigctld() -> (u16, Arc<Mutex<Vec<String>>>) {
    rigctld_with(true).await
}

/// Jak [`rigctld`]; `answers_stop`: czy odpowiada na `\stop_morse`.
async fn rigctld_with(answers_stop: bool) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (reader, mut writer) = stream.into_split();
            let mut line = String::new();
            let _ = BufReader::new(reader).read_line(&mut line).await;
            log.lock().unwrap().push(line.trim().to_string());
            if !answers_stop && line.starts_with("\\stop_morse") {
                continue;
            }
            let _ = writer.write_all(b"RPRT 0\n").await;
        }
    });
    (port, seen)
}

fn hamlib_rig(id: &RigId, port: u16) -> RigConfig {
    RigConfig {
        id: id.clone(),
        enabled: true,
        display_name: id.to_string(),
        backend: RigBackendConfig::Hamlib(HamlibConfig {
            host: "127.0.0.1".to_string(),
            port,
            auto_start_rigctld: false,
            rig_model: "1".to_string(),
            serial_port: String::new(),
            baud_rate: 9600,
            hamlib_source: "bundled".to_string(),
            custom_rigctld_path: String::new(),
        }),
        poll_interval_ms: 200,
        command_timeout_ms: 1500,
    }
}

async fn wait_for(log: &Mutex<Vec<String>>, entry: &str) -> bool {
    for _ in 0..300 {
        if log.lock().unwrap().iter().any(|line| line == entry) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

/// Klucz Hamlib nadaje przez radio aktywne w stacji, a nie przez adres z dawnych ustawień.
#[tokio::test]
async fn v160_the_hamlib_keyer_uses_the_radio_of_the_station() {
    let (port_a, seen_a) = rigctld().await;
    let (port_b, seen_b) = rigctld().await;
    let (runtime, rigs) = scripted_station(&["rig-a", "rig-b"]).await;
    let mut app = qso_form_test_app();
    app.cat.runtime = runtime;
    app.config.cat_station = Some(CatStationConfig {
        rigs: vec![
            hamlib_rig(&rigs[0].0, port_a),
            hamlib_rig(&rigs[1].0, port_b),
        ],
        ..Default::default()
    });
    // Okno ustawień zostawia w dawnych polach adres ostatnio zapisanego radia.
    app.config.cat_host = "127.0.0.1".to_string();
    app.config.cat_port = port_b;
    app.config.cw.keyer.kind = CwKeyerKind::Hamlib;
    app.config.cw.keyer.wpm = 24;
    app.ptt.gates = s17a_open_gates();
    app.connect_cw_keyer();
    assert!(wait_for(&seen_a, "L KEYSPD 24").await);
    app.send_cw("CQ");
    assert!(wait_for(&seen_a, "b CQ").await);
    assert_eq!(*seen_b.lock().unwrap(), Vec::<String>::new());

    // Po zmianie aktywnego radia tekst nie idzie już do poprzedniego.
    app.abort_cw();
    app.cat
        .runtime
        .set_active_rx(RigTarget::rig_only(rigs[1].0.clone()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.poll_cw_keyer();
    app.send_cw("TU");
    assert!(wait_for(&seen_b, "L KEYSPD 24").await, "reconnected");
    app.send_cw("TU");
    assert!(wait_for(&seen_b, "b TU").await);
    assert!(!seen_a.lock().unwrap().contains(&"b TU".to_string()));
}

/// Klucz na linii portu, który niczego nie włącza.
fn line_keyer(app: &mut SpLogApp) {
    let settings = crate::cat::cw_keyer::CwKeyerSettings {
        kind: CwKeyerKind::SerialDtr,
        ..app.config.cw.keyer.clone()
    };
    let keyer = crate::cat::cw_keyer::spawn_line_keyer(V141NoLines, settings);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(keyer);
    app.ptt.gates = s17a_open_gates();
    app.gui.appearance.language = crate::core::i18n::Language::En;
}

fn shown(app: &SpLogApp) -> Vec<String> {
    let toasts = app.gui.chrome.toasts.iter();
    toasts.map(|toast| toast.message.clone()).collect()
}

/// Tekst dłuższy niż limit czasu: ostrzeżenie przed nadaniem, a po limicie koniec nadawania.
#[tokio::test(start_paused = true)]
async fn v160_a_text_over_the_time_limit_warns_first_and_is_stopped() {
    let mut app = qso_form_test_app();
    app.config.cw.keyer.wpm = 5;
    app.config.cw.keyer.standalone_key = true;
    line_keyer(&mut app);
    // 20 słów przy 5 słowach na minutę to prawie 4 minuty, a limit to 3.
    app.send_cw(&"PARIS ".repeat(20));
    let warning = "The CW text will take about 3:58, and the transmit time limit is 3:00. The \
                   program will stop the transmission after that time.";
    assert_eq!(shown(&app), [warning]);
    tokio::time::sleep(Duration::from_secs(179)).await;
    app.poll_cw_keyer();
    let left = |app: &SpLogApp| app.gui.dialogs.cw_terminal_dialog.buffer.queued_text.len();
    assert!(left(&app) > 0, "still keying");
    tokio::time::sleep(Duration::from_secs(2)).await;
    app.poll_cw_keyer();
    assert_eq!(left(&app), 0);
    let stopped = "CW transmission stopped after 3:00: the transmit time limit has passed. The \
                   rest of the text was not transmitted.";
    assert!(shown(&app).iter().any(|text| text == stopped));
}

/// Tekst dłuższy niż dozwolone nadawanie jest odrzucony z powodem.
#[tokio::test]
async fn v160_a_text_longer_than_allowed_is_refused_with_the_reason() {
    let (runtime, rigs) = scripted_station(&["rig-a"]).await;
    let mut app = qso_form_test_app();
    app.cat.runtime = runtime;
    app.config.cw.keyer.wpm = 5;
    line_keyer(&mut app);
    app.send_cw("CQ ");
    app.send_cw(&"PARIS ".repeat(100));
    let reason = "The CW text was not transmitted: with the text still waiting it would take \
                  longer than 15 min. Divide it.";
    assert!(
        shown(&app).iter().any(|text| text == reason),
        "{:?}",
        shown(&app)
    );
    let terminal = &app.gui.dialogs.cw_terminal_dialog;
    assert_eq!(terminal.buffer.queued_text, "CQ ");
    let hub = app.cat.runtime.hub().lock().await;
    assert_eq!(hub.tx_arbiter().cw_lease_rig(), Some(&rigs[0].0));
}

/// `rigctld`, który nie wykonał `\stop_morse`: radio może nadawać dalej, więc drugie czeka.
#[tokio::test]
async fn v160_a_stop_without_an_answer_keeps_the_other_rig_out() {
    let (runtime, rigs) = scripted_station(&["rig-a", "rig-b"]).await;
    let mut app = qso_form_test_app();
    app.cat.runtime = runtime.clone();
    app.ptt.gates = s17a_open_gates();
    app.config.cw.keyer.kind = CwKeyerKind::Hamlib;
    for answers_stop in [false, true] {
        let (port, seen) = rigctld_with(answers_stop).await;
        app.config.cat_station = Some(CatStationConfig {
            rigs: vec![hamlib_rig(&rigs[0].0, port)],
            ..Default::default()
        });
        app.connect_cw_keyer();
        app.send_cw("CQ CQ CQ DE SP6INA SP6INA");
        assert!(wait_for(&seen, "b CQ CQ CQ DE SP6INA SP6INA").await);
        app.abort_cw();
        assert!(wait_for(&seen, "\\stop_morse").await);
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            app.poll_cw_keyer();
        }
        let lease = runtime
            .hub()
            .lock()
            .await
            .tx_arbiter()
            .cw_lease_rig()
            .cloned();
        let expected = (!answers_stop).then(|| rigs[0].0.clone());
        assert_eq!(lease, expected, "answers stop: {answers_stop}");
        runtime.try_end_local_cw(&rigs[0].0);
        app.gui.dialogs.cw_terminal_dialog.cw_lease_rig = None;
        app.disconnect_cw_keyer();
    }
}

/// Klucz na linii portu, który nadaje przez radio `rig-a` stacji z dwoma radiami.
async fn line_keyer_station() -> (SpLogApp, crate::cat::runtime::CatRuntime, RigId, RigId) {
    let (runtime, rigs) = scripted_station(&["rig-a", "rig-b"]).await;
    let mut app = qso_form_test_app();
    app.cat.runtime = runtime.clone();
    app.config.cw.keyer.wpm = 30;
    line_keyer(&mut app);
    (app, runtime, rigs[0].0.clone(), rigs[1].0.clone())
}

fn queued(app: &SpLogApp) -> &str {
    &app.gui.dialogs.cw_terminal_dialog.buffer.queued_text
}

async fn lease_of(runtime: &crate::cat::runtime::CatRuntime) -> Option<RigId> {
    let hub = runtime.hub().lock().await;
    hub.tx_arbiter().cw_lease_rig().cloned()
}

async fn other_rig_keys(runtime: &crate::cat::runtime::CatRuntime, rig: &RigId) -> bool {
    let hub = runtime.hub().lock().await;
    hub.tx_arbiter().can_request(rig).is_ok()
}

const LATER: &str = "CQ CQ DE SP6INA SP6INA SP6INA";

/// Koniec pierwszego tekstu czeka w kanale klucza, gdy operator wysyła następny: nie kończy
/// blokady następnego ani nie czyści jego bufora.
#[tokio::test]
async fn v160_7c_a_late_end_of_a_text_does_not_release_the_next_one() {
    let (mut app, runtime, rig_a, rig_b) = line_keyer_station().await;
    app.send_cw("E");
    tokio::time::sleep(Duration::from_millis(400)).await;
    app.send_cw(LATER);
    app.poll_cw_keyer();
    assert_eq!(queued(&app), LATER);
    assert_eq!(lease_of(&runtime).await, Some(rig_a));
    assert!(!other_rig_keys(&runtime, &rig_b).await, "rig-a is keying");
    app.abort_cw();
}

/// „STOP”, a zaraz potem nowy tekst: potwierdzenie zatrzymania dotyczy starego tekstu.
#[tokio::test]
async fn v160_7c_a_late_stop_does_not_release_the_next_text() {
    let (mut app, runtime, rig_a, rig_b) = line_keyer_station().await;
    app.send_cw("CQ CQ CQ");
    tokio::time::sleep(Duration::from_millis(200)).await;
    app.abort_cw();
    app.send_cw(LATER);
    tokio::time::sleep(Duration::from_millis(100)).await;
    app.poll_cw_keyer();
    assert_eq!(queued(&app), LATER);
    assert_eq!(lease_of(&runtime).await, Some(rig_a));
    assert!(!other_rig_keys(&runtime, &rig_b).await, "rig-a is keying");
    app.abort_cw();
}

/// WinKeyer, który jeszcze nie odebrał polecenia przerwania, może nadawać: drugie radio czeka na
/// potwierdzenie, a nie na samo naciśnięcie „STOP”.
#[tokio::test]
async fn v160_7c_a_stop_holds_the_other_rig_until_the_keyer_confirms_it() {
    use tokio::io::AsyncReadExt;
    let (runtime, rigs) = scripted_station(&["rig-a", "rig-b"]).await;
    let mut app = qso_form_test_app();
    app.cat.runtime = runtime.clone();
    app.ptt.gates = s17a_open_gates();
    // Port, który mieści tylko cztery bajty: reszta tekstu czeka, aż urządzenie je odbierze.
    let (host, mut device) = tokio::io::duplex(4);
    let keyer = crate::cat::cw_keyer::spawn_winkeyer(host, app.config.cw.keyer.clone());
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(keyer);
    let mut read = [0; 2];
    device.read_exact(&mut read).await.unwrap();
    device.write_all(&[31]).await.unwrap();
    let mut setup = [0; 64];
    while tokio::time::timeout(Duration::from_millis(200), device.read(&mut setup))
        .await
        .is_ok()
    {}
    app.send_cw("CQ CQ CQ DE SP6INA");
    tokio::time::sleep(Duration::from_millis(100)).await;
    app.abort_cw();
    tokio::time::sleep(Duration::from_millis(100)).await;
    app.poll_cw_keyer();
    assert_eq!(lease_of(&runtime).await, Some(rigs[0].0.clone()));
    assert!(!other_rig_keys(&runtime, &rigs[1].0).await, "not stopped");

    while tokio::time::timeout(Duration::from_millis(200), device.read(&mut setup))
        .await
        .is_ok()
    {}
    app.poll_cw_keyer();
    assert_eq!(lease_of(&runtime).await, None);
    assert!(other_rig_keys(&runtime, &rigs[1].0).await, "stopped");
}

/// `rigctld`, który potwierdza `\stop_morse` dopiero po chwili.
async fn slow_rigctld(stop_takes: Duration) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                let _ = BufReader::new(reader).read_line(&mut line).await;
                let stop = line.starts_with("\\stop_morse");
                log.lock().unwrap().push(line.trim().to_string());
                if stop {
                    tokio::time::sleep(stop_takes).await;
                }
                let _ = writer.write_all(b"RPRT 0\n").await;
                if stop {
                    log.lock().unwrap().push("stopped".to_string());
                }
            });
        }
    });
    (port, seen)
}

/// Klucz odłączony i podłączony od nowa: spóźnione zamknięcie starego nie zwalnia blokady
/// tekstu, który nadaje już nowy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_7c_a_closed_keyer_does_not_release_the_text_of_the_next_one() {
    let (port, seen) = slow_rigctld(Duration::from_millis(300)).await;
    let (runtime, rigs) = scripted_station(&["rig-a", "rig-b"]).await;
    let mut app = qso_form_test_app();
    app.cat.runtime = runtime.clone();
    app.ptt.gates = s17a_open_gates();
    app.config.cw.keyer.kind = CwKeyerKind::Hamlib;
    app.config.cat_station = Some(CatStationConfig {
        rigs: vec![hamlib_rig(&rigs[0].0, port)],
        ..Default::default()
    });
    app.connect_cw_keyer();
    app.send_cw("CQ CQ CQ");
    assert!(wait_for(&seen, "b CQ CQ CQ").await);
    app.connect_cw_keyer();
    app.send_cw(LATER);
    assert!(wait_for(&seen, "stopped").await);
    tokio::time::sleep(Duration::from_millis(200)).await;
    app.poll_cw_keyer();
    assert_eq!(lease_of(&runtime).await, Some(rigs[0].0.clone()));
    assert!(!other_rig_keys(&runtime, &rigs[1].0).await, "rig-a keys");
    app.disconnect_cw_keyer();
}

/// Linie klucza, które zapisują, czy klucz i PTT są włączone.
struct WatchedLines(Arc<Mutex<(bool, bool)>>);

impl crate::cat::cw_keyer::KeyLines for WatchedLines {
    fn set_key(&mut self, down: bool) -> std::io::Result<()> {
        self.0.lock().unwrap().0 = down;
        Ok(())
    }
    fn set_ptt(&mut self, on: bool) -> std::io::Result<()> {
        self.0.lock().unwrap().1 = on;
        Ok(())
    }
}

/// Zamknięcie programu w trakcie przywracania kopii: telegrafia i PTT kończą się od razu, a nie
/// po przywracaniu, które nie chce się skończyć.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v160_7c_closing_the_program_ends_keying_before_it_waits_for_a_restore() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = s5_file_backed_app(dir.path());
    let (runtime, rigs) = scripted_station(&["rig-a"]).await;
    app.cat.runtime = runtime.clone();
    app.config.cw.keyer.wpm = 10;
    app.config.cw.keyer.line_ptt = true;
    app.ptt.gates = s17a_open_gates();
    let lines = Arc::new(Mutex::new((false, false)));
    let settings = crate::cat::cw_keyer::CwKeyerSettings {
        kind: CwKeyerKind::SerialDtr,
        ..app.config.cw.keyer.clone()
    };
    let keyer = crate::cat::cw_keyer::spawn_line_keyer(WatchedLines(Arc::clone(&lines)), settings);
    app.gui.dialogs.cw_terminal_dialog.keyer = Some(keyer);

    let copy = crate::core::backup::BackupManager::backup_database(
        &app.paths.active_db_path,
        &dir.path().join("archive"),
    )
    .unwrap();
    app.send_cw("CQ CQ CQ DE SP6INA SP6INA SP6INA");
    crate::cat::test_support::key_by_another_client(&runtime, &rigs[0].0).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(lines.lock().unwrap().1, "the keyer is transmitting");
    let (finish, blocked) = std::sync::mpsc::channel::<()>();
    app.restore_from_backup_with(&copy, move |path| {
        let _ = blocked.recv_timeout(Duration::from_secs(20));
        crate::core::database::LogDatabase::open(path)
    });

    // Przywracanie kończy się dopiero wtedy, gdy stacja odbiera, najpóźniej po 6 s.
    let radio = Arc::clone(&rigs[0].1);
    let (keyed, watched) = (Arc::clone(&lines), runtime.clone());
    let watcher = std::thread::spawn(move || {
        for _ in 0..600 {
            let ptt_off = radio.ptt_commands(false) > 0;
            if *keyed.lock().unwrap() == (false, false) && ptt_off {
                drop(finish);
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop((finish, watched));
        false
    });
    tokio::task::block_in_place(|| eframe::App::on_exit(&mut app, None));
    assert!(watcher.join().unwrap(), "keying ended before the restore");
}

async fn lease_left(runtime: &crate::cat::runtime::CatRuntime) -> Duration {
    let hub = runtime.hub().lock().await;
    hub.tx_arbiter().cw_lease_remaining().unwrap_or_default()
}

/// Radio ma już cały tekst w buforze, a operator zwalnia: blokada drugiego radia rośnie razem
/// z resztą tekstu, także wtedy, gdy hub jest akurat zajęty (`RG-1-HIGH-02`).
#[tokio::test]
async fn v160_7c_a_slower_speed_holds_the_other_rig_for_the_rest_of_the_text() {
    use crate::gui::cw_terminal::CwTerminalAction;
    for busy in [false, true] {
        let (port, seen) = rigctld().await;
        let (runtime, rigs) = scripted_station(&["rig-a", "rig-b"]).await;
        let mut app = qso_form_test_app();
        app.cat.runtime = runtime.clone();
        app.ptt.gates = s17a_open_gates();
        app.config.cw.keyer.kind = CwKeyerKind::Hamlib;
        app.config.cw.keyer.wpm = 40;
        app.config.cat_station = Some(CatStationConfig {
            rigs: vec![hamlib_rig(&rigs[0].0, port)],
            ..Default::default()
        });
        app.connect_cw_keyer();
        app.send_cw(LATER);
        assert!(wait_for(&seen, &format!("b {LATER}")).await);
        for _ in 0..100 {
            app.poll_cw_keyer();
            if queued(&app).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(queued(&app), "", "the radio has the whole text");
        let before = lease_left(&runtime).await;
        {
            let hub = runtime.hub().lock().await;
            let held = busy.then_some(hub);
            app.config.cw.keyer.wpm = 10;
            app.apply_cw_terminal_actions(vec![CwTerminalAction::SetSpeed(10)]);
            drop(held);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let after = lease_left(&runtime).await;
        assert!(after > before * 3, "busy {busy}: {before:?} {after:?}");
        // Powrót do szybszego tempa niczego nie skraca.
        app.config.cw.keyer.wpm = 40;
        app.apply_cw_terminal_actions(vec![CwTerminalAction::SetSpeed(40)]);
        assert!(lease_left(&runtime).await > before * 3, "busy {busy}");
        app.disconnect_cw_keyer();
    }
}
