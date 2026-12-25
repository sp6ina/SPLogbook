// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cloud::classify;
use crate::core::upload_outcome::SendOutcome;

/// Oficjalny endpoint uploadu ADIF w Club Log.
pub(crate) const CLUBLOG_UPLOAD_URL: &str = "https://clublog.org/putlogs.php";

/// Wysyła plik ADIF do Club Log: jeden POST bez ponawiania i bez przekierowań. Plik jest
/// dopisywany do logu; niczego w nim nie usuwa.
pub async fn send_file(
    endpoint: &str,
    callsign: &str,
    email: &str,
    password: &str,
    api_key: &str,
    adif: &str,
) -> SendOutcome {
    let file =
        reqwest::multipart::Part::bytes(adif.as_bytes().to_vec()).file_name("clublog_upload.adi");
    let form = reqwest::multipart::Form::new()
        .text("email", email.trim().to_string())
        .text("password", password.to_string())
        .text("callsign", callsign.trim().to_uppercase())
        .text("api", api_key.trim().to_string())
        .part("file", file);
    let request = crate::core::http::http_client_no_redirect(60)
        .post(endpoint)
        .multipart(form);
    match classify::exchange(request, &[password, api_key]).await {
        Ok(reply) => classify::clublog_file(&reply),
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::CLUBLOG_UPLOAD_URL;

    #[test]
    fn upload_uses_the_documented_putlogs_endpoint() {
        assert_eq!(CLUBLOG_UPLOAD_URL, "https://clublog.org/putlogs.php");
    }
}
