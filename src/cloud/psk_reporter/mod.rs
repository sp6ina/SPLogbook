// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! PSK Reporter (<https://pskreporter.info>, `v1.6.0` #3, `3A`).

pub mod query;

pub use query::{Activity, PSK_QUERY, PSK_QUERY_URL, PskQuery, QueryEvent, Wanted, query_call};
