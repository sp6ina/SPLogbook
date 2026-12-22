// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Voice keyer (SSB) — odtwarzanie zapowiedzi z plików WAV przez kartę
//! dźwiękową oraz pomocnicza logika wyboru slotów F1..F8.

use crate::core::station::VoiceKeyerMessage;
use rodio::{Decoder, DeviceSinkBuilder, Player, Source};
use std::fs::File;
use std::io::BufReader;
use std::sync::Arc;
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

/// Katalog nagrań voice keyera w katalogu nagrań programu (`<dane>/recordings/voice_keyer`).
pub fn recordings_dir_in(recordings: &std::path::Path) -> std::path::PathBuf {
    recordings.join("voice_keyer")
}

/// Ścieżka nagrania dla polecenia wtyczki `send_voice` (B-10).
///
/// Wtyczka może wskazać wyłącznie samą nazwę pliku `.wav` z katalogu nagrań voice keyera
/// (`dir`, zob. [`recordings_dir_in`]): ścieżki
/// bezwzględne, separatory katalogów, `..` i nazwy dysków są odrzucane.
pub fn plugin_recording_path(
    dir: &std::path::Path,
    name: &str,
) -> Result<std::path::PathBuf, VoiceKeyerError> {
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
        Ok(dir.join(name))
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

/// Jedyne dozwolone zadanie nadawania Voice Keyera i jego żądanie zatrzymania (`10B.1g`,
/// `F-HIGH-07`).
///
/// Żądanie zatrzymania trwa do końca zadania. Flaga odtwarzacza ([`request_stop`]) do tego nie
/// wystarcza: zeruje ją każde rozpoczęcie odtwarzania, więc zatrzymanie zgłoszone podczas
/// oczekiwania na PTT przepadałoby.
#[derive(Debug, Default)]
pub struct VoiceTxSlot {
    active: AtomicBool,
    gated: AtomicBool,
    stop: AtomicBool,
}

impl VoiceTxSlot {
    /// Zajmuje miejsce dla nowego zadania; `None`, gdy poprzednie jeszcze trwa. `gated` —
    /// nadawanie przez PTT, które kończy się po utracie fokusu okna i po otwarciu modala.
    pub fn begin(self: &Arc<Self>, gated: bool) -> Option<VoiceTxTask> {
        self.active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()?;
        self.gated.store(gated, Ordering::SeqCst);
        self.stop.store(false, Ordering::SeqCst);
        Some(VoiceTxTask(Arc::clone(self)))
    }

    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Żąda zakończenia bieżącego zadania.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Czy trwa nadawanie przez PTT, którego jeszcze nie kazano zakończyć.
    pub fn is_gated_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
            && self.gated.load(Ordering::SeqCst)
            && !self.stop.load(Ordering::SeqCst)
    }
}

/// Trwające zadanie nadawania; porzucenie zwalnia miejsce (także po panice i przerwaniu).
#[derive(Debug)]
pub struct VoiceTxTask(Arc<VoiceTxSlot>);

impl VoiceTxTask {
    pub fn stop_requested(&self) -> bool {
        self.0.stop_requested()
    }

    /// Miejsce zadania dla wątku odtwarzającego ([`play_message_until`]).
    pub fn slot(&self) -> Arc<VoiceTxSlot> {
        Arc::clone(&self.0)
    }

    /// Cykle nadawania: PTT ON (`key_on`), komunikat (`play`), PTT OFF (`key_off`), pauza na
    /// nasłuch. Żądanie zatrzymania jest sprawdzane przed każdym kluczowaniem, po potwierdzeniu
    /// PTT i w pauzie, a PTT włączone przez `key_on` jest zawsze zwalniane. Wywołania zwracają
    /// `false`, gdy się nie udały; kończy to nadawanie.
    pub async fn run<On, Play, Off>(
        &self,
        repeat: bool,
        pause: Duration,
        mut key_on: impl FnMut() -> On,
        mut play: impl FnMut() -> Play,
        mut key_off: impl FnMut() -> Off,
    ) where
        On: Future<Output = bool>,
        Play: Future<Output = bool>,
        Off: Future<Output = bool>,
    {
        while !self.stop_requested() {
            if !key_on().await {
                return;
            }
            let played = !self.stop_requested() && play().await;
            if !key_off().await || !played || !repeat {
                return;
            }
            let step = Duration::from_millis(50);
            let mut waited = Duration::ZERO;
            while waited < pause && !self.stop_requested() {
                tokio::time::sleep(step).await;
                waited += step;
            }
        }
    }
}

impl Drop for VoiceTxTask {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::SeqCst);
    }
}

/// Globalna flaga zatrzymania odtwarzania w pętli (np. CQ loop).
static STOP_PLAYBACK: AtomicBool = AtomicBool::new(false);
static PLAYBACK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Żąda zatrzymania odtwarzania komunikatu.
pub fn request_stop() {
    STOP_PLAYBACK.store(true, Ordering::SeqCst);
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
    wait_until_done_or_stopped(&player, &|| false);
    Ok(())
}

/// Odtwarza pojedynczy cykl komunikatu voice keyer'a bez pętli powtarzania.
pub fn play_message_once(
    msg: &VoiceKeyerMessage,
    stopped: &dyn Fn() -> bool,
) -> Result<(), VoiceKeyerError> {
    let mut single = msg.clone();
    single.repeat = false;
    play_message_until(&single, stopped)
}

/// Odtwarza komunikat voice keyer'a aż do końca, [`request_stop`] albo rozpoczęcia innego.
pub fn play_message(msg: &VoiceKeyerMessage) -> Result<(), VoiceKeyerError> {
    play_message_until(msg, &|| false)
}

/// Jak [`play_message`], a ponadto kończy, gdy `stopped` zwróci `true` (zadanie nadawania
/// zatrzymane, zanim odtwarzacz wyzerował własną flagę).
///
/// Gdy plik WAV nie jest ustawiony, generuje krótki sygnał testowy (sine 800 Hz).
pub fn play_message_until(
    msg: &VoiceKeyerMessage,
    stopped: &dyn Fn() -> bool,
) -> Result<(), VoiceKeyerError> {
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
            wait_for_stop(&player, stopped);
        } else {
            player.append(source);
            wait_until_done_or_stopped(&player, stopped);
        }
    } else {
        let tone = rodio::source::SineWave::new(800.0)
            .take_duration(Duration::from_millis(700))
            .amplify(0.25);
        if msg.repeat {
            player.append(tone.repeat_infinite());
            wait_for_stop(&player, stopped);
        } else {
            player.append(tone);
            wait_until_done_or_stopped(&player, stopped);
        }
    }
    Ok(())
}

/// Oczekuje na żądanie zatrzymania (dla trybu pętli).
fn wait_for_stop(player: &Player, stopped: &dyn Fn() -> bool) {
    while !STOP_PLAYBACK.load(Ordering::SeqCst) && !stopped() {
        std::thread::sleep(Duration::from_millis(40));
    }
    player.stop();
}

/// Oczekuje na koniec odtwarzania lub żądanie `request_stop()`.
fn wait_until_done_or_stopped(player: &Player, stopped: &dyn Fn() -> bool) {
    while !player.empty() && !STOP_PLAYBACK.load(Ordering::SeqCst) && !stopped() {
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
    use std::path::Path;

    #[test]
    fn plugin_recordings_are_confined_to_the_recordings_folder() {
        assert_eq!(
            plugin_recording_path(Path::new("rec"), "f1.wav").unwrap(),
            Path::new("rec").join("f1.wav")
        );
        assert_eq!(
            plugin_recording_path(Path::new("rec"), " CQ_Contest.WAV ").unwrap(),
            Path::new("rec").join("CQ_Contest.WAV")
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
                    plugin_recording_path(Path::new("rec"), name),
                    Err(VoiceKeyerError::DisallowedPath(_))
                ),
                "{name:?} must be refused"
            );
        }
    }

    #[test]
    fn probing_a_missing_wav_fails_before_any_transmission() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("s17a-does-not-exist.wav");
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

    /// `10B.1g` (`F-HIGH-07`): najwyżej jedno zadanie; zatrzymanie trwa do jego końca i nie
    /// przechodzi na następne.
    #[test]
    fn f_high_07_only_one_voice_transmission_at_a_time() {
        let slot = Arc::new(VoiceTxSlot::default());
        assert!(!slot.is_gated_active());
        let task = slot.begin(true).expect("free");
        assert!(slot.is_gated_active());
        assert!(slot.begin(true).is_none(), "a second click starts nothing");
        assert!(!task.stop_requested());
        slot.request_stop();
        assert!(task.stop_requested() && !slot.is_gated_active());
        drop(task);

        let task = slot.begin(false).expect("free again");
        assert!(!task.stop_requested(), "a new task starts clean");
        assert!(!slot.is_gated_active(), "playback without PTT is not gated");
    }

    /// Przebieg zadania: zapis kroków i żądanie zatrzymania w trakcie wskazanego kroku.
    async fn voice_steps(repeat: bool, stop_during: &str) -> Vec<&'static str> {
        let slot = Arc::new(VoiceTxSlot::default());
        let task = slot.begin(true).unwrap();
        let steps = std::cell::RefCell::new(Vec::new());
        let step = |name: &'static str| {
            steps.borrow_mut().push(name);
            if name == stop_during || steps.borrow().len() >= 9 {
                slot.request_stop();
            }
            std::future::ready(true)
        };
        task.run(
            repeat,
            Duration::from_millis(100),
            || step("on"),
            || step("play"),
            || step("off"),
        )
        .await;
        steps.into_inner()
    }

    /// `10B.1g` (`F-HIGH-07`): po żądaniu zatrzymania nadajnik nie jest kluczowany ponownie, a
    /// każde PTT ON ma swoje PTT OFF — także gdy zatrzymanie przyszło w trakcie oczekiwania na
    /// potwierdzenie PTT.
    #[tokio::test(start_paused = true)]
    async fn f_high_07_a_stopped_loop_never_keys_again() {
        assert_eq!(voice_steps(false, "").await, ["on", "play", "off"]);
        assert_eq!(voice_steps(true, "on").await, ["on", "off"]);
        assert_eq!(voice_steps(true, "play").await, ["on", "play", "off"]);
        assert_eq!(voice_steps(true, "off").await, ["on", "play", "off"]);
        assert_eq!(voice_steps(true, "").await.len(), 9, "the loop repeats");
    }

    /// Błąd odtwarzania zwalnia PTT i kończy pętlę; odmowa PTT nie odtwarza komunikatu.
    #[tokio::test(start_paused = true)]
    async fn f_high_07_errors_end_the_loop_with_ptt_off() {
        for (keyed, played, expected) in [(false, true, (0, 0)), (true, false, (1, 1))] {
            let slot = Arc::new(VoiceTxSlot::default());
            let task = slot.begin(true).unwrap();
            let (mut plays, mut releases) = (0, 0);
            task.run(
                true,
                Duration::from_millis(100),
                || std::future::ready(keyed),
                || {
                    plays += 1;
                    std::future::ready(played)
                },
                || {
                    releases += 1;
                    std::future::ready(true)
                },
            )
            .await;
            assert_eq!((plays, releases), expected);
        }
    }
}
