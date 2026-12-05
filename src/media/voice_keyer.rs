// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Voice keyer (SSB) — odtwarzanie zapowiedzi z plików WAV przez kartę
//! dźwiękową oraz pomocnicza logika wyboru slotów F1..F8.

use crate::core::station::VoiceKeyerMessage;
use rodio::{Decoder, DeviceSinkBuilder, Player, Source};
use std::fs::File;
use std::io::BufReader;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Debug)]
pub enum VoiceKeyerError {
    OpenFile(String),
    Decode(String),
    OpenSink(String),
    /// Ścieżka spoza katalogu nagrań voice keyera (polecenie wtyczki).
    DisallowedPath(String),
}

impl std::fmt::Display for VoiceKeyerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OpenFile(detail) => write!(f, "Cannot open WAV file: {detail}"),
            Self::Decode(detail) => write!(f, "Unsupported audio format: {detail}"),
            Self::OpenSink(detail) => write!(f, "No audio output device: {detail}"),
            Self::DisallowedPath(name) => write!(
                f,
                "only a .wav file name from the voice keyer recordings folder is allowed: {name:?}"
            ),
        }
    }
}

impl std::error::Error for VoiceKeyerError {}

/// Najdłuższy komunikat głosowy wtyczki; dłuższe odtwarzanie jest przerywane (B-10).
pub const MAX_PLUGIN_VOICE_DURATION: Duration = Duration::from_secs(120);

/// Katalog nagrań voice keyera (`recordings/voice_keyer`, jak przy nagrywaniu slotów).
pub fn recordings_dir() -> std::path::PathBuf {
    std::path::Path::new("recordings").join("voice_keyer")
}

/// Ścieżka nagrania dla polecenia wtyczki `send_voice` (B-10).
///
/// Wtyczka może wskazać wyłącznie samą nazwę pliku `.wav` z [`recordings_dir`]: ścieżki
/// bezwzględne, separatory katalogów, `..` i nazwy dysków są odrzucane.
pub fn plugin_recording_path(name: &str) -> Result<std::path::PathBuf, VoiceKeyerError> {
    let name = name.trim();
    let mut components = std::path::Path::new(name).components();
    let single_file = matches!(
        (components.next(), components.next()),
        (Some(std::path::Component::Normal(_)), None)
    );
    let valid = single_file
        && name.len() > ".wav".len()
        && name.to_ascii_lowercase().ends_with(".wav")
        && !name.contains(['/', '\\', ':'])
        && !name.contains("..")
        && !name.chars().any(char::is_control);
    if valid {
        Ok(recordings_dir().join(name))
    } else {
        Err(VoiceKeyerError::DisallowedPath(name.to_string()))
    }
}

/// Otwiera i dekoduje plik WAV bez odtwarzania. Wtyczka sprawdza nagranie **przed**
/// żądaniem PTT, aby brakujący lub uszkodzony plik nie kluczował nadajnika (B-10).
/// Zwraca długość nagrania, jeśli dekoder ją zna.
pub fn probe_wav_file(path: &std::path::Path) -> Result<Option<Duration>, VoiceKeyerError> {
    let file = File::open(path).map_err(|e| VoiceKeyerError::OpenFile(e.to_string()))?;
    let source =
        Decoder::new(BufReader::new(file)).map_err(|e| VoiceKeyerError::Decode(e.to_string()))?;
    Ok(source.total_duration())
}

/// Globalna flaga zatrzymania odtwarzania w pętli (np. CQ loop).
static STOP_PLAYBACK: AtomicBool = AtomicBool::new(false);
static PLAYBACK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Żąda zatrzymania odtwarzania komunikatu.
pub fn request_stop() {
    STOP_PLAYBACK.store(true, Ordering::SeqCst);
}

/// Zwraca `true`, jeśli zgłoszono zatrzymanie odtwarzania.
pub fn is_stop_requested() -> bool {
    STOP_PLAYBACK.load(Ordering::SeqCst)
}

/// Resetuje flagę zatrzymania przed serią powtórzeń.
pub fn clear_stop_request() {
    STOP_PLAYBACK.store(false, Ordering::SeqCst);
}

/// Odtwarza plik WAV do domyślnego urządzenia wyjściowego (blokujące, przerywalne przez `request_stop`).
pub fn play_wav_file(path: &str) -> Result<(), VoiceKeyerError> {
    request_stop();
    let _guard = PLAYBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    STOP_PLAYBACK.store(false, Ordering::SeqCst);

    let file = File::open(path).map_err(|e| VoiceKeyerError::OpenFile(e.to_string()))?;
    let source =
        Decoder::new(BufReader::new(file)).map_err(|e| VoiceKeyerError::Decode(e.to_string()))?;
    let sink = DeviceSinkBuilder::open_default_sink()
        .map_err(|e| VoiceKeyerError::OpenSink(e.to_string()))?;
    let player = Player::connect_new(sink.mixer());
    player.append(source);
    wait_until_done_or_stopped(&player);
    Ok(())
}

/// Odtwarza pojedynczy cykl komunikatu voice keyer'a bez pętli powtarzania.
pub fn play_message_once(msg: &VoiceKeyerMessage) -> Result<(), VoiceKeyerError> {
    let mut single = msg.clone();
    single.repeat = false;
    play_message(&single)
}

/// Odtwarza komunikat voice keyer'a. Gdy plik WAV nie jest ustawiony,
/// generuje krótki sygnał testowy (sine 800 Hz).
pub fn play_message(msg: &VoiceKeyerMessage) -> Result<(), VoiceKeyerError> {
    request_stop();
    let _guard = PLAYBACK_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    STOP_PLAYBACK.store(false, Ordering::SeqCst);

    let sink = DeviceSinkBuilder::open_default_sink()
        .map_err(|e| VoiceKeyerError::OpenSink(e.to_string()))?;
    let player = Player::connect_new(sink.mixer());

    let wav_path = msg
        .wav_path
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .map(std::string::ToString::to_string);

    if let Some(path) = wav_path {
        let file = File::open(&path).map_err(|e| VoiceKeyerError::OpenFile(e.to_string()))?;
        let source = Decoder::new(BufReader::new(file))
            .map_err(|e| VoiceKeyerError::Decode(e.to_string()))?;
        if msg.repeat {
            player.append(source.repeat_infinite());
            wait_for_stop(&player);
        } else {
            player.append(source);
            wait_until_done_or_stopped(&player);
        }
    } else {
        let tone = rodio::source::SineWave::new(800.0)
            .take_duration(Duration::from_millis(700))
            .amplify(0.25);
        if msg.repeat {
            player.append(tone.repeat_infinite());
            wait_for_stop(&player);
        } else {
            player.append(tone);
            wait_until_done_or_stopped(&player);
        }
    }
    Ok(())
}

/// Oczekuje na żądanie zatrzymania (dla trybu pętli).
fn wait_for_stop(player: &Player) {
    while !STOP_PLAYBACK.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(40));
    }
    player.stop();
}

/// Oczekuje na koniec odtwarzania lub żądanie `request_stop()`.
fn wait_until_done_or_stopped(player: &Player) {
    while !player.empty() && !STOP_PLAYBACK.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(40));
    }
    player.stop();
}

/// Zwraca indeks następnego włączonego slotu (z zawinięciem, pomija wyłączone).
pub fn next_enabled_index(messages: &[VoiceKeyerMessage], current: Option<usize>) -> Option<usize> {
    let count = messages.len();
    if count == 0 {
        return None;
    }
    let start = current.map_or(0, |c| (c + 1) % count);
    for i in 0..count {
        let idx = (start + i) % count;
        if messages[idx].enabled {
            return Some(idx);
        }
    }
    None
}

/// Zwraca indeks poprzedniego włączonego slotu (z zawinięciem, pomija wyłączone).
pub fn prev_enabled_index(messages: &[VoiceKeyerMessage], current: Option<usize>) -> Option<usize> {
    let count = messages.len();
    if count == 0 {
        return None;
    }
    let start = current.map_or(count - 1, |c| (c + count - 1) % count);
    for i in 0..count {
        let idx = (start + count - i) % count;
        if messages[idx].enabled {
            return Some(idx);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_recordings_are_confined_to_the_recordings_folder() {
        assert_eq!(
            plugin_recording_path("f1.wav").unwrap(),
            recordings_dir().join("f1.wav")
        );
        assert_eq!(
            plugin_recording_path(" CQ_Contest.WAV ").unwrap(),
            recordings_dir().join("CQ_Contest.WAV")
        );
        for name in [
            "../../secret.wav",
            "..\\secret.wav",
            "C:/Windows/Media/tada.wav",
            "C:tada.wav",
            "/etc/passwd.wav",
            "sub/f1.wav",
            ".wav",
            "f1.mp3",
            "f\u{7}1.wav",
            "",
        ] {
            assert!(
                matches!(
                    plugin_recording_path(name),
                    Err(VoiceKeyerError::DisallowedPath(_))
                ),
                "{name:?} must be refused"
            );
        }
    }

    #[test]
    fn probing_a_missing_wav_fails_before_any_transmission() {
        let missing = recordings_dir().join("s17a-does-not-exist.wav");
        assert!(matches!(
            probe_wav_file(&missing),
            Err(VoiceKeyerError::OpenFile(_))
        ));
    }

    fn msg(enabled: bool) -> VoiceKeyerMessage {
        VoiceKeyerMessage {
            enabled,
            ..Default::default()
        }
    }

    #[test]
    fn next_skips_disabled_and_wraps() {
        let msgs = vec![msg(true), msg(false), msg(true), msg(false)];
        assert_eq!(next_enabled_index(&msgs, None), Some(0));
        assert_eq!(next_enabled_index(&msgs, Some(0)), Some(2));
        assert_eq!(next_enabled_index(&msgs, Some(2)), Some(0));
    }

    #[test]
    fn prev_skips_disabled_and_wraps() {
        let msgs = vec![msg(true), msg(false), msg(true), msg(false)];
        assert_eq!(prev_enabled_index(&msgs, None), Some(2));
        assert_eq!(prev_enabled_index(&msgs, Some(0)), Some(2));
        assert_eq!(prev_enabled_index(&msgs, Some(2)), Some(0));
    }

    #[test]
    fn empty_returns_none() {
        let msgs: Vec<VoiceKeyerMessage> = vec![];
        assert_eq!(next_enabled_index(&msgs, None), None);
        assert_eq!(prev_enabled_index(&msgs, None), None);
    }

    #[test]
    fn all_disabled_returns_none() {
        let msgs = vec![msg(false), msg(false)];
        assert_eq!(next_enabled_index(&msgs, None), None);
        assert_eq!(prev_enabled_index(&msgs, None), None);
    }
}
