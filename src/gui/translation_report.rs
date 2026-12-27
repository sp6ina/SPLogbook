// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! „Zgłoś błąd w tłumaczeniu…”: formularz na GitHubie otwierany w przeglądarce. Adres zawiera
//! tylko język i wersję programu; program niczego sam nie wysyła.

use crate::core::i18n::Language;

const NEW_ISSUE: &str = "https://github.com/sp6ina/SPLogbook/issues/new";

/// Adres formularza `.github/ISSUE_TEMPLATE/translation.yml` z wypełnionymi polami `language`
/// i `version`.
pub fn report_url(lang: Language) -> String {
    let fields = [
        ("template", "translation.yml".to_string()),
        (
            "language",
            format!("{} ({})", lang.display_name(), lang.code()),
        ),
        ("version", env!("CARGO_PKG_VERSION").to_string()),
    ];
    reqwest::Url::parse_with_params(NEW_ISSUE, fields)
        .map_or_else(|_| NEW_ISSUE.to_string(), String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adres jest cały w ASCII i mówi tylko, który język i która wersja.
    #[test]
    fn v160_6_translation_report_has_only_language_and_version() {
        for lang in Language::ALL {
            let address = report_url(lang);
            assert!(address.starts_with(NEW_ISSUE), "{address}");
            assert!(
                address
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ":/?&=%+-._".contains(c)),
                "{address}"
            );
            let url = reqwest::Url::parse(&address).unwrap();
            let fields: Vec<(String, String)> = url.query_pairs().into_owned().collect();
            let expected = [
                ("template", "translation.yml".to_string()),
                (
                    "language",
                    format!("{} ({})", lang.display_name(), lang.code()),
                ),
                ("version", env!("CARGO_PKG_VERSION").to_string()),
            ]
            .map(|(name, value)| (name.to_string(), value));
            assert_eq!(fields, expected);
        }
        assert!(
            report_url(Language::Fr).ends_with(&format!(
                "?template=translation.yml&language=Fran%C3%A7ais+%28fr%29&version={}",
                env!("CARGO_PKG_VERSION")
            )),
            "{}",
            report_url(Language::Fr)
        );
    }

    /// Pola z adresu muszą istnieć w formularzu, inaczej GitHub je pominie.
    #[test]
    fn v160_6_translation_form_has_the_fields_from_the_address() {
        let form = std::fs::read_to_string(".github/ISSUE_TEMPLATE/translation.yml")
            .unwrap()
            .replace("\r\n", "\n");
        for top in ["name: ", "description: ", "body:\n"] {
            assert_eq!(
                form.matches(&format!("\n{top}")).count() + usize::from(form.starts_with(top)),
                1,
                "{top}"
            );
        }
        let url = reqwest::Url::parse(&report_url(Language::En)).unwrap();
        for (name, _) in url.query_pairs().filter(|(name, _)| name != "template") {
            let field = format!("  - type: input\n    id: {name}\n");
            assert!(form.contains(&field), "{name}");
        }
    }
}
