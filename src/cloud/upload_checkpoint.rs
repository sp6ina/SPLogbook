// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Model checkpointu wysyłki QSO. Czysta logika bez sieci należy do warstwy `core`
//! ([`crate::core::upload_checkpoint`], D-29: utrwala ją `core::database`); moduł zachowuje
//! dotychczasowe ścieżki klientów `cloud` i `gui`.

pub use crate::core::upload_checkpoint::*;
