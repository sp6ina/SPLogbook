// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

pub mod audio_recorder;
#[cfg(target_os = "macos")]
mod macos_recorder;
pub mod sounds;
pub mod voice_keyer;
