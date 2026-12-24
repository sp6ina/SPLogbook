// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Okno przeglądarki zdjęć stacji (z QRZ.com / HamQTH / bazy lokalnej)

use crate::gui::theme::ThemeExt;
use eframe::egui;

pub struct PhotoViewerDialog {
    pub is_open: bool,
    pub callsign: String,
    pub photo_url: Option<String>,
    pub error_message: Option<PhotoError>,
    /// Stacja, której dotyczy zapamiętane zdjęcie.
    photo_call: String,
}

impl Default for PhotoViewerDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl PhotoViewerDialog {
    pub fn new() -> Self {
        Self {
            is_open: false,
            callsign: String::new(),
            photo_url: None,
            error_message: None,
            photo_call: String::new(),
        }
    }

    pub fn open(&mut self, callsign: &str, photo_url: Option<String>) {
        let clean_call = callsign.trim().to_uppercase();
        self.photo_call.clone_from(&clean_call);
        let is_url_empty = photo_url.as_ref().is_none_or(|u| u.trim().is_empty());

        if clean_call.is_empty() && is_url_empty {
            self.error_message = Some(PhotoError::EmptySource);
            self.is_open = false;
            return;
        }

        let Some(url) = photo_url else {
            self.callsign = clean_call;
            self.photo_url = None;
            self.error_message = None;
            self.is_open = true;
            return;
        };
        let u = url.trim();
        if u.is_empty() {
            self.error_message = Some(PhotoError::EmptySource);
            self.is_open = false;
            return;
        }
        self.callsign = clean_call;
        self.is_open = true;
        // `10B.1j` (`R3-MED-04`): przechowywana jest kanoniczna postać sprawdzonego adresu.
        self.photo_url = public_https_url(u);
        self.error_message = self
            .photo_url
            .is_none()
            .then(|| PhotoError::InvalidSource(u.to_string()));
    }

    /// Zdjęcie należy do jednej stacji: przy innym znaku w formularzu jest zapominane, otwarte
    /// okno przechodzi na nową stację, a przy pustym znaku się zamyka.
    pub fn follow_callsign(&mut self, callsign: &str) {
        let callsign = callsign.trim();
        if self.photo_call.eq_ignore_ascii_case(callsign) {
            return;
        }
        if self.is_open && callsign.is_empty() {
            self.close();
        }
        self.photo_call = callsign.to_uppercase();
        self.photo_url = None;
        self.error_message = None;
        if self.is_open {
            self.callsign.clone_from(&self.photo_call);
        }
    }

    /// Zapamiętuje adres zdjęcia stacji z callbooka dla następnego otwarcia. Okno może być już
    /// otwarte, więc adres jest sprawdzany tutaj, a nie dopiero w [`Self::open`].
    pub fn remember_photo(&mut self, callsign: &str, url: &str) {
        self.follow_callsign(callsign);
        self.photo_url = public_https_url(url.trim());
        if self.photo_url.is_none() {
            log::warn!("callbook photo address refused: only public https:// is allowed");
        }
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.callsign.clear();
        self.photo_url = None;
        self.error_message = None;
    }

    pub fn show(&mut self, ctx: &egui::Context, lang: crate::core::i18n::Language) {
        if !self.is_open {
            return;
        }

        let mut open = self.is_open;
        let mut close_requested = false;

        egui::Window::new(format!(
            "📷 {}: {}",
            crate::core::i18n::tr(crate::core::i18n::key::QSO_CALLSIGN, lang),
            self.callsign
        ))
        .open(&mut open)
        .default_width(450.0)
        .default_height(350.0)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.heading(format!(
                    "{}: {}",
                    crate::core::i18n::tr(crate::core::i18n::key::QSO_CALLSIGN, lang),
                    self.callsign
                ));

                if let Some(ref err) = self.error_message {
                    ui.add_space(10.0);
                    ui.colored_label(ui.palette().danger, err.text(lang));
                } else if let Some(ref url) = self.photo_url {
                    ui.label(
                        crate::core::i18n::Msg::new(crate::core::i18n::key::PHOTO_SOURCE)
                            .arg("url", url)
                            .text(lang),
                    );
                    ui.add_space(8.0);

                    ui.add(
                        egui::Image::new(url)
                            .max_width(400.0)
                            .max_height(300.0)
                            .corner_radius(6.0),
                    );

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(crate::core::i18n::tr(
                                crate::core::i18n::key::PHOTO_OPEN_BROWSER,
                                lang,
                            ))
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(url));
                        }
                        if ui
                            .button(crate::core::i18n::tr(
                                crate::core::i18n::key::PHOTO_COPY_LINK,
                                lang,
                            ))
                            .clicked()
                        {
                            ui.ctx().copy_text(url.clone());
                        }
                    });
                } else {
                    ui.add_space(30.0);
                    ui.label(
                        egui::RichText::new(crate::core::i18n::tr(
                            crate::core::i18n::key::PHOTO_NO_PHOTO_FOUND,
                            lang,
                        ))
                        .italics()
                        .color(ui.palette().text_muted),
                    );
                    ui.add_space(20.0);
                    let qrz_link = qrz_page_url(&self.callsign);
                    if ui
                        .button(crate::core::i18n::tr(
                            crate::core::i18n::key::PHOTO_CHECK_QRZ,
                            lang,
                        ))
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(qrz_link));
                    }
                }

                ui.add_space(10.0);
                if ui
                    .button(crate::core::i18n::tr(
                        crate::core::i18n::key::BTN_CLOSE,
                        lang,
                    ))
                    .clicked()
                {
                    close_requested = true;
                }
            });
        });

        if close_requested || !open {
            self.close();
        }
    }
}

/// Adres zdjęcia (dane z zewnętrznego callbooka), który wolno pobrać i przekazać przeglądarce
/// systemowej (`10B.1g`, `F-HIGH-10`): wyłącznie `https://` do publicznego hosta, bez danych
/// logowania. Odpadają pliki lokalne, UNC, inne schematy i hosty sieci lokalnej.
///
/// `10B.1j` (`R3-MED-04`): zwraca kanoniczną postać adresu — tę, którą sprawdzono — i odrzuca
/// tekst ze znakami sterującymi, które parser WHATWG po cichu usuwa (`\r`, `\n`, `\t`).
fn public_https_url(text: &str) -> Option<String> {
    if text.chars().any(char::is_control) {
        return None;
    }
    let url = reqwest::Url::parse(text).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    // Parser zamienia też zapisy liczbowe (`https://2130706433/`) na zwykły adres IPv4.
    let host = url.host_str()?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let public = if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        is_public_ip(ip)
    } else {
        let name = host.trim_end_matches('.').to_ascii_lowercase();
        let local = ["localhost", "local", "internal", "lan", "home.arpa"]
            .iter()
            .any(|zone| name == *zone || name.ends_with(&format!(".{zone}")));
        name.contains('.') && !local
    };
    public.then(|| url.to_string())
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let shared = a == 100 && (64..128).contains(&b); // CGNAT, RFC 6598
            !(a == 0
                || shared
                || v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast())
        }
        std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(
            || (v6.segments()[0] & 0xe000) == 0x2000, // adresy globalne: 2000::/3
            |v4| is_public_ip(v4.into()),
        ),
    }
}

/// Strona stacji w QRZ.com; znak jest jednym, zakodowanym segmentem ścieżki.
fn qrz_page_url(callsign: &str) -> String {
    let mut url = reqwest::Url::parse("https://www.qrz.com/db").expect("a constant address");
    if let Ok(mut path) = url.path_segments_mut() {
        path.push(callsign);
    }
    url.to_string()
}

/// Powód odrzucenia źródła zdjęcia; tekst powstaje w języku interfejsu przy rysowaniu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhotoError {
    EmptySource,
    InvalidSource(String),
}

impl PhotoError {
    pub fn text(&self, lang: crate::core::i18n::Language) -> String {
        use crate::core::i18n::{Msg, key, tr};
        match self {
            Self::EmptySource => tr(key::PHOTO_ERR_EMPTY, lang).to_string(),
            Self::InvalidSource(source) => Msg::new(key::PHOTO_ERR_FORMAT)
                .arg("source", source)
                .text(lang),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_viewer_open_preserves_selected_source() {
        let mut dialog = PhotoViewerDialog::new();
        dialog.open("SP6INA", Some("https://example.com/sp6ina.jpg".to_string()));
        assert!(dialog.is_open);
        assert_eq!(dialog.callsign, "SP6INA");
        assert_eq!(
            dialog.photo_url.as_deref(),
            Some("https://example.com/sp6ina.jpg")
        );
        assert!(dialog.error_message.is_none());
    }

    #[test]
    fn photo_viewer_rejects_empty_source() {
        let mut dialog = PhotoViewerDialog::new();
        dialog.open("", None);
        assert!(!dialog.is_open);
        assert!(dialog.error_message.is_some());

        dialog.open("   ", Some("   ".to_string()));
        assert!(!dialog.is_open);
        assert!(dialog.error_message.is_some());
    }

    #[test]
    fn photo_viewer_reports_invalid_source() {
        let mut dialog = PhotoViewerDialog::new();
        dialog.open("SP6INA", Some("invalid_protocol://bad-data".to_string()));
        assert!(dialog.is_open);
        assert!(dialog.photo_url.is_none());
        let error = dialog.error_message.expect("błąd źródła");
        assert_eq!(
            error,
            PhotoError::InvalidSource("invalid_protocol://bad-data".to_string())
        );
        assert!(
            error
                .text(crate::core::i18n::Language::En)
                .contains("invalid_protocol://bad-data")
        );
    }

    #[test]
    fn photo_viewer_close_clears_transient_state_by_contract() {
        let mut dialog = PhotoViewerDialog::new();
        dialog.open("SP6INA", Some("https://example.com/qsl.png".to_string()));
        assert!(dialog.is_open);

        dialog.close();
        assert!(!dialog.is_open);
        assert_eq!(dialog.callsign, "");
        assert!(dialog.photo_url.is_none());
        assert!(dialog.error_message.is_none());
    }

    #[test]
    fn photo_viewer_test_does_not_access_user_files() {
        let dialog = PhotoViewerDialog::new();
        assert!(!dialog.is_open);
        assert!(dialog.photo_url.is_none());
    }

    /// `10B.1g` (`F-HIGH-10`): adres z callbooka trafia do systemu tylko jako publiczny
    /// `https://`; plik lokalny, UNC, inne schematy, dane logowania i hosty lokalne są odrzucane
    /// niezależnie od rozszerzenia obrazka.
    #[test]
    fn f_high_10_only_public_https_photos_are_accepted() {
        for bad in [
            "http://example.com/a.jpg",
            "file:///C:/Windows/System32/calc.exe",
            "file:///home/user/a.jpg",
            r"\\attacker\share\x.jpg",
            "//attacker/share/x.jpg",
            "C:\\photos\\a.png",
            "/home/user/a.png",
            "a.jpg",
            "ms-msdt:/id/a.jpg",
            "javascript:alert(1)//a.png",
            "https://user:pass@example.com/a.jpg",
            "https://user@example.com/a.jpg",
            "https://localhost/a.jpg",
            "https://LOCALHOST./a.jpg",
            "https://radio.localhost/a.jpg",
            "https://nas/a.jpg",
            "https://nas.local/a.jpg",
            "https://127.0.0.1/a.jpg",
            "https://2130706433/a.jpg",
            "https://10.1.2.3/a.jpg",
            "https://172.16.0.1/a.jpg",
            "https://192.168.1.1/a.jpg",
            "https://169.254.169.254/latest/a.jpg",
            "https://100.64.0.1/a.jpg",
            "https://0.0.0.0/a.jpg",
            "https://[::1]/a.jpg",
            "https://[::ffff:192.168.1.1]/a.jpg",
            "https://[fe80::1]/a.jpg",
            "https://[fd00::1]/a.jpg",
        ] {
            let mut dialog = PhotoViewerDialog::new();
            dialog.open("SP6INA", Some(bad.to_string()));
            assert_eq!(dialog.photo_url, None, "{bad}");
            assert_eq!(
                dialog.error_message,
                Some(PhotoError::InvalidSource(bad.to_string())),
                "{bad}"
            );
        }
        for good in [
            "https://cdn-bio.qrz.com/a/sp6ina/photo.jpg",
            "https://www.hamqth.com/userfiles/s/sp/sp6ina/_header/header.jpg?x=1",
            "https://203.0.114.5/a.png",
        ] {
            let mut dialog = PhotoViewerDialog::new();
            dialog.open("SP6INA", Some(format!("  {good} ")));
            assert_eq!(dialog.photo_url.as_deref(), Some(good));
            assert_eq!(dialog.error_message, None);
        }
    }

    #[test]
    fn f_high_10_callbook_address_is_checked_before_it_is_stored() {
        let mut dialog = PhotoViewerDialog::new();
        dialog.open("SP6INA", None);
        dialog.remember_photo("SP6INA", "file:///etc/passwd.png");
        assert_eq!(dialog.photo_url, None, "an open window never shows it");
        dialog.remember_photo("SP6INA", " https://cdn.qrz.com/x.jpg ");
        assert_eq!(
            dialog.photo_url.as_deref(),
            Some("https://cdn.qrz.com/x.jpg")
        );
    }

    #[test]
    fn f_high_10_callsign_is_one_encoded_path_segment() {
        assert_eq!(qrz_page_url("SP6INA"), "https://www.qrz.com/db/SP6INA");
        assert_eq!(
            qrz_page_url("SP6INA/P"),
            "https://www.qrz.com/db/SP6INA%2FP"
        );
        let odd = qrz_page_url("../x?a=1#b c");
        assert!(odd.starts_with("https://www.qrz.com/db/"), "{odd}");
        assert!(!odd.contains(['?', '#', ' ']), "{odd}");
    }

    /// `10B.1j` (`R3-MED-04`): znaki sterujące w adresie są odrzucane (parser po cichu je
    /// usuwa), a dalej — do okna, przeglądarki i schowka — trafia wyłącznie kanoniczna postać
    /// sprawdzonego adresu.
    #[test]
    fn r3_med_04_photo_addresses_are_canonical_and_without_control_characters() {
        for bad in [
            "https://cdn.qrz.com/a\r\nb.jpg",
            "https://cdn.qrz.com/a\tb.jpg",
            "https://cdn.\nqrz.com/a.jpg",
            "https://cdn.qrz.com/a\u{7}.jpg",
        ] {
            let mut dialog = PhotoViewerDialog::new();
            dialog.open("SP6INA", Some(bad.to_string()));
            assert_eq!(dialog.photo_url, None, "{bad:?}");
            assert!(dialog.error_message.is_some(), "{bad:?}");
            dialog.remember_photo("SP6INA", bad);
            assert_eq!(dialog.photo_url, None, "{bad:?}");
        }
        for (raw, canonical) in [
            ("https://@cdn.qrz.com/a.jpg", "https://cdn.qrz.com/a.jpg"),
            ("HTTPS://CDN.QRZ.COM/a.jpg", "https://cdn.qrz.com/a.jpg"),
            (
                "https://cdn.qrz.com/a b.jpg",
                "https://cdn.qrz.com/a%20b.jpg",
            ),
        ] {
            let mut dialog = PhotoViewerDialog::new();
            dialog.open("SP6INA", Some(raw.to_string()));
            assert_eq!(dialog.photo_url.as_deref(), Some(canonical), "{raw}");
            let mut remembered = PhotoViewerDialog::new();
            remembered.remember_photo("SP6INA", raw);
            assert_eq!(remembered.photo_url.as_deref(), Some(canonical), "{raw}");
        }
    }
}
