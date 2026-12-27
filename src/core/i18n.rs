// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key(u16);

impl Key {
    pub const fn from_index(index: usize) -> Self {
        Self(index as u16)
    }

    pub const fn index(self) -> usize {
        self.0 as usize
    }

    pub fn as_str(self) -> &'static str {
        KEY_NAMES[self.index()]
    }
}

include!(concat!(env!("OUT_DIR"), "/i18n_catalog.rs"));

/// Podpowiedź z przykładową wartością („np. SP6INA”, „e.g. SP6INA”).
pub fn example(value: &str, lang: Language) -> String {
    Msg::new(key::COMMON_EXAMPLE).arg("value", value).text(lang)
}

/// Kategoria liczby mnogiej według reguł CLDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluralCategory {
    One,
    Few,
    Many,
    Other,
}

/// Wyznacza kategorię liczby mnogiej (CLDR) dla danego języka i licznika.
///
/// - Polski (`pl`): `1` → `One`; końcówki `2..=4` poza `12..=14` → `Few`; pozostałe → `Many`.
/// - Rosyjski i ukraiński (`ru`, `uk`): końcówka `1` poza `11` → `One`; `2..=4` poza `12..=14` → `Few`; pozostałe → `Many`.
/// - Czeski i słowacki (`cs`, `sk`): `1` → `One`; `2..=4` → `Few`; pozostałe liczby całkowite → `Other` (`Many` mają tylko ułamki).
/// - Francuski (`fr`): `0` i `1` → `One`; pozostałe → `Other`.
/// - Angielski, niemiecki, hiszpański, włoski (`en`, `de`, `es`, `it`): `1` → `One`; pozostałe → `Other`.
pub const fn plural_category(lang: Language, count: u64) -> PluralCategory {
    let mod10 = count % 10;
    let mod100 = count % 100;
    match lang {
        Language::Pl => {
            if count == 1 {
                PluralCategory::One
            } else if matches!(mod10, 2..=4) && !matches!(mod100, 12..=14) {
                PluralCategory::Few
            } else {
                PluralCategory::Many
            }
        }
        Language::Ru | Language::Uk => {
            if mod10 == 1 && mod100 != 11 {
                PluralCategory::One
            } else if matches!(mod10, 2..=4) && !matches!(mod100, 12..=14) {
                PluralCategory::Few
            } else {
                PluralCategory::Many
            }
        }
        Language::Cs | Language::Sk => {
            if count == 1 {
                PluralCategory::One
            } else if matches!(count, 2..=4) {
                PluralCategory::Few
            } else {
                PluralCategory::Other
            }
        }
        Language::Fr => {
            if count <= 1 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
        Language::En | Language::De | Language::Es | Language::It => {
            if count == 1 {
                PluralCategory::One
            } else {
                PluralCategory::Other
            }
        }
    }
}

/// Wybiera właściwą formę tekstową na podstawie reguł CLDR dla języka i licznika.
pub fn select_plural<'a>(
    lang: Language,
    count: u64,
    one: &'a str,
    few: &'a str,
    many: &'a str,
    other: &'a str,
) -> &'a str {
    match plural_category(lang, count) {
        PluralCategory::One => one,
        PluralCategory::Few => few,
        PluralCategory::Many => many,
        PluralCategory::Other => other,
    }
}

/// Wybiera klucz katalogu i18n właściwy dla kategorii liczby mnogiej CLDR.
pub fn tr_plural(
    lang: Language,
    count: u64,
    one: Key,
    few: Key,
    many: Key,
    other: Key,
) -> &'static str {
    let selected = match plural_category(lang, count) {
        PluralCategory::One => one,
        PluralCategory::Few => few,
        PluralCategory::Many => many,
        PluralCategory::Other => other,
    };
    tr(selected, lang)
}

/// Zwraca przetłumaczony tekst dla danego typowanego klucza i języka.
/// Dostęp w czasie O(1) bezpośrednio z wygenerowanej w build.rs tablicy.
pub fn tr(key: Key, lang: Language) -> &'static str {
    let idx = key.index();
    match lang {
        Language::Pl => TEXT_PL[idx],
        Language::En => TEXT_EN[idx],
        Language::De => TEXT_DE[idx],
        Language::Fr => TEXT_FR[idx],
        Language::Es => TEXT_ES[idx],
        Language::It => TEXT_IT[idx],
        Language::Ru => TEXT_RU[idx],
        Language::Cs => TEXT_CS[idx],
        Language::Sk => TEXT_SK[idx],
        Language::Uk => TEXT_UK[idx],
    }
}

/// Bezpieczna struktura do budowania komunikatów z nazwanymi parametrami `{param}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    key: Key,
    args: Vec<(&'static str, String)>,
}

impl Msg {
    pub fn new(key: Key) -> Self {
        Self {
            key,
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, name: &'static str, value: impl ToString) -> Self {
        let val_str = value.to_string();
        drop(value);
        self.args.push((name, val_str));
        self
    }

    pub fn text(&self, lang: Language) -> String {
        let template = tr(self.key, lang);
        let mut result = String::with_capacity(template.len() + 32);
        let mut chars = template.chars().peekable();

        while let Some(c) = chars.next() {
            if c == '{' {
                let mut name = String::new();
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == '}' {
                        closed = true;
                        break;
                    }
                    name.push(inner);
                }

                if closed {
                    if let Some((_, val)) =
                        self.args.iter().rev().find(|(k, _)| *k == name.as_str())
                    {
                        result.push_str(val);
                    } else {
                        log::error!(
                            "Missing argument '{name}' for i18n key {:?} ({})",
                            self.key,
                            self.key.as_str()
                        );
                        result.push('{');
                        result.push_str(&name);
                        result.push('}');
                    }
                } else {
                    result.push('{');
                    result.push_str(&name);
                }
            } else {
                result.push(c);
            }
        }

        result
    }
}

impl std::fmt::Display for Msg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.text(Language::En))
    }
}

/// Jedyna lista języków programu: kod, nazwa własna, flaga i znak `beta`.
///
/// Z niej powstają typ [`Language`], [`Language::ALL`] i wszystkie menu. Po dopisaniu języka
/// kompilator wskaże brak reguły liczby mnogiej i tablicy tekstów, a testy — pozostałe miejsca.
macro_rules! languages {
    ($($(#[$meta:meta])* $variant:ident, $code:literal, $name:literal, $flag:literal, $beta:literal;)+) => {
        /// Język interfejsu.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
        pub enum Language {
            $($(#[$meta])* #[serde(rename = $code)] $variant,)+
        }

        impl Language {
            pub const ALL: [Self; [$($code),+].len()] = [$(Self::$variant),+];

            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code,)+ }
            }

            /// Nazwa języka w nim samym.
            pub const fn display_name(self) -> &'static str {
                match self { $(Self::$variant => $name,)+ }
            }

            pub const fn flag(self) -> &'static str {
                match self { $(Self::$variant => $flag,)+ }
            }

            /// Tłumaczenia nie sprawdziła jeszcze osoba mówiąca tym językiem.
            pub const fn is_beta(self) -> bool {
                match self { $(Self::$variant => $beta,)+ }
            }
        }
    };
}

languages! {
    #[default]
    Pl, "pl", "Polski", "🇵🇱", false;
    En, "en", "English", "🇬🇧", false;
    De, "de", "Deutsch", "🇩🇪", false;
    Fr, "fr", "Français", "🇫🇷", false;
    Es, "es", "Español", "🇪🇸", false;
    It, "it", "Italiano", "🇮🇹", false;
    Ru, "ru", "Русский", "🇷🇺", false;
    Cs, "cs", "Čeština", "🇨🇿", true;
    Sk, "sk", "Slovenčina", "🇸🇰", true;
    Uk, "uk", "Українська", "🇺🇦", true;
}

impl Language {
    /// Znak przy języku, którego tłumaczenia nikt jeszcze nie sprawdził; taki sam w każdym
    /// języku, bo listę czyta także ktoś, kto obecnego języka programu nie zna.
    pub const BETA: &'static str = "beta";

    /// Nazwa do menu i dla czytnika ekranu: „Deutsch”, a przy tłumaczeniu próbnym z „(beta)”.
    pub fn menu_name(self) -> String {
        if self.is_beta() {
            format!("{} ({})", self.display_name(), Self::BETA)
        } else {
            self.display_name().to_string()
        }
    }

    /// Język kodu z regionem i kodowaniem albo bez nich: `de`, `de-AT`, `de_CH.UTF-8`.
    pub fn from_locale(locale: &str) -> Option<Self> {
        let code = locale.trim().split(['-', '_', '.', '@']).next()?;
        Self::ALL
            .into_iter()
            .find(|lang| lang.code().eq_ignore_ascii_case(code))
    }

    /// Język zapisany w ustawieniach. Brak kodu daje język domyślny, a kod nieznany tej wersji
    /// programu (ustawienia z nowszej) — angielski.
    pub fn from_code(code: &str) -> Self {
        if code.trim().is_empty() {
            return Self::default();
        }
        Self::from_locale(code).unwrap_or(Self::En)
    }

    /// Język z `LC_ALL`, `LC_MESSAGES` i `LANG`: liczy się pierwsza ustawiona zmienna. Bez
    /// żadnej i przy języku, którego program nie ma — angielski.
    pub fn from_posix_locale(variable: impl Fn(&str) -> Option<String>) -> Self {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|name| variable(name).filter(|value| !value.trim().is_empty()))
            .and_then(|value| Self::from_locale(&value))
            .unwrap_or(Self::En)
    }

    /// Język systemu dla pierwszego uruchomienia. Windows nie podaje go w zmiennych
    /// środowiskowych, więc tam program zaczyna w języku domyślnym.
    pub fn of_system() -> Self {
        if cfg!(windows) {
            Self::default()
        } else {
            Self::from_posix_locale(|name| std::env::var(name).ok())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tr_returns_translation_for_every_language() {
        assert_eq!(tr(key::QSO_CALLSIGN, Language::Pl), "Znak korespondenta");
        assert_eq!(tr(key::QSO_CALLSIGN, Language::En), "Callsign");
        assert_eq!(tr(key::QSO_CALLSIGN, Language::De), "Rufzeichen");
        assert_eq!(tr(key::QSO_CALLSIGN, Language::Fr), "Indicatif");
        assert_eq!(tr(key::QSO_CALLSIGN, Language::Es), "Indicativo");
        assert_eq!(tr(key::QSO_CALLSIGN, Language::It), "Indicativo");
        assert_eq!(
            tr(key::QSO_CALLSIGN, Language::Ru),
            "Позывной корреспондента"
        );
    }

    #[test]
    fn language_codes_roundtrip() {
        for lang in Language::ALL {
            assert_eq!(Language::from_code(lang.code()), lang);
        }
    }

    #[test]
    fn v160_6_locale_codes_with_region_and_encoding() {
        for lang in Language::ALL {
            let code = lang.code();
            let region = code.to_uppercase();
            for locale in [
                format!("{code}-{region}"),
                format!("{code}_{region}"),
                format!("{code}_{region}.UTF-8"),
                format!("{region}_{region}@euro"),
                format!(" {code}.utf8 "),
            ] {
                assert_eq!(Language::from_locale(&locale), Some(lang), "{locale}");
                assert_eq!(Language::from_code(&locale), lang, "{locale}");
            }
        }
        for other in ["", "C", "C.UTF-8", "POSIX", "xx_XX", "plx", "p"] {
            assert_eq!(Language::from_locale(other), None, "{other}");
        }
    }

    /// Ustawienia z nowszej wersji mogą mieć język, którego ta wersja nie zna.
    #[test]
    fn v160_6_unknown_code_means_english_and_no_code_the_default() {
        for unknown in ["xx", "pt_BR", "zz-ZZ", "klingon"] {
            assert_eq!(Language::from_code(unknown), Language::En, "{unknown}");
        }
        assert_eq!(Language::from_code(""), Language::Pl);
        assert_eq!(Language::from_code("  "), Language::Pl);
    }

    #[test]
    fn v160_6_system_language_takes_the_first_set_variable() {
        let system = |set: &[(&str, &str)]| {
            Language::from_posix_locale(|name| {
                let found = set.iter().find(|(variable, _)| *variable == name);
                found.map(|(_, value)| (*value).to_string())
            })
        };
        let (all, messages, lang) = ("LC_ALL", "LC_MESSAGES", "LANG");
        assert_eq!(system(&[(lang, "pl_PL.UTF-8")]), Language::Pl);
        assert_eq!(
            system(&[(lang, "pl_PL.UTF-8"), (messages, "de_DE.UTF-8")]),
            Language::De
        );
        assert_eq!(
            system(&[(lang, "pl_PL"), (messages, "de_DE"), (all, "fr_FR")]),
            Language::Fr
        );
        // Pusta zmienna to zmienna nieustawiona.
        assert_eq!(
            system(&[(all, ""), (messages, " "), (lang, "it_IT.UTF-8")]),
            Language::It
        );
        // Ustawiona zmienna rozstrzyga także wtedy, gdy programu w tym języku nie ma.
        assert_eq!(system(&[(all, "C"), (lang, "pl_PL.UTF-8")]), Language::En);
        assert_eq!(system(&[(lang, "ja_JP.UTF-8")]), Language::En);
        assert_eq!(system(&[]), Language::En);
    }

    #[test]
    fn msg_substitutes_named_arguments() {
        let msg = Msg::new(key::MSG_QSO_SAVED)
            .arg("callsign", "SP6INA")
            .arg("band", "20m")
            .arg("mode", "CW");

        let text_pl = msg.text(Language::Pl);
        assert_eq!(text_pl, "Zapisano łączność z: SP6INA (20m, CW)");
        assert!(!text_pl.contains('{'));
        assert!(!text_pl.contains('}'));

        let text_en = msg.text(Language::En);
        assert_eq!(text_en, "QSO saved with: SP6INA (20m, CW)");
        assert!(!text_en.contains('{'));
        assert!(!text_en.contains('}'));
    }

    #[test]
    fn msg_with_missing_argument_keeps_placeholder() {
        let msg = Msg::new(key::MSG_QSO_SAVED)
            .arg("callsign", "SP6INA")
            .arg("mode", "CW");

        let text_pl = msg.text(Language::Pl);
        assert_eq!(text_pl, "Zapisano łączność z: SP6INA ({band}, CW)");
        assert!(text_pl.contains("{band}"));
    }

    #[test]
    fn msg_display_uses_english() {
        let msg = Msg::new(key::MSG_QSO_NOT_SAVED).arg("reason", "duplicate callsign");

        assert_eq!(format!("{msg}"), msg.text(Language::En));
        assert_eq!(format!("{msg}"), "QSO not saved: duplicate callsign");
    }

    #[test]
    fn manual_returns_sections_for_all_languages() {
        for lang in Language::ALL {
            let sections = manual(lang);
            assert_eq!(sections.len(), 17);
            assert_eq!(sections[0].id, "start");
            assert_ne!(sections[0].title, "");
            assert_ne!(sections[0].body, "");
        }
    }
}
