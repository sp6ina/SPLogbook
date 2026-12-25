// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Tekst wiadomości JS8: alfabet i gotowe odpowiedzi. Czyste funkcje, bez sieci.

/// Najdłuższa treść wiadomości. Protokół granicy nie ma, ale 200 znaków to już kilka minut
/// nadawania z normalną prędkością.
pub const MAX_BODY: usize = 200;

/// Znaki, które JS8 umie nadać (tabela kodowa JS8Call), poza literami i cyframi.
const SIGNS: &str = " .-+?!\"/";

/// Tekst do nadania: wielkie litery, bez znaków sterujących i bez zdublowanych spacji.
#[must_use]
pub fn normalized(text: &str) -> String {
    let upper = text.to_uppercase();
    let words = upper.split(|c: char| c.is_whitespace() || c.is_control());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// Znaki spoza alfabetu JS8, każdy raz, w kolejności występowania. JS8Call pominąłby je bez
/// słowa, więc operator musi zobaczyć je przed wysłaniem.
#[must_use]
pub fn unsupported(text: &str) -> Vec<char> {
    let mut found = Vec::new();
    for sign in normalized(text).chars() {
        let known = sign.is_ascii_uppercase() || sign.is_ascii_digit() || SIGNS.contains(sign);
        if !known && !found.contains(&sign) {
            found.push(sign);
        }
    }
    found
}

/// Adresat: znak albo grupa (`@NAZWA`). `None`, gdy to nie jest adres.
#[must_use]
pub fn addressee(text: &str) -> Option<String> {
    let to = text.trim().to_uppercase();
    let name = to.strip_prefix('@').unwrap_or(&to);
    let valid = (2..=14).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '/')
        // Znak ma cyfrę i literę; grupa nie musi.
        && (to.starts_with('@')
            || (name.contains(|c: char| c.is_ascii_digit())
                && name.contains(|c: char| c.is_ascii_uppercase())));
    valid.then_some(to)
}

/// Gotowa odpowiedź.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickReply {
    /// Raport siły sygnału tej stacji.
    Snr,
    Info,
    Status,
    Hearing,
}

impl QuickReply {
    pub const ALL: [Self; 4] = [Self::Snr, Self::Info, Self::Status, Self::Hearing];

    /// Nazwa polecenia w protokole JS8.
    #[must_use]
    pub const fn command(self) -> &'static str {
        match self {
            Self::Snr => "SNR",
            Self::Info => "INFO",
            Self::Status => "STATUS",
            Self::Hearing => "HEARING?",
        }
    }
}

/// Dane, z których powstaje gotowa odpowiedź; czego nie wiadomo, tego nie ma.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplyFacts<'a> {
    /// Ostatni raport SNR stacji.
    pub snr: Option<i32>,
    /// Opis stacji operatora z ustawień JS8Call.
    pub info: &'a str,
    /// Status operatora z ustawień JS8Call.
    pub status: &'a str,
}

/// Treść gotowej odpowiedzi; `None`, gdy brakuje do niej danych.
#[must_use]
pub fn quick_body(reply: QuickReply, facts: ReplyFacts<'_>) -> Option<String> {
    let command = reply.command();
    let with = |text: &str| {
        let text = normalized(text);
        (!text.is_empty()).then(|| format!("{command} {text}"))
    };
    match reply {
        // Zapis raportu jak w JS8Call: znak i dwie cyfry.
        QuickReply::Snr => facts.snr.map(|snr| format!("{command} {snr:+03}")),
        QuickReply::Info => with(facts.info),
        QuickReply::Status => with(facts.status),
        QuickReply::Hearing => Some(command.to_string()),
    }
}

/// Dlaczego wiadomości nie da się złożyć.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextProblem {
    NoAddressee,
    Empty,
    TooLong,
    /// Znaki, których JS8 nie nada.
    Unsupported(Vec<char>),
}

/// Dokładny tekst wiadomości: `ADRESAT TREŚĆ`, jak w poleceniach JS8Call.
///
/// # Errors
/// Zły adresat, pusta albo za długa treść, znaki spoza alfabetu.
pub fn message(to: &str, body: &str) -> Result<String, TextProblem> {
    let to = addressee(to).ok_or(TextProblem::NoAddressee)?;
    let body = normalized(body);
    if body.is_empty() {
        return Err(TextProblem::Empty);
    }
    if body.chars().count() > MAX_BODY {
        return Err(TextProblem::TooLong);
    }
    let unsupported = unsupported(&body);
    if !unsupported.is_empty() {
        return Err(TextProblem::Unsupported(unsupported));
    }
    Ok(format!("{to} {body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v160_4a_only_the_js8_alphabet_is_sent() {
        assert_eq!(unsupported("tnx 599 K1ABC/P? \"73\" -+!."), [] as [char; 0]);
        assert_eq!(
            unsupported("Dziękuję, żółw #1 ą"),
            ['Ę', ',', 'Ż', 'Ó', 'Ł', '#', 'Ą']
        );
        assert_eq!(normalized("  hello\n\tworld  73 "), "HELLO WORLD 73");
    }

    #[test]
    fn v160_4a_an_addressee_is_a_callsign_or_a_group() {
        for (text, to) in [
            ("k1abc", Some("K1ABC")),
            (" SP6INA/P ", Some("SP6INA/P")),
            ("@ALLCALL", Some("@ALLCALL")),
            ("@hb", Some("@HB")),
            ("HELLO", None),
            ("599", None),
            ("@", None),
            ("K1ABC SNR?", None),
            ("", None),
            ("K1ABCDEFGHIJKLMN", None),
        ] {
            assert_eq!(addressee(text).as_deref(), to, "{text}");
        }
    }

    #[test]
    fn v160_4a_quick_replies_use_only_known_data() {
        let facts = ReplyFacts {
            snr: Some(-7),
            info: "20W dipole",
            status: "",
        };
        let body = |reply| quick_body(reply, facts);
        assert_eq!(body(QuickReply::Snr).as_deref(), Some("SNR -07"));
        assert_eq!(body(QuickReply::Info).as_deref(), Some("INFO 20W DIPOLE"));
        assert_eq!(body(QuickReply::Status), None, "nothing to send");
        assert_eq!(body(QuickReply::Hearing).as_deref(), Some("HEARING?"));
        assert_eq!(quick_body(QuickReply::Snr, ReplyFacts::default()), None);
        let loud = ReplyFacts {
            snr: Some(5),
            ..facts
        };
        assert_eq!(
            quick_body(QuickReply::Snr, loud).as_deref(),
            Some("SNR +05")
        );
    }

    #[test]
    fn v160_4a_a_message_is_built_or_refused_with_a_reason() {
        assert_eq!(message("k1abc", " tnx  73").as_deref(), Ok("K1ABC TNX 73"));
        assert_eq!(message("", "73"), Err(TextProblem::NoAddressee));
        assert_eq!(message("K1ABC", " \n "), Err(TextProblem::Empty));
        let long = "A".repeat(MAX_BODY + 1);
        assert_eq!(message("K1ABC", &long), Err(TextProblem::TooLong));
        assert!(message("K1ABC", &long[1..]).is_ok());
        let wrong = TextProblem::Unsupported(vec!['Ł']);
        assert_eq!(message("K1ABC", "ŁÓDŹ".get(..2).unwrap()), Err(wrong));
    }
}
