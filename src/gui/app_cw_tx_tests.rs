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
