// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Cyfry skrócone (cut numbers) w odbieranej wymianie na CW (`v1.6.0`, Bramka `#2`): litera
//! nadana zamiast cyfry. `B` i `G` to dwa zwyczaje skracania siódemki; `4` i `6` nie mają
//! skrótu.

/// Cyfra nadawana skrótem `letter` (wielka litera).
#[must_use]
pub const fn digit(letter: char) -> Option<char> {
    Some(match letter {
        'T' | 'O' => '0',
        'A' => '1',
        'U' => '2',
        'V' => '3',
        'E' => '5',
        'B' | 'G' => '7',
        'D' => '8',
        'N' => '9',
        _ => return None,
    })
}

/// Liczba zapisana cyframi, gdy `token` składa się z cyfr i co najmniej jednego skrótu.
#[must_use]
pub fn digits(token: &str) -> Option<String> {
    let mut cut = false;
    let number: Option<String> = token
        .chars()
        .map(|c| {
            if c.is_ascii_digit() {
                return Some(c);
            }
            cut = true;
            digit(c.to_ascii_uppercase())
        })
        .collect();
    number.filter(|_| cut)
}

/// Raport z formularza: `5NN` to `599`. Wszystko, co raportem nie jest, zostaje bez zmian.
#[must_use]
pub fn report(text: &str) -> Option<String> {
    digits(text.trim()).filter(|number| {
        let bytes = number.as_bytes();
        (2..=3).contains(&bytes.len())
            && (b'1'..=b'5').contains(&bytes[0])
            && bytes[1..].iter().all(|b| *b != b'0')
    })
}

/// Skróty cyfr nadaje się tylko na CW.
#[must_use]
pub fn used_in(mode: &str) -> bool {
    crate::core::qso::station_mode(mode, None) == "CW"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_stand_for_digits() {
        for (cut, number) in [
            ("5NN", "599"),
            ("TT1", "001"),
            ("OO1", "001"),
            ("A5", "15"),
            ("a5", "15"),
            ("ATT", "100"),
            ("AUV4E6BDN", "123456789"),
            ("G", "7"),
        ] {
            assert_eq!(digits(cut).as_deref(), Some(number), "{cut}");
        }
        for not_cut in ["599", "", "KW", "CT", "5NNK", "EU-115", "Ł"] {
            assert_eq!(digits(not_cut), None, "{not_cut}");
        }
    }

    #[test]
    fn only_a_report_is_read_as_a_report() {
        for (text, number) in [
            ("5NN", Some("599")),
            (" enn ", Some("599")),
            ("5N", Some("59")),
        ] {
            assert_eq!(report(text).as_deref(), number, "{text}");
        }
        for other in ["599", "-12", "TNX", "TT", "T5T", "5NN1", "NN", ""] {
            assert_eq!(report(other), None, "{other}");
        }
    }

    #[test]
    fn cut_numbers_belong_to_cw() {
        for (mode, cw) in [
            ("CW", true),
            ("CW-U", true),
            ("SSB", false),
            ("RTTY", false),
            ("FT8", false),
            ("", false),
        ] {
            assert_eq!(used_in(mode), cw, "{mode}");
        }
    }
}
