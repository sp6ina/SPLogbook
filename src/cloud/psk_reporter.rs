// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use crate::core::xml::escape_xml as escape_xml_attr;

#[derive(Debug, PartialEq, Eq)]
pub enum PskReporterError {
    MissingFrequency,
    Http(String),
    Server(u16),
    Disabled,
}

impl std::fmt::Display for PskReporterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingFrequency => {
                write!(f, "Missing QSO frequency — cannot send to PSK Reporter")
            }
            Self::Http(detail) => write!(f, "HTTP error: {detail}"),
            Self::Server(status) => write!(f, "Server returned: {status}"),
            Self::Disabled => write!(
                f,
                "PSK Reporter HTTP/XML upload is disabled; IPFIX/UDP reception reporting is not yet implemented"
            ),
        }
    }
}

impl std::error::Error for PskReporterError {}

impl PskReporterError {
    pub fn msg(&self) -> Msg {
        match self {
            Self::MissingFrequency => Msg::new(key::PSK_ERR_MISSING_FREQ),
            Self::Http(detail) => Msg::new(key::PSK_ERR_HTTP).arg("detail", detail),
            Self::Server(status) => Msg::new(key::PSK_ERR_SERVER).arg("status", *status),
            Self::Disabled => Msg::new(key::PSK_ERR_HTTP).arg(
                "detail",
                "PSK Reporter HTTP/XML upload is disabled (requires IPFIX/UDP)",
            ),
        }
    }
}

pub struct PskReporterClient {
    callsign: String,
    gridsquare: String,
}

impl PskReporterClient {
    pub fn new(callsign: &str, gridsquare: &str) -> Self {
        Self {
            callsign: callsign.to_string(),
            gridsquare: gridsquare.to_string(),
        }
    }

    pub fn build_report_xml(&self, dx_call: &str, freq_hz: u64, mode: &str, snr: i32) -> String {
        format!(
            r#"<receptionReport reporter="{}" reporterLocator="{}" callsign="{}" frequency="{}" mode="{}" snr="{}" />"#,
            escape_xml_attr(&self.callsign),
            escape_xml_attr(&self.gridsquare),
            escape_xml_attr(dx_call),
            freq_hz,
            escape_xml_attr(mode),
            snr
        )
    }

    pub fn submit_spot(
        &self,
        _dx_call: &str,
        _freq_hz: u64,
        _mode: &str,
        _snr: i32,
    ) -> std::future::Ready<Result<(), PskReporterError>> {
        std::future::ready(Err(PskReporterError::Disabled))
    }

    pub fn submit_reception_report(
        &self,
        _qso: &QsoRecord,
    ) -> std::future::Ready<Result<(), PskReporterError>> {
        std::future::ready(Err(PskReporterError::Disabled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_psk_reporter_xml_escaping() {
        let client = PskReporterClient::new("SP6INA\"&<>'", "JO81");
        let xml = client.build_report_xml("W1AW\"<>&'", 14_074_000, "FT8", -10);

        assert!(xml.contains("reporter=\"SP6INA&quot;&amp;&lt;&gt;&apos;\""));
        assert!(xml.contains("callsign=\"W1AW&quot;&lt;&gt;&amp;&apos;\""));
        assert!(xml.contains("frequency=\"14074000\""));
        assert!(xml.contains("mode=\"FT8\""));
        assert!(xml.contains("snr=\"-10\""));
    }

    #[tokio::test]
    async fn submit_spot_and_report_fail_closed() {
        let client = PskReporterClient::new("SP6INA", "JO81");
        assert_eq!(
            client.submit_spot("W1AW", 14_074_000, "FT8", -10).await,
            Err(PskReporterError::Disabled)
        );
        let qso = QsoRecord {
            callsign: "W1AW".to_string(),
            freq: Some(14.074),
            mode: "FT8".to_string(),
            ..Default::default()
        };
        assert_eq!(
            client.submit_reception_report(&qso).await,
            Err(PskReporterError::Disabled)
        );
    }
}
