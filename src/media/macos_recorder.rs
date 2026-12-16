// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Nagrywanie z domyślnego wejścia dźwięku na macOS (CoreAudio przez `cpal`).
//!
//! System nie ma odpowiednika `arecord`, więc nagranie powstaje w procesie. Strumień `cpal`
//! żyje w jednym wątku, który zapisuje próbki (mono, 16 bitów) do pliku WAV.

use super::audio_recorder::AudioRecorderError;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::mpsc;
use std::thread::JoinHandle;

const WAV_HEADER_BYTES: u32 = 44;

enum Event {
    Samples(Vec<i16>),
    Failed(String),
    Stop,
}

/// Trwające nagranie. [`Self::finish`] kończy wątek i uzupełnia nagłówek pliku.
pub(super) struct MacRecording {
    events: mpsc::Sender<Event>,
    worker: JoinHandle<Result<(), AudioRecorderError>>,
}

impl MacRecording {
    /// Otwiera wejście i zaczyna zapis. Błąd urządzenia wraca od razu, zanim program pokaże,
    /// że nagrywa.
    pub(super) fn start(path: &Path) -> Result<Self, AudioRecorderError> {
        let (events, received) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let from_stream = events.clone();
        let path = path.to_path_buf();
        let worker = std::thread::Builder::new()
            .name("splog-recorder".to_string())
            .spawn(move || record(&path, from_stream, &received, &ready))
            .map_err(|e| AudioRecorderError::Io(e.to_string()))?;
        match started.recv() {
            Ok(()) => Ok(Self { events, worker }),
            // Wątek zakończył się przed startem: jego wynik zawiera przyczynę.
            Err(_) => Err(join(worker)
                .err()
                .unwrap_or_else(|| AudioRecorderError::Io("recorder did not start".into()))),
        }
    }

    pub(super) fn finish(self) -> Result<(), AudioRecorderError> {
        // Błąd wysyłki oznacza, że wątek już się zakończył; przyczynę zwraca `join`.
        let _ = self.events.send(Event::Stop);
        join(self.worker)
    }
}

fn join(worker: JoinHandle<Result<(), AudioRecorderError>>) -> Result<(), AudioRecorderError> {
    worker
        .join()
        .unwrap_or_else(|_| Err(AudioRecorderError::Io("recorder thread panicked".into())))
}

fn record(
    path: &Path,
    events: mpsc::Sender<Event>,
    received: &mpsc::Receiver<Event>,
    ready: &mpsc::Sender<()>,
) -> Result<(), AudioRecorderError> {
    let device_error = |e: cpal::Error| AudioRecorderError::Io(e.to_string());
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| AudioRecorderError::Io("no audio input device".into()))?;
    let supported = device.default_input_config().map_err(device_error)?;
    let format = supported.sample_format();
    let channels = usize::from(supported.channels()).max(1);
    let config: cpal::StreamConfig = supported.into();
    let mut wav = WavWriter::create(path, config.sample_rate)?;

    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, channels, events),
        cpal::SampleFormat::I16 => build::<i16>(&device, config, channels, events),
        cpal::SampleFormat::I32 => build::<i32>(&device, config, channels, events),
        other => {
            return Err(AudioRecorderError::Io(format!(
                "unsupported sample format: {other:?}"
            )));
        }
    }
    .map_err(device_error)?;
    stream.play().map_err(device_error)?;
    let _ = ready.send(());

    let mut result = Ok(());
    for event in received {
        match event {
            Event::Samples(samples) => {
                result = wav.write(&samples);
                if result.is_err() {
                    break;
                }
            }
            Event::Failed(error) => {
                result = Err(AudioRecorderError::Io(error));
                break;
            }
            Event::Stop => break,
        }
    }
    drop(stream);
    // Nagrana część pozostaje poprawnym plikiem WAV także po błędzie urządzenia.
    let finalized = wav.finalize();
    result.and(finalized)
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    events: mpsc::Sender<Event>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::Sample<Float = f32> + cpal::SizedSample,
{
    let errors = events.clone();
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mono = data
                .chunks(channels)
                .map(|frame| {
                    let sum: f32 = frame.iter().map(|s| s.to_float_sample()).sum();
                    to_i16(sum / frame.len() as f32)
                })
                .collect();
            let _ = events.send(Event::Samples(mono));
        },
        move |error: cpal::Error| {
            log::error!("Audio recording stream error: {error}");
            let _ = errors.send(Event::Failed(error.to_string()));
        },
        None,
    )
}

fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

/// Zapis WAV PCM, mono, 16 bitów. Długości w nagłówku uzupełnia [`Self::finalize`].
struct WavWriter {
    file: BufWriter<File>,
    data_bytes: u32,
}

impl WavWriter {
    fn create(path: &Path, sample_rate: u32) -> Result<Self, AudioRecorderError> {
        let mut file = BufWriter::new(File::create(path).map_err(io_error)?);
        let mut header = Vec::with_capacity(WAV_HEADER_BYTES as usize);
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&(WAV_HEADER_BYTES - 8).to_le_bytes());
        header.extend_from_slice(b"WAVEfmt ");
        header.extend_from_slice(&16u32.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes()); // PCM
        header.extend_from_slice(&1u16.to_le_bytes()); // mono
        header.extend_from_slice(&sample_rate.to_le_bytes());
        header.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // bajty na sekundę
        header.extend_from_slice(&2u16.to_le_bytes()); // bajty na ramkę
        header.extend_from_slice(&16u16.to_le_bytes()); // bity na próbkę
        header.extend_from_slice(b"data");
        header.extend_from_slice(&0u32.to_le_bytes());
        file.write_all(&header).map_err(io_error)?;
        Ok(Self {
            file,
            data_bytes: 0,
        })
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), AudioRecorderError> {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        // Format WAV zapisuje długości w 32 bitach.
        let total = u32::try_from(bytes.len())
            .ok()
            .and_then(|len| self.data_bytes.checked_add(len))
            .filter(|total| total.checked_add(WAV_HEADER_BYTES).is_some())
            .ok_or_else(|| AudioRecorderError::Io("recording exceeds the WAV size limit".into()))?;
        self.file.write_all(&bytes).map_err(io_error)?;
        self.data_bytes = total;
        Ok(())
    }

    fn finalize(mut self) -> Result<(), AudioRecorderError> {
        let riff_bytes = self.data_bytes + WAV_HEADER_BYTES - 8;
        for (offset, value) in [(4, riff_bytes), (40, self.data_bytes)] {
            self.file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
            self.file
                .write_all(&value.to_le_bytes())
                .map_err(io_error)?;
        }
        self.file.flush().map_err(io_error)
    }
}

#[allow(clippy::needless_pass_by_value)]
fn io_error(error: std::io::Error) -> AudioRecorderError {
    AudioRecorderError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plik z nagrania musi otworzyć dekoder, którego używa voice keyer.
    #[test]
    fn recorded_wav_is_readable_by_the_voice_keyer_decoder() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("rec.wav");
        let mut wav = WavWriter::create(&path, 48_000).unwrap();
        for _ in 0..10 {
            wav.write(&[1000; 4800]).unwrap();
        }
        wav.finalize().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 44 + 96_000);
        assert_eq!(bytes[4..8], (36u32 + 96_000).to_le_bytes());
        assert_eq!(bytes[40..44], 96_000u32.to_le_bytes());
        let duration = crate::media::voice_keyer::probe_wav_file(&path)
            .unwrap()
            .expect("WAV has a known length");
        assert_eq!(duration.as_millis(), 1000);
    }

    #[test]
    fn samples_outside_the_range_are_clipped() {
        assert_eq!(to_i16(0.0), 0);
        assert_eq!(to_i16(2.0), i16::MAX);
        assert_eq!(to_i16(-2.0), -i16::MAX);
    }
}
