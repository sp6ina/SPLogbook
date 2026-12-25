// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan wysyłania zgłoszeń do PSK Reporter.

use crate::cloud::psk_reporter::{NotReported, PskSender, Report};

#[derive(Default)]
pub struct PskSendingState {
    /// Zadanie w tle, uruchamiane przy pierwszym włączeniu albo pakiecie próbnym.
    pub sender: Option<PskSender>,
    /// Zgłoszenia czekające na przekazanie zadaniu w następnej klatce; puste, gdy wysyłanie
    /// jest wyłączone.
    pub outbox: Vec<Report>,
    /// Ostatnie QSO zapisane ręcznie: co z niego trafia do serwisu albo dlaczego nic. Podgląd
    /// działa także przed włączeniem wysyłania.
    pub last: Option<(String, Result<Report, NotReported>)>,
}
