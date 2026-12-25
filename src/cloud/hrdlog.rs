// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Klient serwisu HRDLog.net (XML Upload)

use crate::cloud::classify;
use crate::core::upload_outcome::SendOutcome;

/// Oficjalny endpoint dopisania jednego QSO.
pub(crate) const HRDLOG_UPLOAD_URL: &str = "https://robot.hrdlog.net/NewEntry.aspx";

/// Wysyła jedno QSO do HRDLog.net: jeden POST bez ponawiania i bez przekierowań.
pub async fn send(endpoint: &str, callsign: &str, code: &str, adif: &str) -> SendOutcome {
    let request = crate::core::http::http_client_no_redirect(30)
        .post(endpoint)
        .form(&[
            ("Callsign", callsign.trim()),
            ("Code", code.trim()),
            ("ADIFData", adif),
        ]);
    match classify::exchange(request, &[code]).await {
        Ok(reply) => classify::hrdlog(&reply),
        Err(outcome) => outcome,
    }
}
