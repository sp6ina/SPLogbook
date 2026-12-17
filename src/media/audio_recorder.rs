// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Natywny rejestrator i odtwarzacz audio łączności (Audio QSO Memo)
// Wykorzystuje podsystem Windows Multimedia (winmm.dll MCI) bez zewnętrznych zależności.

use log::info;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug)]
pub enum AudioRecorderError {
    InvalidMciCommand,
    MciError(u32),
    NotRecording,
    Io(String),
}

impl std::fmt::Display for AudioRecorderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidMciCommand => write!(f, "Invalid characters in MCI command"),
            Self::MciError(code) => write!(f, "MCI error code: {code}"),
            Self::NotRecording => write!(f, "Recording was not active"),
            Self::Io(detail) => write!(f, "Audio recorder I/O error: {detail}"),
        }
    }
}

impl std::error::Error for AudioRecorderError {}

static IS_RECORDING: AtomicBool = AtomicBool::new(false);
static IS_PLAYING: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
unsafe extern "system" {
    fn mciSendStringW(
        lpstrCommand: *const u16,
        lpstrReturnString: *mut u16,
        uReturnLength: u32,
        hwndCallback: usize,
    ) -> u32;
}

#[cfg(not(target_os = "windows"))]
static RECORDING: std::sync::Mutex<Option<process::Recording>> = std::sync::Mutex::new(None);
#[cfg(not(target_os = "windows"))]
static PLAYER: process::Player = process::Player::new(&IS_PLAYING);

/// Nagrywanie i odtwarzanie programami systemu (`arecord`/`pw-record`, `aplay`/`pw-play`).
///
/// `10B.1g` (`F-HIGH-11`): plik tymczasowy ma losową nazwę i powstaje w katalogu dostępnym
/// tylko dla użytkownika, obok docelowych nagrań, a nie pod przewidywalną nazwą w `/tmp`.
/// Program nagrywający jest kończony sygnałem, po którym uzupełnia nagłówek WAV.
#[cfg(not(target_os = "windows"))]
mod process {
    use super::AudioRecorderError;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// Podkatalog na niedokończone nagrania.
    const TEMP_SUBDIR: &str = ".unfinished";
    /// Czas na zapisanie nagłówka WAV, zanim program nagrywający zostanie zabity.
    const FINISH_LIMIT: Duration = Duration::from_millis(1000);
    /// Nagłówek WAV bez próbek: RIFF (12 B), `fmt ` (24 B) i nagłówek `data` (8 B).
    const EMPTY_WAV_LEN: u64 = 44;
    const POLL: Duration = Duration::from_millis(10);

    const SIGINT: i32 = 2;

    fn io_error(context: &str, error: &std::io::Error) -> AudioRecorderError {
        AudioRecorderError::Io(format!("{context}: {error}"))
    }

    /// Prosi proces o zakończenie (`SIGINT`, jak Ctrl+C); po [`FINISH_LIMIT`] zabija go.
    fn finish(child: &mut Child) {
        #[allow(unsafe_code)]
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        if let Ok(pid) = i32::try_from(child.id()) {
            // SAFETY: `kill` nie przyjmuje wskaźników. Proces nie został jeszcze odebrany
            // (`try_wait` powyżej), więc jego numer nie mógł zostać użyty ponownie.
            #[allow(unsafe_code)]
            unsafe {
                kill(pid, SIGINT);
            }
        }
        let deadline = Instant::now() + FINISH_LIMIT;
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(POLL);
        }
        log::warn!("the audio recorder did not finish in time and was killed");
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Rezerwuje plik o losowej nazwie (`0600`, `create_new`) w prywatnym katalogu (`0700`).
    fn reserve_temp_file(dir: &Path) -> std::io::Result<PathBuf> {
        let private = dir.join(TEMP_SUBDIR);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&private)?;
        // Katalog, nie dowiązanie: `create` akceptuje także istniejące dowiązanie do katalogu.
        if !std::fs::symlink_metadata(&private)?.is_dir() {
            return Err(std::io::Error::other(
                "the recording folder is not a folder",
            ));
        }
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700))?;
        let path = private.join(format!("rec_{:032x}.wav", rand::random::<u128>()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok(path)
    }

    /// Uruchamia pierwszy dostępny program; ścieżka jest ostatnim argumentem.
    fn spawn_first(programs: &[(&str, &[&str])], path: &Path) -> std::io::Result<Child> {
        let mut last = std::io::Error::from(std::io::ErrorKind::NotFound);
        for (program, args) in programs {
            match Command::new(program).args(*args).arg(path).spawn() {
                Ok(child) => return Ok(child),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Nagranie w toku.
    pub(super) struct Recording {
        child: Child,
        temp: PathBuf,
    }

    impl Recording {
        pub(super) fn start(
            dir: &Path,
            programs: &[(&str, &[&str])],
        ) -> Result<Self, AudioRecorderError> {
            let temp = reserve_temp_file(dir)
                .map_err(|e| io_error("Nie udało się utworzyć pliku nagrania", &e))?;
            match spawn_first(programs, &temp) {
                Ok(child) => Ok(Self { child, temp }),
                Err(e) => {
                    let _ = std::fs::remove_file(&temp);
                    Err(io_error("Nie udało się uruchomić nagrywania", &e))
                }
            }
        }

        /// Kończy nagranie i przenosi je pod `output`. Brak pliku albo próbek to błąd.
        pub(super) fn save(mut self, output: &Path) -> Result<(), AudioRecorderError> {
            finish(&mut self.child);
            let recorded = std::fs::symlink_metadata(&self.temp)
                .is_ok_and(|meta| meta.is_file() && meta.len() > EMPTY_WAV_LEN);
            if !recorded {
                let _ = std::fs::remove_file(&self.temp);
                return Err(AudioRecorderError::Io(
                    "program nagrywający nie zapisał dźwięku".to_string(),
                ));
            }
            // `arecord` zakłada plik od nowa z własnymi prawami.
            let saved =
                std::fs::set_permissions(&self.temp, std::fs::Permissions::from_mode(0o600))
                    .and_then(|()| move_file(&self.temp, output));
            // Nieudane przeniesienie nie kasuje nagrania; komunikat podaje jego miejsce.
            saved.map_err(|e| {
                let context = format!("Błąd zapisu pliku WAV (nagranie: {})", self.temp.display());
                io_error(&context, &e)
            })
        }

        pub(super) fn discard(mut self) {
            finish(&mut self.child);
            let _ = std::fs::remove_file(&self.temp);
        }
    }

    /// Atomowe przeniesienie; między systemami plików przez kopię obok celu.
    fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        let mut partial = to.as_os_str().to_owned();
        partial.push(format!(".{:016x}.part", rand::random::<u64>()));
        let partial = PathBuf::from(partial);
        let copied = std::fs::copy(from, &partial).and_then(|_| std::fs::rename(&partial, to));
        let leftover = if copied.is_ok() { from } else { &partial };
        let _ = std::fs::remove_file(leftover);
        copied
    }

    /// Odtwarzanie w toku. Wątek pomocniczy odbiera zakończony proces (bez zombie) i zeruje
    /// flagę odtwarzania.
    pub(super) struct Player {
        current: Mutex<(u64, Option<Child>)>,
        playing: &'static AtomicBool,
    }

    impl Player {
        pub(super) const fn new(playing: &'static AtomicBool) -> Self {
            Self {
                current: Mutex::new((0, None)),
                playing,
            }
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, (u64, Option<Child>)> {
            self.current
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        pub(super) fn play(
            &'static self,
            path: &Path,
            programs: &[(&str, &[&str])],
        ) -> Result<(), AudioRecorderError> {
            self.stop();
            let child = spawn_first(programs, path)
                .map_err(|e| io_error("Nie udało się uruchomić odtwarzacza audio", &e))?;
            let mut current = self.lock();
            current.0 += 1;
            current.1 = Some(child);
            let generation = current.0;
            self.playing.store(true, Ordering::SeqCst);
            drop(current);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(POLL * 5);
                    let mut current = self.lock();
                    if current.0 != generation {
                        return;
                    }
                    let running = current
                        .1
                        .as_mut()
                        .is_some_and(|child| matches!(child.try_wait(), Ok(None)));
                    if !running {
                        current.1 = None;
                        self.playing.store(false, Ordering::SeqCst);
                        return;
                    }
                }
            });
            Ok(())
        }

        pub(super) fn stop(&self) {
            let mut current = self.lock();
            current.0 += 1;
            if let Some(mut child) = current.1.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.playing.store(false, Ordering::SeqCst);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// „Program nagrywający”: kończy plik dopiero po `SIGINT`, jak `arecord`.
        const RECORDER: &str = r#"rm -f "$0"; printf 'RIFF' > "$0"
            trap 'printf "%060d" 7 >> "$0"; exit 1' INT
            while :; do sleep 0.02; done"#;

        fn entries(dir: &Path) -> Vec<PathBuf> {
            std::fs::read_dir(dir)
                .map(|read| read.map(|e| e.unwrap().path()).collect())
                .unwrap_or_default()
        }

        fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !ready() {
                assert!(Instant::now() < deadline, "{what}");
                std::thread::sleep(POLL);
            }
        }

        #[test]
        fn f_high_11_recording_is_private_and_finished_by_the_recorder() {
            let root = tempfile::tempdir().unwrap();
            let private = root.path().join(TEMP_SUBDIR);
            let programs: &[(&str, &[&str])] =
                &[("splog-no-such-recorder", &[]), ("sh", &["-c", RECORDER])];
            let recording = Recording::start(root.path(), programs).unwrap();
            let temp = recording.temp.clone();
            assert_eq!(temp.parent(), Some(private.as_path()));
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&private), 0o700);
            wait_for("the recorder starts", || {
                std::fs::read(&temp).is_ok_and(|data| data == b"RIFF")
            });

            let output = root.path().join("f1.wav");
            recording.save(&output).unwrap();
            let saved = std::fs::read(&output).unwrap();
            assert_eq!(saved.len(), 64, "the header was completed after SIGINT");
            assert_eq!(mode(&output), 0o600);
            assert_eq!(entries(&private), [] as [PathBuf; 0]);

            // Nieudany zapis nie kasuje nagrania.
            let kept = Recording::start(root.path(), programs).unwrap();
            let kept_temp = kept.temp.clone();
            wait_for("the recorder starts", || {
                std::fs::read(&kept_temp).is_ok_and(|data| data == b"RIFF")
            });
            let missing = root.path().join("missing").join("f2.wav");
            let error = kept.save(&missing).unwrap_err().to_string();
            assert!(error.contains(&kept_temp.display().to_string()), "{error}");
            assert_eq!(std::fs::read(&kept_temp).unwrap().len(), 64);
            std::fs::remove_file(&kept_temp).unwrap();

            // Kolejne nagranie ma inną nazwę.
            let other = Recording::start(root.path(), programs).unwrap();
            assert_ne!(other.temp, temp);
            other.discard();
            assert_eq!(entries(&private), [] as [PathBuf; 0]);
        }

        #[test]
        fn f_high_11_reserved_file_is_new_and_readable_only_by_the_user() {
            let root = tempfile::tempdir().unwrap();
            let path = reserve_temp_file(root.path()).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            // Podstawione dowiązanie zamiast katalogu.
            let trap = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(root.path(), trap.path().join(TEMP_SUBDIR)).unwrap();
            assert!(reserve_temp_file(trap.path()).is_err());
        }

        #[test]
        fn f_high_11_a_failed_recording_is_an_error() {
            let root = tempfile::tempdir().unwrap();
            let output = root.path().join("f1.wav");
            // Brak urządzenia: plik usunięty, pusty albo sam nagłówek.
            for script in ["rm -f \"$0\"", "true", "printf '%044d' 0 > \"$0\"; exit 1"] {
                let recording = Recording::start(root.path(), &[("sh", &["-c", script])]).unwrap();
                let result = recording.save(&output);
                assert!(matches!(result, Err(AudioRecorderError::Io(_))), "{script}");
                assert!(!output.exists(), "{script}");
            }
            let none = Recording::start(root.path(), &[("splog-no-such-recorder", &[])]);
            assert!(none.is_err());
            assert_eq!(entries(&root.path().join(TEMP_SUBDIR)), [] as [PathBuf; 0]);
        }

        #[test]
        fn f_high_11_a_recorder_that_ignores_the_signal_is_killed() {
            let root = tempfile::tempdir().unwrap();
            let script = "trap '' INT; while :; do sleep 0.02; done";
            let recording = Recording::start(root.path(), &[("sh", &["-c", script])]).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            let started = Instant::now();
            recording.discard();
            assert!(started.elapsed() < FINISH_LIMIT + Duration::from_secs(3));
        }

        #[test]
        fn f_high_11_finished_playback_is_reaped() {
            static PLAYING: AtomicBool = AtomicBool::new(false);
            static PLAYER: Player = Player::new(&PLAYING);
            let path = Path::new("x.wav");
            PLAYER.play(path, &[("sh", &["-c", "true"])]).unwrap();
            let pid = PLAYER.lock().1.as_ref().map(Child::id);
            wait_for("the flag is cleared", || !PLAYING.load(Ordering::SeqCst));
            assert!(PLAYER.lock().1.is_none());
            if let Some(pid) = pid {
                assert!(
                    !Path::new(&format!("/proc/{pid}")).exists(),
                    "no zombie process"
                );
            }

            // Zatrzymanie i nowe odtwarzanie: wątek starego nie zeruje flagi nowego.
            let long: &[(&str, &[&str])] = &[("sh", &["-c", "exec sleep 30"])];
            PLAYER.play(path, long).unwrap();
            PLAYER.play(path, long).unwrap();
            std::thread::sleep(POLL * 12);
            assert!(PLAYING.load(Ordering::SeqCst));
            PLAYER.stop();
            assert!(!PLAYING.load(Ordering::SeqCst));
            assert!(PLAYER.lock().1.is_none());
        }
    }
}

/// Ścieżka w poleceniu MCI (Windows). Cudzysłów kończyłby argument, a znak nowej linii albo
/// `NUL` polecenie, więc taka ścieżka jest odrzucana (`10B.1g`, `F-HIGH-11`).
#[cfg(any(target_os = "windows", test))]
fn mci_path(path: &Path) -> Result<String, AudioRecorderError> {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.contains(['"', '\r', '\n', '\0']) {
        return Err(AudioRecorderError::InvalidMciCommand);
    }
    Ok(text)
}

pub struct AudioRecorder;

impl AudioRecorder {
    /// Wysyła komendę MCI (UTF-16) do podsystemu Windows Multimedia
    #[cfg(target_os = "windows")]
    fn send_mci_cmd(cmd: &str) -> Result<(), AudioRecorderError> {
        use std::os::windows::ffi::OsStrExt;
        if cmd.contains(['\0', '\r', '\n']) {
            return Err(AudioRecorderError::InvalidMciCommand);
        }
        let wide: Vec<u16> = std::ffi::OsStr::new(cmd)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let res = unsafe { mciSendStringW(wide.as_ptr(), std::ptr::null_mut(), 0, 0) };
        if res == 0 {
            Ok(())
        } else {
            Err(AudioRecorderError::MciError(res))
        }
    }

    /// Rozpoczyna nagrywanie audio z karty dźwiękowej. `dir` to katalog nagrań użytkownika, w
    /// którym powstaje plik tymczasowy (Windows nagrywa do pamięci).
    pub fn start_recording(dir: &Path) -> Result<(), AudioRecorderError> {
        if IS_RECORDING.load(Ordering::SeqCst) {
            return Ok(());
        }

        info!("Rozpoczynanie nagrywania audio QSO...");

        #[cfg(target_os = "windows")]
        {
            let _ = dir;
            Self::send_mci_cmd("close splog_rec").ok();
            Self::send_mci_cmd("open new type waveaudio alias splog_rec")?;
            if let Err(e) = Self::send_mci_cmd("record splog_rec") {
                Self::send_mci_cmd("close splog_rec").ok();
                return Err(e);
            }
            IS_RECORDING.store(true, Ordering::SeqCst);
            Ok(())
        }

        #[cfg(not(target_os = "windows"))]
        {
            let recording = process::Recording::start(
                dir,
                &[
                    ("arecord", &["-q", "-f", "cd", "-t", "wav"]),
                    ("pw-record", &[]),
                ],
            )
            .inspect_err(|e| log::warn!("audio recording is not available: {e}"))?;
            *RECORDING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(recording);
            IS_RECORDING.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    /// Zatrzymuje nagrywanie i zapisuje do pliku WAV
    pub fn stop_and_save(output_path: &Path) -> Result<PathBuf, AudioRecorderError> {
        if !IS_RECORDING.load(Ordering::SeqCst) {
            return Err(AudioRecorderError::NotRecording);
        }

        if let Some(parent) = output_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        #[cfg(target_os = "windows")]
        {
            let abs_path = mci_path(output_path)?;
            let save_cmd = format!("save splog_rec \"{abs_path}\"");

            let save_res = Self::send_mci_cmd(&save_cmd);
            let _ = Self::send_mci_cmd("close splog_rec");
            IS_RECORDING.store(false, Ordering::SeqCst);
            save_res?;

            info!(
                "Pomyślnie zapisano nagranie łączności do: {}",
                output_path.display()
            );
            Ok(output_path.to_path_buf())
        }

        #[cfg(not(target_os = "windows"))]
        {
            let recording = RECORDING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            IS_RECORDING.store(false, Ordering::SeqCst);
            recording
                .ok_or(AudioRecorderError::NotRecording)?
                .save(output_path)?;
            info!(
                "Pomyślnie zapisano nagranie łączności do: {}",
                output_path.display()
            );
            Ok(output_path.to_path_buf())
        }
    }

    /// Odtwarza plik audio łączności
    pub fn play_audio(file_path: &Path) -> Result<(), AudioRecorderError> {
        Self::stop_audio().ok();

        #[cfg(target_os = "windows")]
        {
            let abs_path = mci_path(file_path)?;
            let open_cmd = format!("open \"{abs_path}\" type waveaudio alias splog_play");
            Self::send_mci_cmd(&open_cmd)?;
            if let Err(e) = Self::send_mci_cmd("play splog_play") {
                Self::send_mci_cmd("close splog_play").ok();
                return Err(e);
            }
            IS_PLAYING.store(true, Ordering::SeqCst);
            Ok(())
        }

        #[cfg(not(target_os = "windows"))]
        {
            PLAYER.play(file_path, &[("aplay", &["-q"]), ("pw-play", &[])])
        }
    }

    /// Zatrzymuje aktualnie odtwarzany plik
    pub fn stop_audio() -> Result<(), AudioRecorderError> {
        #[cfg(target_os = "windows")]
        {
            Self::send_mci_cmd("stop splog_play").ok();
            Self::send_mci_cmd("close splog_play").ok();
        }

        #[cfg(not(target_os = "windows"))]
        {
            PLAYER.stop();
        }

        IS_PLAYING.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Zatrzymuje nagrywanie audio i zwalnia zasoby bez zapisywania pliku.
    pub fn stop_recording() -> Result<(), AudioRecorderError> {
        if !IS_RECORDING.load(Ordering::SeqCst) {
            return Ok(());
        }

        #[cfg(target_os = "windows")]
        {
            let _ = Self::send_mci_cmd("stop splog_rec");
            let _ = Self::send_mci_cmd("close splog_rec");
        }

        #[cfg(not(target_os = "windows"))]
        {
            let recording = RECORDING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(recording) = recording {
                recording.discard();
            }
        }

        IS_RECORDING.store(false, Ordering::SeqCst);
        info!("Zatrzymano nagrywanie audio łączności");
        Ok(())
    }

    pub fn is_recording() -> bool {
        IS_RECORDING.load(Ordering::SeqCst)
    }

    pub fn is_playing() -> bool {
        IS_PLAYING.load(Ordering::SeqCst)
    }
}

/// Trait abstrakcji backendu rejestratora audio na potrzeby testów i izolacji od fizycznych urządzeń.
pub trait AudioRecorderBackend: Send + Sync {
    fn start(&mut self) -> Result<(), AudioRecorderError>;
    fn stop(&mut self) -> Result<(), AudioRecorderError>;
    fn flush(&mut self) -> Result<(), AudioRecorderError>;
    fn finalize(&mut self, output: &Path) -> Result<PathBuf, AudioRecorderError>;
    fn is_active(&self) -> bool;
}

/// Mock rejestratora audio działający wyłącznie w pamięci i plikach tymczasowych (zero fizycznego I/O).
pub struct MockAudioRecorderSession {
    worker: Option<std::thread::JoinHandle<()>>,
    stop_signal: std::sync::Arc<AtomicBool>,
    buffer: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    output_handle: Option<std::fs::File>,
    pub simulate_finalize_error: bool,
    is_active: bool,
}

impl Default for MockAudioRecorderSession {
    fn default() -> Self {
        Self::new()
    }
}

impl MockAudioRecorderSession {
    pub fn new() -> Self {
        Self {
            worker: None,
            stop_signal: std::sync::Arc::new(AtomicBool::new(false)),
            buffer: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            output_handle: None,
            simulate_finalize_error: false,
            is_active: false,
        }
    }

    pub fn start_mock(&mut self) -> Result<(), AudioRecorderError> {
        self.stop_signal.store(false, Ordering::SeqCst);
        self.is_active = true;
        let stop_flag = self.stop_signal.clone();
        let buf = self.buffer.clone();
        self.worker = Some(std::thread::spawn(move || {
            while !stop_flag.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(5));
                if let Ok(mut g) = buf.lock() {
                    g.extend_from_slice(&[0x55, 0xAA]);
                }
            }
        }));
        Ok(())
    }

    pub fn set_output_handle(&mut self, file: std::fs::File) {
        self.output_handle = Some(file);
    }

    pub fn has_output_handle(&self) -> bool {
        self.output_handle.is_some()
    }

    pub fn has_worker(&self) -> bool {
        self.worker.is_some()
    }

    pub fn stop_recording(&mut self) -> Result<(), AudioRecorderError> {
        if !self.is_active {
            return Ok(());
        }
        self.stop_signal.store(true, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.flush()?;
        self.output_handle.take();
        self.is_active = false;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), AudioRecorderError> {
        if let Ok(mut g) = self.buffer.lock() {
            g.clear();
        }
        Ok(())
    }

    pub fn finalize(&mut self, output: &Path) -> Result<PathBuf, AudioRecorderError> {
        if self.simulate_finalize_error {
            return Err(AudioRecorderError::Io(
                "Mock finalize I/O error".to_string(),
            ));
        }
        self.stop_recording()?;
        std::fs::write(output, b"RIFF....WAVEfmt ....data....")
            .map_err(|e| AudioRecorderError::Io(e.to_string()))?;
        Ok(output.to_path_buf())
    }

    pub fn is_active(&self) -> bool {
        self.is_active
    }
}

impl AudioRecorderBackend for MockAudioRecorderSession {
    fn start(&mut self) -> Result<(), AudioRecorderError> {
        self.start_mock()
    }

    fn stop(&mut self) -> Result<(), AudioRecorderError> {
        self.stop_recording()
    }

    fn flush(&mut self) -> Result<(), AudioRecorderError> {
        self.flush()
    }

    fn finalize(&mut self, output: &Path) -> Result<PathBuf, AudioRecorderError> {
        self.finalize(output)
    }

    fn is_active(&self) -> bool {
        self.is_active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_recorder_stop_finalizes_mock_recording() {
        let temp_dir =
            std::env::temp_dir().join(format!("splog_rec_test_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let target_file = temp_dir.join("test_out.wav");

        let mut session = MockAudioRecorderSession::new();
        session.start_mock().unwrap();
        assert!(session.is_active());

        let res = session.finalize(&target_file);
        assert!(res.is_ok());
        assert!(target_file.exists());
        assert!(!session.is_active());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn audio_recorder_stop_flushes_pending_data() {
        let mut session = MockAudioRecorderSession::new();
        session.start_mock().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));

        session.flush().unwrap();
        let buf_len = session.buffer.lock().unwrap().len();
        assert_eq!(buf_len, 0);
        let _ = session.stop_recording();
    }

    #[test]
    fn audio_recorder_stop_is_idempotent() {
        let mut session = MockAudioRecorderSession::new();
        session.start_mock().unwrap();
        assert!(session.is_active());

        assert!(session.stop_recording().is_ok());
        assert!(!session.is_active());
        // Drugie wywołanie jest bezpieczne i idempotentne
        assert!(session.stop_recording().is_ok());
        assert!(!session.is_active());
    }

    #[test]
    fn audio_recorder_stop_releases_worker() {
        let mut session = MockAudioRecorderSession::new();
        session.start_mock().unwrap();
        assert!(session.has_worker());

        session.stop_recording().unwrap();
        assert!(!session.has_worker());
    }

    #[test]
    fn audio_recorder_stop_releases_output_handle() {
        let temp_dir =
            std::env::temp_dir().join(format!("splog_rec_handle_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let handle_file = temp_dir.join("handle.wav");
        let file = std::fs::File::create(&handle_file).unwrap();

        let mut session = MockAudioRecorderSession::new();
        session.start_mock().unwrap();
        session.set_output_handle(file);
        assert!(session.has_output_handle());

        session.stop_recording().unwrap();
        assert!(!session.has_output_handle());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn audio_recorder_stop_propagates_finalize_error() {
        let temp_dir =
            std::env::temp_dir().join(format!("splog_rec_err_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let target_file = temp_dir.join("err_out.wav");

        let mut session = MockAudioRecorderSession::new();
        session.start_mock().unwrap();
        session.simulate_finalize_error = true;

        let res = session.finalize(&target_file);
        assert!(res.is_err());
        match res.unwrap_err() {
            AudioRecorderError::Io(msg) => assert!(msg.contains("Mock finalize I/O error")),
            other => panic!("Oczekiwano błędu Io, otrzymano: {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn audio_recorder_shutdown_is_bounded() {
        let mut session = MockAudioRecorderSession::new();
        session.start_mock().unwrap();

        let start = std::time::Instant::now();
        session.stop_recording().unwrap();
        let elapsed = start.elapsed();

        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "Shutdown workera trwał zbyt długo: {elapsed:?}"
        );
    }

    #[test]
    fn audio_recorder_test_does_not_open_physical_device() {
        // Weryfikacja, że MockAudioRecorderSession nie dotyka urządzeń fizycznych ani MCI
        let session = MockAudioRecorderSession::new();
        assert!(!session.is_active());
        assert!(!AudioRecorder::is_recording());
    }

    /// `10B.1g` (`F-HIGH-11`): ścieżka nie może zakończyć argumentu ani polecenia MCI.
    #[test]
    fn f_high_11_mci_paths_cannot_carry_a_second_command() {
        assert_eq!(
            mci_path(Path::new(r"C:\Users\Jan Nowak\f1.wav")).unwrap(),
            "C:/Users/Jan Nowak/f1.wav"
        );
        for bad in ["a\" alias x", "a\r\nclose all", "a\nb", "a\0b"] {
            assert!(
                matches!(
                    mci_path(Path::new(bad)),
                    Err(AudioRecorderError::InvalidMciCommand)
                ),
                "{bad:?}"
            );
        }
    }
}
