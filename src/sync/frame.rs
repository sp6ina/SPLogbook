// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Ramkowanie strumienia TCP dla protokołu synchronizacji (`src/sync/frame.rs`).

use super::error::SyncError;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Maksymalny dopuszczalny rozmiar pojedynczej ramki: 8 MiB.
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Maksymalny rozmiar wstępnej ramki handshake (`ClientHello` / `ServerHello`): 4 KiB.
pub const MAX_HANDSHAKE_FRAME_BYTES: usize = 4 * 1024;

/// Całkowity stały narzut transportowy i kryptograficzny (44 bajty):
/// - 24 B nonce (XChaCha20)
/// - 16 B tag uwierzytelniający (Poly1305)
/// - 4 B prefiks długości ramki TCP (big-endian u32)
pub const FRAME_OVERHEAD_BYTES: usize = 24 + 16 + 4;

/// Zwraca szacowany rozmiar zakodowanej i zaszyfrowanej ramki transportowej na podstawie długości plaintextu JSON.
#[must_use]
pub fn encoded_frame_size(plaintext_len: usize) -> usize {
    plaintext_len.saturating_add(FRAME_OVERHEAD_BYTES)
}

/// Koduje długość ramki do 4 bajtów big-endian.
pub fn encode_length(len: usize) -> [u8; 4] {
    (len as u32).to_be_bytes()
}

/// Dekoduje 4-bajtową długość ramki i weryfikuje limit MAX_FRAME_BYTES.
pub fn decode_length(bytes: &[u8; 4]) -> Result<usize, SyncError> {
    decode_length_with_limit(bytes, MAX_FRAME_BYTES)
}

/// Dekoduje 4-bajtową długość ramki i weryfikuje jawny limit bajtów.
pub fn decode_length_with_limit(bytes: &[u8; 4], limit: usize) -> Result<usize, SyncError> {
    let len = u32::from_be_bytes(*bytes) as usize;
    if len > limit {
        return Err(SyncError::FrameTooLarge { size: len, limit });
    }
    Ok(len)
}

/// Odczytuje kompletną ramkę ze strumienia asynchronicznego.
/// Nie alokuje pamięci powyżej limitu MAX_FRAME_BYTES przy odebraniu nadmiarowej deklaracji długości.
pub async fn read_frame<R>(reader: &mut R) -> Result<Vec<u8>, SyncError>
where
    R: AsyncRead + Unpin,
{
    read_frame_with_limit(reader, MAX_FRAME_BYTES).await
}

/// Odczytuje kompletną ramkę ze strumienia z podanym limitem bajtów przed alokacją bufora.
pub async fn read_frame_with_limit<R>(reader: &mut R, limit: usize) -> Result<Vec<u8>, SyncError>
where
    R: AsyncRead + Unpin,
{
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(SyncError::ConnectionClosed);
        }
        Err(e) => return Err(SyncError::Io(e.to_string())),
    }

    let len = decode_length_with_limit(&len_buf, limit)?;
    if len == 0 {
        return Ok(Vec::new());
    }

    let mut data = vec![0u8; len];
    match reader.read_exact(&mut data).await {
        Ok(_) => Ok(data),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err(SyncError::FrameTruncated),
        Err(e) => Err(SyncError::Io(e.to_string())),
    }
}

/// Odbiór ramek, który wolno przerwać w dowolnej chwili: przeczytany początek ramki czeka tu na
/// resztę. Sesja przerywa odbiór przy każdym sygnale życia, a zgubione bajty rozjechałyby strumień.
#[derive(Debug, Default)]
pub struct FrameReader {
    /// Długość (4 B) i dotychczas odebrane dane bieżącej ramki.
    part: Vec<u8>,
}

impl FrameReader {
    /// Następna kompletna ramka. Pamięć rośnie z odebranymi danymi, a nie z zapowiedzianą długością.
    pub async fn next<R>(&mut self, reader: &mut R) -> Result<Vec<u8>, SyncError>
    where
        R: AsyncRead + Unpin,
    {
        const STEP: usize = 64 * 1024;
        loop {
            let wanted = match self.part.first_chunk::<4>() {
                Some(length) => 4 + decode_length(length)?,
                None => 4,
            };
            let missing = wanted - self.part.len();
            if missing == 0 {
                let data = self.part.split_off(4);
                self.part.clear();
                return Ok(data);
            }
            self.part.reserve(missing.min(STEP));
            let mut rest = (&mut *reader).take(missing as u64);
            match rest.read_buf(&mut self.part).await {
                Ok(0) if self.part.len() < 4 => return Err(SyncError::ConnectionClosed),
                Ok(0) => return Err(SyncError::FrameTruncated),
                Ok(_) => {}
                Err(e) => return Err(SyncError::Io(e.to_string())),
            }
        }
    }
}

/// Zapisuje kompletną ramkę [4 B długość][dane] do strumienia asynchronicznego i opróżnia bufor.
pub async fn write_frame<W>(writer: &mut W, data: &[u8]) -> Result<(), SyncError>
where
    W: AsyncWrite + Unpin,
{
    if data.len() > MAX_FRAME_BYTES {
        return Err(SyncError::FrameTooLarge {
            size: data.len(),
            limit: MAX_FRAME_BYTES,
        });
    }

    let len_buf = encode_length(data.len());
    writer
        .write_all(&len_buf)
        .await
        .map_err(|e| SyncError::Io(e.to_string()))?;
    writer
        .write_all(data)
        .await
        .map_err(|e| SyncError::Io(e.to_string()))?;
    writer
        .flush()
        .await
        .map_err(|e| SyncError::Io(e.to_string()))?;
    Ok(())
}
