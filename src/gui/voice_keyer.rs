// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Okno dialogowe voice keyer'a (SSB) — zarządzanie komunikatami F1..F8,
//! nagrywanie, podgląd i transmisja z kluczowaniem PTT przez CAT.

use crate::core::i18n::{key, tr};
use crate::core::station::VoiceKeyerMessage;
use crate::gui::app::SpLogApp;
use crate::gui::theme::ThemeExt;
use crate::gui::window_footer;
use crate::media::audio_recorder::{AudioRecorder, AudioRecorderError, RecordingOwner};
use eframe::egui;

/// Rysuje okno voice keyer'a, jeśli jest otwarte.
pub fn render_voice_keyer_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.voice_keyer.show_window {
        return;
    }

    let mut open = app.voice_keyer.show_window;
    let lang = app.gui.appearance.language;
    egui::Window::new(tr(key::VOICE_WINDOW_TITLE, lang))
        .open(&mut open)
        .default_size([520.0, 460.0])
        .resizable(true)
        .show(ctx, |ui| {
            let palette = ui.palette();
            ui.horizontal(|ui| {
                ui.heading(
                    egui::RichText::new(tr(key::VOICE_HEADING, lang))
                        .size(15.0)
                        .color(palette.accent),
                );
            });
            ui.separator();
            ui.label(
                egui::RichText::new(tr(key::VOICE_DESCRIPTION, lang))
                    .small()
                    .color(palette.text_muted),
            );
            ui.add_space(6.0);

            if ui.button(tr(key::VOICE_ADD_SLOT, lang)).clicked() {
                app.config.voice_keyer_messages.push(VoiceKeyerMessage {
                    label: format!("F{}", app.config.voice_keyer_messages.len() + 1),
                    ..Default::default()
                });
                app.save_station_config();
            }

            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(window_footer::room(ui))
                .show(ui, |ui| {
                    let mut remove_idx: Option<usize> = None;
                    let mut tx_idx: Option<usize> = None;
                    let mut preview_idx: Option<usize> = None;
                    let mut rec_idx: Option<usize> = None;

                    for (idx, msg) in app.config.voice_keyer_messages.iter_mut().enumerate() {
                        let active = app.voice_keyer.active == Some(idx);
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                let dot = if active { "🔴" } else { "⚪" };
                                if ui
                                    .selectable_label(active, format!("{dot} {}", msg.label))
                                    .clicked()
                                {
                                    app.voice_keyer.active = Some(idx);
                                }
                                ui.add(
                                    egui::TextEdit::singleline(&mut msg.label).desired_width(130.0),
                                );
                                ui.checkbox(&mut msg.enabled, tr(key::VOICE_ENABLED, lang));
                                ui.checkbox(&mut msg.repeat, tr(key::VOICE_REPEAT, lang));
                                ui.checkbox(&mut msg.ptt, "PTT");
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr(key::VOICE_TEXT_LABEL, lang));
                                ui.add(
                                    egui::TextEdit::singleline(&mut msg.text)
                                        .desired_width(f32::INFINITY),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("WAV:");
                                let path = msg.wav_path.get_or_insert_with(String::new);
                                ui.add(
                                    egui::TextEdit::singleline(path).desired_width(f32::INFINITY),
                                );
                            });
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        msg.enabled,
                                        egui::Button::new(tr(key::VOICE_PREVIEW, lang)),
                                    )
                                    .clicked()
                                {
                                    preview_idx = Some(idx);
                                }
                                if ui
                                    .add_enabled(msg.enabled, egui::Button::new("📻 TX"))
                                    .clicked()
                                {
                                    tx_idx = Some(idx);
                                }
                                let recording_here = app.voice_keyer.recording == Some(idx);
                                if recording_here {
                                    if ui.button(tr(key::VOICE_SAVE_RECORDING, lang)).clicked() {
                                        rec_idx = Some(idx);
                                    }
                                } else if ui
                                    // `10B.1h` (`F-MED-15`): jedno nagranie naraz.
                                    .add_enabled(
                                        app.voice_keyer.recording.is_none(),
                                        egui::Button::new(tr(key::VOICE_RECORD, lang)),
                                    )
                                    .clicked()
                                {
                                    rec_idx = Some(idx);
                                }
                                if crate::gui::a11y::named_with(ui.button("🗑"), || {
                                    format!("{}: {}", tr(key::VOICE_DELETE_SLOT, lang), idx + 1)
                                })
                                .on_hover_text(tr(key::VOICE_DELETE_SLOT, lang))
                                .clicked()
                                {
                                    remove_idx = Some(idx);
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }

                    // Przetwarzanie akcji po pętli (unikamy jednoczesnego pożyczania)
                    if let Some(idx) = preview_idx
                        && let Some(m) = app.config.voice_keyer_messages.get(idx).cloned()
                        && m.enabled
                    {
                        let notices = app.runtime.notice_sender();
                        std::thread::spawn(move || {
                            if let Err(e) = crate::media::voice_keyer::play_message(&m) {
                                log::warn!("VoiceKeyer preview failed: {e}");
                                notices.send(
                                    crate::gui::state::ToastSeverity::Error,
                                    crate::core::i18n::Msg::new(
                                        crate::core::i18n::key::PLUGIN_VOICE_REFUSED,
                                    )
                                    .arg("err", e.to_string()),
                                );
                            }
                        });
                    }
                    if let Some(idx) = tx_idx
                        && let Some(m) = app.config.voice_keyer_messages.get(idx).cloned()
                        && m.enabled
                    {
                        app.voice_keyer.active = Some(idx);
                        transmit_message(&m, app);
                    }
                    if let Some(idx) = rec_idx {
                        toggle_recording(app, idx);
                    }
                    if let Some(idx) = remove_idx
                        && idx < app.config.voice_keyer_messages.len()
                    {
                        remove_slot(app, idx);
                    }
                });
            window_footer::show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr(key::VOICE_STOP_LOOP, lang)).clicked() {
                        app.stop_voice_keyer();
                    }
                    if ui.button(tr(key::VOICE_SAVE_SETTINGS, lang)).clicked() {
                        app.save_station_config();
                    }
                });
            });
        });
    app.voice_keyer.show_window = open;
}

/// Kluczuje PTT (jeśli włączone i CAT połączony), odtwarza komunikat, zwalnia PTT.
///
/// Trwa najwyżej jedno takie zadanie (`10B.1g`, `F-HIGH-07`). Nadawanie przez PTT kończy się po
/// utracie fokusu okna i po otwarciu okna modalnego ([`SpLogApp::release_ptt_on_focus_loss`]).
pub(super) fn transmit_message(msg: &VoiceKeyerMessage, app: &mut SpLogApp) {
    if !msg.enabled {
        return;
    }
    let connected = app.cat.connected;
    let was_already_transmitting = app.cat.rig_state.ptt || app.cat.ptt_active;
    let key_ptt = msg.ptt && connected && !was_already_transmitting;

    // Bramki wejściowe F-17 dla ścieżki operatorskiej: modal, fokus okna i IME.
    // Fokus pola tekstowego nie blokuje voice keyera (to nie jest wpisywanie znaku).
    if key_ptt {
        let gates = app.ptt.gates;
        let lang = app.gui.appearance.language;
        if !gates.window_focused {
            app.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Warning,
                tr(key::VOICE_BLOCKED_NO_FOCUS, lang),
            );
            return;
        }
        if gates.ime_composing {
            app.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Warning,
                tr(key::VOICE_BLOCKED_IME, lang),
            );
            return;
        }
        if gates.modal_open {
            app.gui.chrome.push_status_toast(
                crate::gui::state::ToastSeverity::Warning,
                tr(key::VOICE_BLOCKED_MODAL, lang),
            );
            return;
        }
    }

    if key_ptt && let Some(busy) = app.programs_transmit() {
        app.warn(busy);
        return;
    }

    let snap = app.cat.runtime.snapshot();
    let tx_rig = snap
        .active_tx
        .as_ref()
        .map(|t| t.rig_id.clone())
        .or_else(|| snap.active_rx.as_ref().map(|r| r.rig_id.clone()));
    let refusal = if key_ptt && tx_rig.is_none() {
        Some(key::VOICE_BLOCKED_NO_RIG)
    } else {
        None
    };
    let task = app
        .voice_keyer
        .tx
        .begin(key_ptt || was_already_transmitting);
    let refusal = refusal.or(task.is_none().then_some(key::VOICE_BLOCKED_BUSY));
    let (None, Some(task)) = (refusal, task) else {
        let reason = refusal.unwrap_or(key::VOICE_BLOCKED_BUSY);
        app.gui.chrome.push_status_toast(
            crate::gui::state::ToastSeverity::Warning,
            tr(reason, app.gui.appearance.language),
        );
        return;
    };
    let rt = app.cat.runtime.clone();
    let notices = app.runtime.notice_sender();

    let msg_clone = msg.clone();
    tokio::spawn(async move {
        if let Some(wav_path) = msg_clone
            .wav_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            let probe_path = std::path::PathBuf::from(wav_path);
            match tokio::task::spawn_blocking(move || {
                crate::media::voice_keyer::probe_wav_file(&probe_path)
            })
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    log::warn!("VoiceKeyer WAV probe failed before PTT: {e}");
                    notices.send(
                        crate::gui::state::ToastSeverity::Error,
                        crate::core::i18n::Msg::new(crate::core::i18n::key::PLUGIN_VOICE_REFUSED)
                            .arg("err", e.to_string()),
                    );
                    return;
                }
                Err(e) => {
                    log::warn!("VoiceKeyer WAV probe task failed: {e}");
                    return;
                }
            }
        }

        let report = |error: String| {
            notices.send(
                crate::gui::state::ToastSeverity::Error,
                crate::core::i18n::Msg::new(crate::core::i18n::key::PLUGIN_VOICE_REFUSED)
                    .arg("err", error),
            );
        };
        let limit = std::time::Duration::from_millis(1500);
        if key_ptt && let Some(ref rig_id) = tx_rig {
            task.run(
                msg_clone.repeat,
                limit,
                || async {
                    match rt.request_tx_confirmed(rig_id.clone(), limit).await {
                        Ok(()) => {
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                            true
                        }
                        Err(e) => {
                            log::error!("VoiceKeyer PTT request rejected by TxArbiter: {e}");
                            report(e.to_string());
                            false
                        }
                    }
                },
                || async {
                    let m2 = msg_clone.clone();
                    let slot = task.slot();
                    let played = tokio::task::spawn_blocking(move || {
                        crate::media::voice_keyer::play_message_once(&m2, &|| slot.stop_requested())
                    })
                    .await;
                    match played {
                        Ok(Ok(())) => true,
                        Ok(Err(e)) => {
                            log::warn!("VoiceKeyer playback failed: {e}");
                            report(e.to_string());
                            false
                        }
                        Err(e) => {
                            log::warn!("VoiceKeyer playback task failed: {e}");
                            false
                        }
                    }
                },
                || async {
                    let released = rt.release_tx_confirmed(rig_id.clone(), limit).await;
                    if let Err(error) = &released {
                        log::error!("VoiceKeyer PTT release failed: {error}");
                        rt.resync_tx(rig_id.clone(), limit);
                    }
                    released.is_ok()
                },
            )
            .await;
        } else if !key_ptt {
            let m2 = msg_clone.clone();
            let slot = task.slot();
            match tokio::task::spawn_blocking(move || {
                crate::media::voice_keyer::play_message_until(&m2, &|| slot.stop_requested())
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    log::warn!("VoiceKeyer playback failed: {e}");
                    report(e.to_string());
                }
                Err(e) => log::warn!("VoiceKeyer playback task failed: {e}"),
            }
        }
    });
}

/// Usuwa slot. Nagranie usuwanego slotu jest przerywane, a nagranie slotu dalej na liście
/// przechodzi na jego nowy numer — zapis nie trafi do innego slotu (`10B.1h`, `F-MED-15`).
pub(super) fn remove_slot(app: &mut SpLogApp, idx: usize) {
    app.config.voice_keyer_messages.remove(idx);
    app.voice_keyer.active = None;
    match app.voice_keyer.recording {
        Some(recording) if recording == idx => {
            if let Err(e) = AudioRecorder::stop_recording_of(RecordingOwner::VoiceKeyer) {
                log::warn!("Failed to stop the voice keyer recording: {e}");
            }
            app.voice_keyer.recording = None;
        }
        Some(recording) if recording > idx => app.voice_keyer.recording = Some(recording - 1),
        _ => {}
    }
    app.save_station_config();
}

/// Rozpoczyna lub kończy nagrywanie slotu do pliku `recordings/voice_keyer/fN.wav` w katalogu
/// danych użytkownika.
pub(super) fn toggle_recording(app: &mut SpLogApp, idx: usize) {
    if app.voice_keyer.recording == Some(idx) {
        let rec_dir = app.voice_keyer_recordings_dir();
        // Po usunięciu slotu numery się przesuwają, więc `fN.wav` może należeć do innego.
        let others: Vec<String> = app
            .config
            .voice_keyer_messages
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != idx)
            .filter_map(|(_, message)| message.wav_path.clone())
            .collect();
        let path = AudioRecorder::free_path(&rec_dir, &format!("f{}", idx + 1), |path| {
            others
                .iter()
                .any(|other| std::path::Path::new(other) == path)
        });
        match AudioRecorder::stop_and_save(RecordingOwner::VoiceKeyer, &path) {
            Ok(saved) => {
                if let Some(msg) = app.config.voice_keyer_messages.get_mut(idx) {
                    msg.wav_path = Some(saved.to_string_lossy().to_string());
                }
                app.save_station_config();
            }
            Err(e) => {
                log::warn!("Failed to save voice keyer recording: {e}");
                app.report_recorder_error(&e);
            }
        }
        app.voice_keyer.recording = None;
    } else if app.voice_keyer.recording.is_some() {
        app.report_recorder_error(&AudioRecorderError::Busy(RecordingOwner::VoiceKeyer));
    } else {
        match AudioRecorder::start_recording(RecordingOwner::VoiceKeyer, &app.recordings_dir()) {
            Ok(()) => app.voice_keyer.recording = Some(idx),
            Err(e) => {
                log::warn!("Failed to start recording: {e}");
                app.report_recorder_error(&e);
            }
        }
    }
}
