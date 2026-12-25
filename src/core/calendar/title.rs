// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Co tytuł zdarzenia mówi o stacji albo zawodach.

use crate::core::contest_rules::RULES;
use std::collections::BTreeSet;

/// Prefiksy krajów i wysp, które wyglądają jak znak (`VP2V` to Brytyjskie Wyspy Dziewicze).
const PREFIXES_LIKE_CALLS: [&str; 41] = [
    "3B6C", "3D2C", "3D2R", "BV9P", "BS7H", "CE0X", "CE0Y", "CE0Z", "CE9A", "E51N", "E51S", "FO0A",
    "FO0M", "FR5E", "FR5G", "FR5T", "FT5W", "FT5X", "FT5Z", "FT8W", "FT8X", "FT8Z", "HK0A", "HK0M",
    "KH5K", "KH7K", "PP0F", "PP0S", "PP0T", "PY0F", "PY0S", "PY0T", "SV2A", "VK0H", "VK0M", "VK9C",
    "VP2E", "VP2M", "VP2V", "VP6D", "VP8F",
];

/// Znaki stacji z tytułu, np. `Uganda (5X7W)`. Pusty wynik, gdy choć jeden wpis w nawiasie nie
/// jest pewnym znakiem: `Canary Is (EA8)` to sam prefiks.
#[must_use]
pub fn calls(title: &str) -> Vec<String> {
    let Some(inner) = title.trim_end().strip_suffix(')') else {
        return Vec::new();
    };
    let Some((_, inner)) = inner.rsplit_once('(') else {
        return Vec::new();
    };
    let words = inner
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '&' | '+' | ';'))
        .filter(|word| !word.is_empty() && !word.eq_ignore_ascii_case("and"));
    let calls: Option<Vec<String>> = words.map(certain_call).collect();
    calls.filter(|calls| calls.len() <= 10).unwrap_or_default()
}

fn certain_call(word: &str) -> Option<String> {
    let call = word.to_ascii_uppercase();
    let looks = call.split('/').count() <= 3 && call.split('/').any(is_plain_call);
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '/';
    let known_prefix = PREFIXES_LIKE_CALLS.contains(&call.as_str());
    (looks && call.len() <= 15 && call.chars().all(allowed) && !known_prefix).then_some(call)
}

/// Prefiks, cyfra i co najmniej jedna litera na końcu.
fn is_plain_call(part: &str) -> bool {
    let bytes = part.as_bytes();
    let Some(last_digit) = bytes.iter().rposition(u8::is_ascii_digit) else {
        return false;
    };
    let suffix = &bytes[last_digit + 1..];
    let prefix = &bytes[..last_digit];
    (1..=4).contains(&suffix.len())
        && (1..=6).contains(&prefix.len())
        && prefix.iter().any(u8::is_ascii_alphabetic)
        && bytes.iter().all(u8::is_ascii_alphanumeric)
}

/// Zawody programu o tej samej nazwie i emisji. Pasuje tylko pełna zgodność: podobny tytuł to
/// inne zawody.
#[must_use]
pub fn contest(title: &str) -> Option<&'static str> {
    let wanted = contest_words(title);
    if wanted.is_empty() {
        return None;
    }
    let found = RULES.iter().find(|rule| contest_words(rule.name) == wanted);
    found.map(|rule| rule.name)
}

/// Słowa nazwy bez tych, które kalendarze opuszczają albo piszą różnie.
fn contest_words(name: &str) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    for word in name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let word = word.to_lowercase();
        match word.as_str() {
            "contest" | "dx" | "the" | "inter" | "international" => {}
            "ww" | "worldwide" => words.extend(["world".to_string(), "wide".to_string()]),
            "phone" => _ = words.insert("ssb".to_string()),
            "european" => _ = words.insert("eu".to_string()),
            _ => _ = words.insert(word),
        }
    }
    words
}
