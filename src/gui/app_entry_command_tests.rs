// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Polecenia w polu znaku (`v1.6.0`, Bramka `#2`): formularz, Mini HUD i okno zawodów
//! wykonują je tak samo, wyłącznie z klawiatury i nigdy nie nadając. Radio to atrapa
//! zapisująca polecenia.

use super::*;
use crate::cat::test_support::{CommandLog, counting_runtime};
use crate::core::contest_session::OperatingMode;
use crate::core::i18n::{Language, Msg, key, tr};
use crate::gui::a11y::audit::{A11yTree, capture};
use crate::gui::state::{Tile, ToastSeverity};
use egui::accesskit::Live;
use egui::{Event, Key, Modifiers};

/// Miejsca wpisu QSO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Form,
    Hud,
    HudBar,
    Contest,
}

pub(super) const PLACES: [Place; 4] = [Place::Form, Place::Hud, Place::HudBar, Place::Contest];

impl Place {
    pub(super) fn callsign(self) -> egui::Id {
        egui::Id::new(if self == Self::Contest {
            "contest_entry_callsign"
        } else {
            "qso_entry_callsign"
        })
    }
}

pub(super) struct Desk {
    pub(super) app: Box<SpLogApp>,
    pub(super) ctx: egui::Context,
    place: Place,
    pub(super) log: CommandLog,
    _dir: tempfile::TempDir,
}

impl Desk {
    /// Stanowisko z radiem na 14,020 MHz CW i fokusem w polu znaku.
    pub(super) async fn new(place: Place) -> Self {
        let (dir, mut app) = s7_app();
        let (runtime, _rig, log) = counting_runtime(true).await;
        app.cat.runtime = runtime;
        app.cat.connected = true;
        app.cat.rig_state.mode = "CW".to_string();
        app.cat.set_known_frequency(14_020_000);
        app.config.station.callsign = "SP6INA".to_string();
        app.gui.appearance.language = Language::Pl;
        app.entry.band = "20m".to_string();
        app.entry.mode = "CW".to_string();
        match place {
            Place::Form => {}
            Place::Hud | Place::HudBar => {
                app.config.compact_hud_mode = true;
                app.config.hud_operating_bar = place == Place::HudBar;
            }
            Place::Contest => {
                app.open_tile(Tile::Contest);
                app.contest.name = "CQ WPX Contest (CW)".to_string();
                app.start_contest_session();
            }
        }
        app.entry.focus_callsign_requested = false;
        let ctx = egui::Context::default();
        let mut desk = Self {
            app,
            ctx,
            place,
            log,
            _dir: dir,
        };
        desk.focus_callsign();
        desk
    }

    pub(super) fn focus_callsign(&mut self) {
        for _ in 0..2 {
            self.ctx
                .memory_mut(|m| m.request_focus(self.place.callsign()));
            self.frame(Vec::new());
        }
        assert!(self.has_callsign_focus());
        self.log.lock().unwrap().clear();
    }

    pub(super) fn has_callsign_focus(&self) -> bool {
        self.ctx.memory(|m| m.has_focus(self.place.callsign()))
    }

    /// Klatka programu: skróty, potem widok miejsca wpisu.
    pub(super) fn frame(&mut self, events: Vec<Event>) -> A11yTree {
        let (app, place) = (&mut self.app, self.place);
        capture(&self.ctx, events, |ui| {
            app.handle_input_and_shortcuts(ui.ctx());
            match place {
                Place::Form => crate::gui::qso_entry::render_qso_entry_body(app, ui),
                Place::Hud | Place::HudBar => crate::gui::mini_hud::render_mini_hud_bar(app, ui),
                Place::Contest => crate::gui::contest::render_contest_window(app, ui.ctx()),
            }
        })
    }

    pub(super) fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(s17g_key_tap(key, modifiers));
        self.frame(Vec::new());
    }

    pub(super) fn type_text(&mut self, text: &str) -> A11yTree {
        self.frame(vec![Event::Text(text.to_string())])
    }

    /// Wpis i `Enter` w polu, które ma fokus.
    pub(super) fn enter(&mut self, text: &str) {
        self.type_text(text);
        self.key(Key::Enter, Modifiers::NONE);
    }

    pub(super) async fn sent(&self) -> Vec<String> {
        tokio::task::yield_now().await;
        drop(self.app.cat.runtime.hub().lock().await);
        std::mem::take(&mut *self.log.lock().unwrap())
    }

    /// Nic z tego, co poszło do radia, nie nadaje.
    pub(super) async fn sent_without_transmitting(&self) -> Vec<String> {
        let sent = self.sent().await;
        assert!(
            !sent
                .iter()
                .any(|c| c.starts_with("SetPtt") || c.starts_with("SendCw")),
            "{sent:?}"
        );
        assert_eq!(
            self.app.gui.dialogs.cw_terminal_dialog.buffer.queued_text,
            ""
        );
        sent
    }

    pub(super) fn saved(&mut self) -> Vec<QsoRecord> {
        let _ = self.app.settle_log(SETTLE);
        self.app.journal_rows()
    }

    pub(super) fn last_toast(&self) -> (ToastSeverity, String) {
        let toasts = self.app.gui.chrome.toasts.visible();
        let toast = toasts.last().expect("toast");
        (toast.severity, toast.message.clone())
    }
}

/// Kryterium Bramki `#2`: pełne QSO (częstotliwość, emisja, znak, wymiana, zapis) wyłącznie
/// z klawiatury w każdym miejscu wpisu.
#[tokio::test]
async fn v160_2a_a_full_qso_is_made_with_the_keyboard_alone_in_every_place() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        desk.enter("SSB");
        desk.enter("7105,5");
        assert_eq!(desk.app.entry.band, "40m", "{place:?}");
        assert_eq!(desk.app.cat.rig_state.mode, "LSB", "{place:?}");
        desk.enter("CW");
        desk.enter("25");
        assert!(desk.has_callsign_focus(), "{place:?}: focus stays");
        let commands = desk.sent_without_transmitting().await;
        assert!(
            commands.contains(&"SetFrequency(7025000)".to_string()),
            "{place:?}: {commands:?}"
        );

        desk.type_text("dl1abc");
        if place == Place::Contest {
            desk.key(Key::Tab, Modifiers::NONE);
            desk.enter("599001");
        } else {
            let received = egui::Id::new("qso_entry_rst_rcvd");
            let mut tabs = 0;
            while !desk.ctx.memory(|m| m.has_focus(received)) {
                desk.key(Key::Tab, Modifiers::NONE);
                tabs += 1;
                assert!(tabs <= 6, "{place:?}: the report is close to the call");
            }
            desk.key(Key::A, Modifiers::COMMAND);
            desk.enter("579");
        }
        let saved = desk.saved();
        assert_eq!(saved.len(), 1, "{place:?}");
        let qso = &saved[0];
        assert_eq!(
            (qso.callsign.as_str(), qso.band.as_str(), qso.mode.as_str()),
            ("DL1ABC", "40m", "CW"),
            "{place:?}"
        );
        assert_eq!(qso.freq, Some(7.025), "{place:?}");
        if place == Place::Contest {
            assert_eq!(qso.srx, Some(1));
        } else {
            assert_eq!(qso.rst_rcvd, "579", "{place:?}");
        }
        desk.frame(Vec::new());
        assert!(desk.has_callsign_focus(), "{place:?}: ready for the next");
    }
}

/// Podgląd mówi dokładnie to, co zrobi `Enter`, a po wykonaniu pole jest puste.
#[tokio::test]
async fn v160_2a_the_preview_is_what_enter_does() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        let status = place.callsign().with("entry_command_status");
        let polite = |tree: &A11yTree| {
            let node = tree.node(status).expect("status region");
            assert_eq!(node.live(), Some(Live::Polite));
            node.value().unwrap_or_default().to_string()
        };
        let tree = desk.type_text("14025.1");
        assert_eq!(
            polite(&tree),
            "Enter: 14\u{a0}025,1\u{20}kHz · 20 m · CW",
            "{place:?}"
        );
        assert_eq!(desk.app.cat.rig_state.frequency_hz, 14_020_000);
        desk.key(Key::Enter, Modifiers::NONE);
        assert_eq!(desk.app.entry.callsign, "");
        assert_eq!(desk.app.cat.rig_state.frequency_hz, 14_025_100);
        let tree = desk.frame(Vec::new());
        assert_eq!(polite(&tree), "14\u{a0}025,1 kHz · 20 m · CW", "{place:?}");
        // Znak nie ma podglądu.
        let tree = desk.type_text("SP6ABC");
        assert_eq!(polite(&tree), "", "{place:?}");
    }
}

/// Nieudane polecenie zostawia tekst, podaje powód i niczego nie wysyła do radia.
#[tokio::test]
async fn v160_2a_a_refused_command_keeps_the_text_and_the_radio() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        desk.enter("15000");
        assert_eq!(desk.app.entry.callsign, "15000", "{place:?}");
        assert!(desk.has_callsign_focus(), "{place:?}");
        let (severity, text) = desk.last_toast();
        assert_eq!(severity, ToastSeverity::Warning);
        assert!(text.contains("15\u{a0}000 kHz"), "{text}");
        assert!(desk.sent().await.is_empty(), "{place:?}");
        assert!(desk.saved().is_empty(), "{place:?}");
    }
}

/// Podczas nadawania polecenia radia są odrzucane, a radio nie dostaje niczego.
#[tokio::test]
async fn v160_2a_radio_commands_wait_until_the_transmission_ends() {
    let transmitting = true;
    for place in PLACES {
        for command in ["14030", "+2", "SSB", "40M", "UP 2", "SPLIT", "NOSPLIT"] {
            let mut desk = Desk::new(place).await;
            desk.app.cat.ptt_active = transmitting;
            desk.enter(command);
            assert_eq!(desk.app.entry.callsign, command, "{place:?}");
            assert_eq!(
                desk.last_toast().1,
                tr(key::ENTRY_CMD_ERR_TRANSMITTING, Language::Pl)
            );
            assert!(desk.sent().await.is_empty(), "{place:?} {command}");
            assert_eq!(desk.app.cat.rig_state.frequency_hz, 14_020_000);
        }
    }
}

/// Polecenie i sama liczba nie zostają znakiem na żadnej drodze zapisu.
#[tokio::test]
async fn v160_2a_a_command_is_never_saved_as_a_callsign() {
    for text in ["14025", "599", "CW", "20M", "UP 2", "SPLIT X", "RUN", "+"] {
        // Przycisk i skrót `F2` (ta sama funkcja zapisu), z każdego miejsca.
        let mut desk = Desk::new(Place::Form).await;
        desk.app.entry.callsign = text.to_string();
        desk.app.save_qso();
        assert_eq!(desk.app.entry.callsign, text);
        assert_eq!(desk.last_toast().0, ToastSeverity::Error, "{text}");
        desk.key(Key::F2, Modifiers::NONE);
        assert!(desk.saved().is_empty(), "{text}: form");

        // `Enter` w innym polu.
        desk.ctx
            .memory_mut(|m| m.request_focus(egui::Id::new("qso_entry_rst_rcvd")));
        desk.frame(Vec::new());
        desk.key(Key::Enter, Modifiers::NONE);
        assert_eq!(
            desk.app.entry.callsign, text,
            "Enter elsewhere runs nothing"
        );
        assert!(desk.saved().is_empty(), "{text}: another field");
        assert!(desk.sent().await.is_empty(), "{text}");

        // Okno zawodów: `Enter` w wymianie i przycisk zapisu.
        let mut desk = Desk::new(Place::Contest).await;
        desk.app.entry.callsign = text.to_string();
        desk.app.entry.exchange = "599001".to_string();
        desk.key(Key::Tab, Modifiers::NONE);
        desk.key(Key::Enter, Modifiers::NONE);
        assert!(desk.saved().is_empty(), "{text}: contest exchange");
        let save = tr(key::CONTEST_SAVE_QSO, Language::Pl);
        let click = desk.frame(Vec::new()).click_events(save);
        desk.frame(click);
        assert_eq!(desk.last_toast().0, ToastSeverity::Error, "{text}");
        assert!(desk.saved().is_empty(), "{text}: contest button");
        assert!(desk.sent_without_transmitting().await.is_empty(), "{text}");
    }
    // Zapora w potoku zapisu, gdyby kiedyś powstała nowa droga z formularza.
    let desk = Desk::new(Place::Form).await;
    for origin in [QsoOrigin::Form, QsoOrigin::Contest] {
        let mut qso = QsoRecord::new("14025", "20m", "CW");
        qso.qso_date = "20261224".to_string();
        qso.time_on = "1200".to_string();
        assert!(matches!(
            desk.app.services.ingestor.ingest(qso, origin),
            Err(IngestError::Invalid(_))
        ));
    }
}

/// ESM nadaje po `Enter`, ale polecenie ma pierwszeństwo i nic nie nadaje.
#[tokio::test]
async fn v160_2a_a_command_goes_before_esm_and_never_transmits() {
    let mut desk = Desk::new(Place::Contest).await;
    desk.app.contest.session.as_mut().unwrap().esm = true;
    desk.enter("S&P");
    assert_eq!(
        desk.app.active_contest_session().unwrap().mode,
        OperatingMode::SearchAndPounce
    );
    desk.enter("RUN");
    assert_eq!(
        desk.app.active_contest_session().unwrap().mode,
        OperatingMode::Run
    );
    desk.enter("14031");
    assert_eq!(desk.app.cat.rig_state.frequency_hz, 14_031_000);
    // Liczba z pola wymiany też nie uruchamia ESM.
    desk.type_text("14032");
    desk.key(Key::Tab, Modifiers::NONE);
    desk.key(Key::Enter, Modifiers::NONE);
    assert_eq!(desk.app.entry.callsign, "14032");
    desk.sent_without_transmitting().await;
    assert!(desk.saved().is_empty(), "a number is not a station");
}

/// `Enter` za oknem modalnym nie wykonuje polecenia.
#[tokio::test]
async fn v160_2a_commands_do_not_work_behind_a_modal_window() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        desk.type_text("14030");
        desk.app.gui.chrome.show_about_window = true;
        desk.key(Key::Enter, Modifiers::NONE);
        desk.key(Key::Enter, Modifiers::COMMAND);
        assert_eq!(desk.app.entry.callsign, "14030", "{place:?}");
        assert_eq!(desk.app.cat.rig_state.frequency_hz, 14_020_000);
        assert!(desk.sent().await.is_empty(), "{place:?}");
    }
}

/// Split: `UP 2`, `Ctrl+Enter` i nowa częstotliwość, jedną sekwencją strojenia.
#[tokio::test]
async fn v160_2a_split_commands_send_one_ordered_sequence() {
    for place in PLACES {
        let mut desk = Desk::new(place).await;
        desk.enter("UP 2");
        assert_eq!(
            desk.sent().await,
            [
                "SetSplit { enabled: false, tx_vfo: \"VFOB\" }",
                "SetFrequency(14020000)",
                "SetSplitFrequency(14022000)",
                "SetSplit { enabled: true, tx_vfo: \"VFOB\" }",
            ],
            "{place:?}"
        );
        assert_eq!(desk.app.cat.rig_state.tx_frequency_hz, Some(14_022_000));

        desk.type_text("35");
        desk.key(Key::Enter, Modifiers::COMMAND);
        assert_eq!(desk.app.entry.callsign, "", "{place:?}");
        assert!(desk.has_callsign_focus(), "{place:?}");
        assert_eq!(desk.app.cat.rig_state.tx_frequency_hz, Some(14_035_000));
        assert_eq!(desk.app.cat.rig_state.frequency_hz, 14_020_000);
        desk.sent().await;

        // Nowa częstotliwość to nowa stacja: stary split się kończy.
        desk.enter("14040");
        assert_eq!(
            desk.sent().await,
            [
                "SetSplit { enabled: false, tx_vfo: \"VFOB\" }",
                "SetFrequency(14040000)",
            ],
            "{place:?}"
        );
        assert!(!desk.app.cat.vfo_split);
    }
}

/// Bez CAT zmienia się formularz i częstotliwość podana przez operatora, a samo pasmo
/// częstotliwości nie wymyśla.
#[tokio::test]
async fn v160_2a_without_a_radio_the_form_follows_the_operator() {
    let mut desk = Desk::new(Place::Form).await;
    desk.app.cat.connected = false;
    desk.app.cat.vfo.frequency_known = false;
    desk.enter("+2");
    assert_eq!(desk.app.entry.callsign, "+2", "nothing is guessed");
    desk.key(Key::Escape, Modifiers::NONE);
    desk.focus_callsign();
    desk.enter("40M");
    assert_eq!(desk.app.entry.band, "40m");
    assert_eq!(desk.app.draft_qso_from_entry().freq, None);
    desk.enter("7012.5");
    assert_eq!(desk.app.draft_qso_from_entry().freq, Some(7.0125));
    desk.enter("FT8");
    assert_eq!(desk.app.entry.mode, "FT8");
}

/// Pisanie polecenia nie uruchamia podpowiedzi, poprawek ani zapytania do internetu.
#[tokio::test]
async fn v160_2a_typing_a_command_has_no_side_effects() {
    let mut desk = Desk::new(Place::Form).await;
    desk.app.config.qrz_auto_lookup = true;
    {
        let mut scp = desk.app.services.scp_engine.lock().unwrap();
        for call in ["SP6SPO", "SPOTM1", "14025X", "SP1UP"] {
            scp.insert(call);
        }
    }
    // Znak zaczął zapytanie, a poprawiony na polecenie już go nie wyśle.
    desk.app.entry.callsign = "SP6SPO".to_string();
    desk.app.on_callsign_changed();
    assert!(desk.app.entry.lookup.debounce_until.is_some());
    for text in ["14025", "SPOT", "FT8", "SPLIT 7010"] {
        desk.app.entry.callsign = text.to_string();
        desk.app.on_callsign_changed();
        let entry = &desk.app.entry;
        assert!(entry.suggestions.is_empty(), "{text}");
        assert!(entry.lookup.debounce_until.is_none(), "{text}");
        assert!(entry.active_prefix_info.is_none(), "{text}");
        assert!(entry.past_qsos_for_active_call.is_empty(), "{text}");
    }
}

/// Wtyczka nie podstawi polecenia, które operator zatwierdziłby klawiszem `Enter`.
#[tokio::test]
async fn v160_2a_a_plugin_cannot_enter_a_command() {
    let mut desk = Desk::new(Place::Form).await;
    desk.app.apply_qso_field("callsign", "SP6ABC");
    for text in ["14025", "SPLIT 14205", "FT8", "OPOFF"] {
        desk.app.apply_qso_field("callsign", text);
        assert_eq!(desk.app.entry.callsign, "SP6ABC", "{text}");
    }
    assert!(desk.sent().await.is_empty(), "the radio got nothing");
}

/// `SPOT` tylko otwiera istniejące okno; spot wysyła dopiero operator.
#[tokio::test]
async fn v160_2a_spot_commands_open_the_window_and_send_nothing() {
    let mut desk = Desk::new(Place::Form).await;
    desk.enter("DL1ABC");
    assert_eq!(desk.saved().len(), 1);
    desk.enter("14033");
    for (command, call, khz) in [
        ("SPOT", "DL1ABC", 14_020.0),
        ("SPOT SP6ABC", "SP6ABC", 14_033.0),
        ("SPOTME", "SP6INA", 14_033.0),
    ] {
        desk.enter(command);
        let dialog = &mut desk.app.gui.dialogs.send_spot_dialog;
        assert!(dialog.is_open, "{command}");
        assert_eq!((dialog.dx_call.as_str(), dialog.freq_khz), (call, khz));
        assert_eq!(dialog.status_message, None, "not sent");
        dialog.is_open = false;
        desk.focus_callsign();
    }
    // Bez znanej częstotliwości okno nie dostaje wymyślonej.
    desk.app.cat.vfo.frequency_known = false;
    desk.enter("SPOTME");
    assert_eq!(desk.app.gui.dialogs.send_spot_dialog.freq_khz, 0.0);
}

/// Operator przy stacji trafia do nowych QSO, zapisane zostają bez zmian, a wybór przetrwa
/// ponowne uruchomienie.
#[tokio::test]
async fn v160_2a_the_operator_command_marks_only_new_qsos() {
    for place in [Place::Form, Place::Contest] {
        let mut desk = Desk::new(place).await;
        let log = |desk: &mut Desk, call: &str| {
            desk.type_text(call);
            if place == Place::Contest {
                desk.key(Key::Tab, Modifiers::NONE);
                desk.type_text("599001");
            }
            desk.key(Key::Enter, Modifiers::NONE);
            desk.frame(Vec::new());
        };
        log(&mut desk, "DL1AAA");
        desk.enter("OPON sp6abc");
        assert_eq!(desk.app.operator_on_duty(), Some("SP6ABC"));
        log(&mut desk, "DL1BBB");
        desk.enter("OPON");
        assert_eq!(
            desk.app.gui.chrome.status_message.as_deref(),
            Some("Operator: SP6ABC")
        );
        let config = AppConfig::load_from_file(&desk.app.paths.config_file_path).unwrap();
        assert_eq!(config.operator_on_duty, "SP6ABC");
        desk.enter("OPOFF");
        log(&mut desk, "DL1CCC");
        let mut operators: Vec<_> = desk
            .saved()
            .into_iter()
            .map(|q| (q.callsign, q.operator))
            .collect();
        operators.sort();
        assert_eq!(
            operators,
            [
                ("DL1AAA".to_string(), None),
                ("DL1BBB".to_string(), Some("SP6ABC".to_string())),
                ("DL1CCC".to_string(), None),
            ],
            "{place:?}"
        );
    }
}

/// QSO z WSJT-X robi ten sam operator; operator podany w QSO ma pierwszeństwo.
#[tokio::test]
async fn v160_2a_digital_qsos_get_the_operator_at_the_station() {
    let mut desk = Desk::new(Place::Form).await;
    desk.app.config.operator_on_duty = "SP6ABC".to_string();
    desk.app
        .handle_wsjtx_qso(QsoRecord::new("DL1AAA", "20m", "FT8"));
    let mut own = QsoRecord::new("DL1BBB", "20m", "FT8");
    own.operator = Some("SP9XYZ".to_string());
    desk.app.handle_wsjtx_qso(own);
    let mut operators: Vec<_> = desk
        .saved()
        .into_iter()
        .filter_map(|q| q.operator)
        .collect();
    operators.sort();
    assert_eq!(operators, ["SP6ABC", "SP9XYZ"]);
}

/// Inny operator przy stacji jest widoczny w pasku stanu i w oknie zawodów.
#[tokio::test]
async fn v160_2a_another_operator_is_visible() {
    let mut desk = Desk::new(Place::Contest).await;
    let shown = |desk: &mut Desk| {
        let contest = desk.frame(Vec::new()).label_texts();
        let app = &mut desk.app;
        let bar = capture(&egui::Context::default(), Vec::new(), |ui| {
            app.render_status_bar(ui);
        })
        .label_texts();
        let text = "👤 Operator: SP6ABC".to_string();
        (contest.contains(&text), bar.contains(&text))
    };
    assert_eq!(shown(&mut desk), (false, false));
    desk.enter("OPON SP6ABC");
    assert_eq!(shown(&mut desk), (true, true));
    desk.enter("OPOFF");
    assert_eq!(shown(&mut desk), (false, false));
}

/// `HELP` otwiera listę, w której jest każde polecenie, a `Esc` ją zamyka.
#[tokio::test]
async fn v160_2a_help_lists_the_commands() {
    let mut desk = Desk::new(Place::Form).await;
    desk.enter("HELP");
    assert!(desk.app.gui.windows.show_entry_commands);
    let app = &mut desk.app;
    let texts = capture(&egui::Context::default(), Vec::new(), |ui| {
        app.render_entry_commands_window(ui.ctx());
    })
    .label_texts()
    .join("\n");
    for command in [
        "14025",
        "025.1",
        "+2",
        "PSK31",
        "20M",
        "UP 2",
        "SPLIT 14205",
        "Ctrl+Enter",
        "NOSPLIT",
        "S&P",
        "SPOTME",
        "OPOFF",
        "HELP",
    ] {
        assert!(texts.contains(command), "{command}");
    }
    desk.key(Key::Escape, Modifiers::NONE);
    assert!(!desk.app.gui.windows.show_entry_commands);
}

/// Odczyt radia nie kasuje emisji cyfrowej z formularza, ale zmiana emisji w radiu — tak.
#[tokio::test]
async fn v160_2a_the_radio_reading_keeps_the_digital_mode() {
    let mut desk = Desk::new(Place::Form).await;
    desk.enter("FT8");
    assert_eq!(
        desk.sent().await,
        ["SetMode { mode: \"PKTUSB\", passband_hz: 3000 }"]
    );
    let reading = |hz: u64, mode: &str| crate::cat::hamlib::RigState {
        frequency_hz: hz,
        mode: mode.to_string(),
        connected: true,
        ..Default::default()
    };
    for (hz, radio, form) in [
        (14_074_000, "PKTUSB", "FT8"),
        (14_074_500, "DATA-U", "FT8"),
        (14_075_000, "CW", "CW"),
        (14_076_000, "USB", "USB"),
    ] {
        desk.app
            .update_cat_state_from_telemetry(reading(hz, radio), false);
        assert_eq!(desk.app.entry.mode, form, "{radio}");
    }
}

/// Nazwa emisji danych pasuje do sterownika; dla FLRig program jej nie zna i mówi o tym.
#[tokio::test]
async fn v160_2a_the_data_mode_name_follows_the_driver() {
    for (backend, sent) in [
        ("hamlib", Some("PKTUSB")),
        ("tci", Some("PKTUSB")),
        ("kenwood", Some("DATA")),
        ("yaesu", Some("DATA")),
        ("elecraft", Some("DATA")),
        ("icom", Some("DATA")),
        ("flexradio", Some("DATA")),
        ("flrig", None),
    ] {
        let mut desk = Desk::new(Place::Form).await;
        desk.app.config.cat_backend = backend.to_string();
        desk.type_text("PSK31");
        let preview = desk.app.entry_command_preview().unwrap();
        let kept = preview
            .text()
            .contains(tr(key::ENTRY_CMD_RADIO_MODE_KEPT, Language::Pl));
        assert_eq!(kept, sent.is_none(), "{backend}");
        desk.key(Key::Enter, Modifiers::NONE);
        let expected: Vec<String> = sent
            .iter()
            .map(|name| format!("SetMode {{ mode: \"{name}\", passband_hz: 3000 }}"))
            .collect();
        assert_eq!(desk.sent().await, expected, "{backend}");
        assert_eq!(desk.app.entry.mode, "PSK31", "{backend}");
    }
}

/// Każda odmowa i każdy podgląd mają tekst w każdym języku, bez pozostawionych znaczników.
#[tokio::test]
async fn v160_2a_previews_are_complete_in_every_language() {
    let mut desk = Desk::new(Place::Contest).await;
    for lang in Language::ALL {
        desk.app.gui.appearance.language = lang;
        for text in [
            "14025",
            "74",
            "0",
            "+2",
            "SSB",
            "40M",
            "UP 2",
            "UP",
            "SPLIT",
            "NOSPLIT",
            "RUN",
            "SPOT",
            "OPON",
            "OPOFF",
            "OPON SP6ABC",
            "HELP",
            "15000",
            "14.025",
            "UP 900",
            "OPON X",
            "SPLIT X",
            "+",
        ] {
            desk.app.entry.callsign = text.to_string();
            let preview = desk.app.entry_command_preview().expect(text);
            assert!(!preview.text().is_empty(), "{lang:?} {text}");
            assert!(!preview.text().contains(['{', '}']), "{lang:?} {text}");
        }
    }
    let message = Msg::new(key::ENTRY_CMD_NOT_A_CALL).arg("text", "CW");
    assert!(message.text(Language::En).contains("CW"));
}
