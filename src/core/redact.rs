// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Redakcja danych wrażliwych w tekstach diagnostycznych (komunikaty CAT, raporty awarii).
//!
//! Funkcja [`redact_sensitive_info`] pochodzi z `cat::tx_arbiter` (przeniesiona do `core`
//! w STAGE-V141 #8, `cat` ją re-eksportuje — zachowanie bez zmian), żeby raport awarii z
//! `core` mógł korzystać z tej samej redakcji bez naruszania granic modułów (D-29).

/// Klucze sekretów: wartość po kluczu zostaje zastąpiona `[REDACTED]`.
const SECRET_KEYS: &[&[u8]] = &[
    b"password=",
    b"password:",
    b"token=",
    b"token:",
    b"secret=",
    b"secret:",
    b"client_id=",
    b"pass=",
    b"pass:",
    b"pswd=",
    b"pswd:",
    b"pwd=",
    b"pwd:",
    b"passwd=",
    b"passwd:",
    b"upload_code=",
    b"upload_code:",
    b"bearer ",
    b"x-api-key=",
    b"x-api-key:",
    b"api_key=",
    b"api_key:",
    b"apikey=",
    b"apikey:",
];

/// Klucze danych lokalizacji (lokator, współrzędne) — redagowane w raportach awarii; wartość
/// kończy się na pierwszym separatorze. Formy `klucz":` obejmują JSON (`"gridsquare": "JO81LC"`).
pub const LOCATION_KEYS: &[&[u8]] = &[
    b"gridsquare=",
    b"gridsquare:",
    b"gridsquare\":",
    b"locator=",
    b"locator:",
    b"locator\":",
    b"latitude=",
    b"latitude:",
    b"latitude\":",
    b"longitude=",
    b"longitude:",
    b"longitude\":",
    b"lat=",
    b"lat\":",
    b"lon=",
    b"lon\":",
];

/// Klucze QTH — wartość bywa wielowyrazowa (`qth=Nowy Sącz`), więc kończy się dopiero na
/// `,`, `;`, `&`, cudzysłowie lub końcu linii ([`ValueEnd::Phrase`]).
pub const QTH_KEYS: &[&[u8]] = &[b"qth=", b"qth:", b"qth\":"];

/// Nagłówki `Authorization` i `Cookie` — schemat (`Bearer`, `Basic`, …) i poświadczenia
/// zastępowane razem, do końca linii ([`ValueEnd::Line`]).
pub const AUTHORIZATION_KEYS: &[&[u8]] = &[
    b"authorization:",
    b"authorization=",
    b"authorization\":",
    b"cookie:",
    b"cookie\":",
];

const REPLACEMENT: &str = "[REDACTED]";

/// Zastępnik ramki logowania KNS (O7).
pub const KNS_ID_REDACTED: &str = "##ID[REDACTED];";

/// Ramka logowania KNS `##ID<konto><hasło>;` (dowolna wielkość liter, więcej niż jeden
/// znak argumentu) → [`KNS_ID_REDACTED`]. Odpowiedzi `##ID0;`/`##ID1;` zostają.
///
/// Argument kończy `;` albo koniec linii (komunikat błędu bez `;`). `10B.1a` (`C-01`): krótka
/// odpowiedź (`##ID0;`) nie przerywa skanowania — każde kolejne `##ID…` w tekście (ramka,
/// komunikat błędu, cały raport) jest sprawdzane; pętla bez rekursji.
#[must_use]
pub fn redact_kns_login(text: String) -> String {
    // `to_ascii_uppercase` nie zmienia długości bajtowej, więc indeksy są wspólne.
    let upper = text.to_ascii_uppercase();
    if !upper.contains("##ID") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(found) = upper[pos..].find("##ID") {
        let start = pos + found;
        let arg_start = start + 4;
        let end = upper[arg_start..]
            .find([';', '\n'])
            .map_or(text.len(), |i| {
                let at = arg_start + i;
                if upper.as_bytes()[at] == b';' {
                    at + 1
                } else {
                    at
                }
            });
        let argument = text[arg_start..end].trim_end_matches(';').trim_end();
        if argument.chars().count() <= 1 {
            out.push_str(&text[pos..end]);
        } else {
            out.push_str(&text[pos..start]);
            out.push_str(KNS_ID_REDACTED);
        }
        pos = end;
    }
    out.push_str(&text[pos..]);
    out
}

/// Dodatkowe formy kluczy sekretów redagowane w raportach awarii: klucze JSON (`"password":`,
/// także `"password" :`). Od re-audytu MED-R2-02 [`SECRET_KEYS`] dopuszcza cudzysłów zamykający
/// przed separatorem, więc lista jest nadmiarowa poza `client_id":` — zostaje jako jawny kontrakt.
pub const SPACED_SECRET_KEYS: &[&[u8]] = &[
    b"password\":",
    b"token\":",
    b"secret\":",
    b"api_key\":",
    b"apikey\":",
    b"x-api-key\":",
    b"client_id\":",
];

/// Gdzie kończy się wartość po kluczu (wartość w cudzysłowie zawsze do cudzysłowu zamykającego).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueEnd {
    /// Pojedynczy token: do `&`, spacji, `;`, `,`, cudzysłowu lub końca linii.
    Token,
    /// Fraza (np. wielowyrazowe QTH): do `,`, `;`, `&`, `"` lub końca linii.
    Phrase,
    /// Do końca linii (nagłówek `Authorization` ze schematem).
    Line,
}

impl ValueEnd {
    fn stops_at(self, b: u8) -> bool {
        match self {
            Self::Token => matches!(b, b'&' | b' ' | b';' | b',' | b'"' | b'\'' | b'\n' | b'\r'),
            Self::Phrase => matches!(b, b'&' | b';' | b',' | b'"' | b'\n' | b'\r'),
            Self::Line => matches!(b, b'\n' | b'\r'),
        }
    }
}

/// Zastępuje wrażliwe dane w komunikatach diagnostycznych (hasła, tokeny, tajemnice, ramka
/// logowania LAN Kenwood).
pub fn redact_sensitive_info(msg: &str) -> String {
    redact_kns_login(redact_keys(msg, SECRET_KEYS))
}

/// Zastępuje wartości po kluczach `patterns` (bez rozróżniania wielkości liter) do najbliższego
/// separatora ([`ValueEnd::Token`]): spacje i tabulatory po kluczu są pomijane (`password: x`),
/// a wartość w cudzysłowie (`password: "x"`, `'x'`, format `{:?}` i JSON) jest zastępowana
/// w całości aż do cudzysłowu zamykającego (z obsługą `\"`) lub końca linii.
///
/// Klucz zakończony separatorem `:`/`=` dopuszcza przed separatorem poziome białe znaki
/// (` `/`\t`), a klucz bez cudzysłowu także cudzysłów zamykający nazwy — `"token" : "x"`,
/// `Authorization : Basic …` (re-audyt MED-R2-02). Klucz z cudzysłowem (`lat":`) wymaga go nadal.
pub fn redact_keys(msg: &str, patterns: &[&[u8]]) -> String {
    redact_values(msg, patterns, ValueEnd::Token)
}

/// Implementacja wspólna dla [`redact_keys`] i [`redact_keys_until`] (bajtowo, UTF-8 bezpiecznie:
/// granice znaków przez `ceil_char_boundary`/`floor_char_boundary`, bez `to_lowercase`, F-18).
fn redact_values(msg: &str, patterns: &[&[u8]], value_end: ValueEnd) -> String {
    let mut out = msg.to_string();
    for &key in patterns {
        // `pat` — nazwa klucza (bez separatora i cudzysłowu zamykającego), dopasowywana bajtowo.
        let (pat, separator) = split_key(key);
        let mut search_from = 0;
        while search_from + pat.len() <= out.len() {
            let haystack = &out.as_bytes()[search_from..];
            let found = haystack
                .windows(pat.len())
                .position(|window| window.eq_ignore_ascii_case(pat));

            let Some(rel_pos) = found else {
                break;
            };

            let Some(mut start) =
                separator_end(out.as_bytes(), search_from + rel_pos + pat.len(), separator)
            else {
                search_from += rel_pos + 1;
                continue;
            };
            while matches!(out.as_bytes().get(start), Some(b' ' | b'\t')) {
                start += 1;
            }
            let rest_bytes = &out.as_bytes()[start..];
            let (start, end) = if let Some(&quote @ (b'"' | b'\'')) = rest_bytes.first() {
                (
                    start + 1,
                    start + 1 + closing_quote(&rest_bytes[1..], quote),
                )
            } else {
                let rel_end = rest_bytes
                    .iter()
                    .position(|&b| value_end.stops_at(b))
                    .unwrap_or(rest_bytes.len());
                (start, start + rel_end)
            };

            let safe_start = out.ceil_char_boundary(start);
            let safe_end = out.floor_char_boundary(end).max(safe_start);

            out.replace_range(safe_start..safe_end, REPLACEMENT);
            search_from = safe_start + REPLACEMENT.len();
        }
    }
    out
}

/// Separator klucza wzorca `key` (`klucz:`, `klucz=`, `klucz":`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeySeparator {
    /// `:` albo `=`.
    byte: u8,
    /// Czy wzorzec zawiera cudzysłów zamykający nazwę (`klucz":`) — wtedy jest wymagany.
    quoted: bool,
}

/// Dzieli wzorzec na nazwę klucza i separator; wzorzec bez `:`/`=` na końcu (`bearer `)
/// jest dopasowywany dosłownie.
fn split_key(key: &[u8]) -> (&[u8], Option<KeySeparator>) {
    match key.split_last() {
        Some((&byte @ (b':' | b'='), name)) => match name.strip_suffix(b"\"") {
            Some(name) => (name, Some(KeySeparator { byte, quoted: true })),
            None => (
                name,
                Some(KeySeparator {
                    byte,
                    quoted: false,
                }),
            ),
        },
        _ => (key, None),
    }
}

/// Pozycja za separatorem klucza, którego nazwa kończy się w `bytes[index]`: cudzysłów
/// zamykający (wymagany dla wzorca `klucz":`, opcjonalny dla pozostałych), poziome białe znaki,
/// potem `:`/`=`. `None`, gdy to nie jest ten klucz.
fn separator_end(bytes: &[u8], mut index: usize, separator: Option<KeySeparator>) -> Option<usize> {
    let Some(separator) = separator else {
        return Some(index);
    };
    if bytes.get(index) == Some(&b'"') {
        index += 1;
    } else if separator.quoted {
        return None;
    }
    while matches!(bytes.get(index), Some(b' ' | b'\t')) {
        index += 1;
    }
    (bytes.get(index) == Some(&separator.byte)).then_some(index + 1)
}

/// Pozycja cudzysłowu zamykającego `quote` w `inner` (po otwierającym); `\x` pomija znak,
/// koniec linii lub tekstu zamyka wartość bez cudzysłowu.
fn closing_quote(inner: &[u8], quote: u8) -> usize {
    let mut index = 0;
    while index < inner.len() {
        match inner[index] {
            b'\\' if index + 1 < inner.len() && inner[index + 1] != b'\n' => index += 2,
            b'\n' | b'\r' => return index,
            b if b == quote => return index,
            _ => index += 1,
        }
    }
    inner.len()
}

/// Jak [`redact_keys`], ale z wybranym końcem wartości niecytowanej ([`ValueEnd`]).
pub fn redact_keys_until(msg: &str, patterns: &[&[u8]], value_end: ValueEnd) -> String {
    redact_values(msg, patterns, value_end)
}

/// Zamazuje ścieżkę katalogu domowego i nazwę użytkownika w ścieżkach (`~` i `<user>`).
///
/// `homes` to warianty katalogu domowego (np. `C:\\Users\\jan`, `/home/jan`); porównanie
/// bez rozróżniania wielkości liter (także polskich i innych znaków Unicode, `Łukasz`/`łukasz`)
/// i niezależnie od rodzaju ukośnika. `user` (jeśli znany)
/// jest zamazywany tylko jako segment ścieżki (`\\jan\\`, `/jan/`), nie jako zwykłe słowo.
pub fn redact_home(text: &str, homes: &[String], user: Option<&str>) -> String {
    let mut out = text.to_string();
    let mut variants: Vec<String> = Vec::new();
    for home in homes {
        let trimmed = home.trim_end_matches(['/', '\\']);
        if trimmed.len() < 3 {
            continue;
        }
        variants.push(trimmed.to_string());
        variants.push(trimmed.replace('\\', "/"));
        variants.push(trimmed.replace('/', "\\"));
        variants.push(trimmed.replace('\\', "\\\\"));
    }
    variants.sort_by_key(|v| std::cmp::Reverse(v.len()));
    variants.dedup();
    for variant in &variants {
        out = replace_ignore_case(&out, variant, "~");
    }
    if let Some(user) = user.map(str::trim).filter(|u| u.chars().count() >= 2) {
        for (left, right) in [("/", "/"), ("\\", "\\"), ("\\\\", "\\\\")] {
            out = replace_ignore_case(
                &out,
                &format!("{left}{user}{right}"),
                &format!("{left}<user>{right}"),
            );
        }
    }
    out
}

/// Zamiana wszystkich wystąpień `needle` bez rozróżniania wielkości liter (Unicode: znak po
/// znaku przez `char::to_lowercase`, więc `Ł`/`ł` czy `Ä`/`ä` są równe; długość w bajtach może
/// się różnić, więc porównanie idzie po znakach tekstu źródłowego).
fn replace_ignore_case(haystack: &str, needle: &str, replacement: &str) -> String {
    let needle: Vec<char> = needle.chars().collect();
    if needle.is_empty() {
        return haystack.to_string();
    }
    let mut out = String::with_capacity(haystack.len());
    let mut rest = haystack;
    while let Some(first) = rest.chars().next() {
        if let Some(len) = prefix_len_ignore_case(rest, &needle) {
            out.push_str(replacement);
            rest = &rest[len..];
        } else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    out
}

/// Długość w bajtach prefiksu `text` równego `needle` bez rozróżniania wielkości liter.
fn prefix_len_ignore_case(text: &str, needle: &[char]) -> Option<usize> {
    let mut chars = text.char_indices();
    for &expected in needle {
        let (_, actual) = chars.next()?;
        if actual != expected && !actual.to_lowercase().eq(expected.to_lowercase()) {
            return None;
        }
    }
    Some(chars.next().map_or(text.len(), |(index, _)| index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_and_location_keys_are_redacted() {
        let text = "url?password=hunter2&lat=51.1 token=abc gridsquare=JO81LC qth=Wroclaw; ok";
        let secrets = redact_sensitive_info(text);
        assert!(
            !secrets.contains("hunter2") && !secrets.contains("abc"),
            "{secrets}"
        );
        assert!(
            secrets.contains("JO81LC"),
            "location stays in plain CAT diagnostics"
        );
        let both = redact_keys_until(
            &redact_keys(&secrets, LOCATION_KEYS),
            QTH_KEYS,
            ValueEnd::Phrase,
        );
        for leaked in ["51.1", "JO81LC", "Wroclaw"] {
            assert!(!both.contains(leaked), "{both}");
        }
        assert!(both.ends_with(" ok"));
    }

    /// Audyt CRIT-01: nagłówek `Authorization` traci schemat i poświadczenia w całości.
    #[test]
    fn authorization_headers_lose_the_scheme_and_the_credentials() {
        for (input, leaked) in [
            ("Authorization: Bearer eyJhbGciOi.payload.sig", "eyJhbGciOi"),
            (
                "authorization: Basic dXNlcjpodW50ZXIy\nnext line",
                "dXNlcjpodW50ZXIy",
            ),
            ("AUTHORIZATION:Bearer abc123", "abc123"),
            ("headers: {\"authorization\": \"Bearer tok_9\"}", "tok_9"),
        ] {
            let out = redact_keys_until(
                &redact_sensitive_info(input),
                AUTHORIZATION_KEYS,
                ValueEnd::Line,
            );
            assert!(!out.contains(leaked), "{input} -> {out}");
            assert!(!out.contains("Basic") && !out.contains("Bearer"), "{out}");
        }
        let out = redact_keys_until(
            "authorization: Basic dXNlcjpodW50ZXIy\nnext line",
            AUTHORIZATION_KEYS,
            ValueEnd::Line,
        );
        assert_eq!(out, "authorization: [REDACTED]\nnext line");
    }

    /// Audyt CRIT-01: wartości w cudzysłowie (`{:?}` i JSON) są zastępowane w całości.
    #[test]
    fn quoted_values_are_replaced_whole() {
        let debug = r#"Config { password: "hunter2", token: "abc", gridsquare: "JO81LC", ok: 1 }"#;
        let out = redact_keys(&redact_sensitive_info(debug), LOCATION_KEYS);
        assert_eq!(
            out,
            r#"Config { password: "[REDACTED]", token: "[REDACTED]", gridsquare: "[REDACTED]", ok: 1 }"#
        );

        let json = r#"{"password":"hun\"ter2","token": "abc","gridsquare":"JO81LC","n":1}"#;
        let out = redact_keys(&redact_keys(json, SPACED_SECRET_KEYS), LOCATION_KEYS);
        for leaked in ["hun", "ter2", "abc", "JO81LC"] {
            assert!(!out.contains(leaked), "{out}");
        }
        assert!(out.ends_with(r#","n":1}"#), "{out}");

        // Bez cudzysłowu zamykającego: do końca linii, następna linia zostaje.
        let out = redact_sensitive_info("password: 'abc def\nnext");
        assert_eq!(out, "password: '[REDACTED]\nnext");
        // Spacje po kluczu nie zostawiają wartości (dotyczy też diagnostyki CAT).
        assert_eq!(
            redact_sensitive_info("password: hunter2 ok"),
            "password: [REDACTED] ok"
        );
    }

    /// Audyt MED-03: wielowyrazowe QTH do `,`/`;`/`&`/końca linii.
    #[test]
    fn multi_word_qth_is_redacted_to_the_separator() {
        for (input, expected) in [
            ("qth=Nowy Sącz,next=1", "qth=[REDACTED],next=1"),
            ("QTH: Nowy Sącz Zdrój\nline 2", "QTH: [REDACTED]\nline 2"),
            ("a&qth=Bielsko Biała&b=2", "a&qth=[REDACTED]&b=2"),
            (r#"qth: "Nowy Sącz", x"#, r#"qth: "[REDACTED]", x"#),
        ] {
            assert_eq!(
                redact_keys_until(input, QTH_KEYS, ValueEnd::Phrase),
                expected
            );
        }
    }

    /// Audyt MED-03: polskie i inne znaki Unicode w ścieżce domowej i nazwie użytkownika.
    #[test]
    fn unicode_home_paths_and_user_names_are_masked_case_insensitively() {
        let homes = vec!["C:\\Users\\Łukasz".to_string(), "/home/Żaneta".to_string()];
        let text = "at c:\\users\\łukasz\\src\\x.rs and C:/USERS/ŁUKASZ/a and /home/żaneta/.config \
                    and D:\\data\\ŁUKASZ\\log and Łukasz said hi";
        let out = redact_home(text, &homes, Some("łukasz"));
        assert!(out.contains("at ~\\src\\x.rs"), "{out}");
        assert!(out.contains("and ~/a"), "{out}");
        assert!(out.contains("and ~/.config"), "{out}");
        assert!(out.contains("D:\\data\\<user>\\log"), "{out}");
        assert!(
            out.contains("Łukasz said hi"),
            "a bare word is not a path segment"
        );
        // Znaki zmieniające długość przy zmianie wielkości liter nie psują wyniku.
        assert_eq!(
            redact_home(
                "/home/İrem/x and /HOME/i̇rem/y",
                &["/home/İrem".to_string()],
                None
            ),
            "~/x and /HOME/i̇rem/y"
        );
    }

    /// Re-audyt MED-R2-02 / NEW-LOW-01: spacja lub tabulator przed `:`/`=` (JSON pisany
    /// z odstępami, nagłówek `Authorization : …`) nie omija redakcji.
    #[test]
    fn keys_with_whitespace_before_the_separator_are_redacted() {
        let json = r#"{"token" : "abc", "password" : "sekret", "authorization" : "Basic dXNlcjpwYXNz", "client_id"	: "cid-77"}"#;
        let secrets = redact_keys(&redact_sensitive_info(json), SPACED_SECRET_KEYS);
        let out = redact_keys_until(&secrets, AUTHORIZATION_KEYS, ValueEnd::Line);
        for leaked in ["abc", "sekret", "Basic", "dXNlcjpwYXNz", "cid-77"] {
            assert!(!out.contains(leaked), "`{leaked}` leaked: {out}");
        }
        assert!(out.contains(r#""token" : "[REDACTED]""#), "{out}");
        assert!(out.contains(r#""password" : "[REDACTED]""#), "{out}");
        assert!(out.contains(r#""authorization" : "[REDACTED]""#), "{out}");
        assert!(out.contains(r#""client_id"	: "[REDACTED]""#), "{out}");

        let header =
            "GET /x\nAuthorization : Basic dXNlcjpwYXNz\nauthorization\t=\tBearer abc.def\nok";
        let out = redact_keys_until(header, AUTHORIZATION_KEYS, ValueEnd::Line);
        assert_eq!(
            out,
            "GET /x\nAuthorization : [REDACTED]\nauthorization\t=\t[REDACTED]\nok"
        );

        let plain = redact_sensitive_info("token : abc; password\t= hunter2 secret :x");
        assert_eq!(
            plain,
            "token : [REDACTED]; password\t= [REDACTED] secret :[REDACTED]"
        );

        let location = redact_keys(r#"{"lat" : 51.1, "gridsquare" : "JO81LC"}"#, LOCATION_KEYS);
        assert!(
            !location.contains("51.1") && !location.contains("JO81LC"),
            "{location}"
        );
        let qth = redact_keys_until(
            r#"{"qth" : "Nowy Sącz"} qth = Zielona Góra, ok"#,
            QTH_KEYS,
            ValueEnd::Phrase,
        );
        assert_eq!(qth, r#"{"qth" : "[REDACTED]"} qth = [REDACTED], ok"#);
    }

    /// Wzorzec z cudzysłowem (`lat":`) nadal go wymaga, a sama nazwa bez separatora nie jest
    /// kluczem — tekst bez sekretów zostaje nietknięty, także z wielobajtowymi znakami.
    #[test]
    fn separator_matching_keeps_quoted_keys_strict_and_text_intact() {
        let text = "flat : 3, lat list, token przyszedł, Łódź token—ok, password";
        assert_eq!(redact_keys(text, LOCATION_KEYS), text);
        assert_eq!(redact_sensitive_info(text), text);
        assert_eq!(
            redact_sensitive_info("żółć token  :  ąę🔒 koniec"),
            "żółć token  :  [REDACTED] koniec"
        );
    }

    #[test]
    fn home_paths_and_user_segments_are_masked_in_any_slash_style() {
        let homes = vec!["C:\\Users\\Jan".to_string(), "/home/jan".to_string()];
        let text = "at c:\\users\\jan\\src\\x.rs and C:/Users/Jan/a and /home/jan/.local \
                    and D:\\data\\jan\\log and jan said hi";
        let out = redact_home(text, &homes, Some("jan"));
        assert!(out.contains("at ~\\src\\x.rs"), "{out}");
        assert!(out.contains("and ~/a"), "{out}");
        assert!(out.contains("and ~/.local"), "{out}");
        assert!(out.contains("D:\\data\\<user>\\log"), "{out}");
        assert!(
            out.contains("jan said hi"),
            "a bare word is not a path segment"
        );
    }
}
