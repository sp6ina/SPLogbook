// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wyszukiwanie przybliżone palety poleceń (`v1.6.0` #2, `2B`): brak polskich znaków, początki
//! słów, skróty z pierwszych liter, kolejne litery i pojedyncza literówka.
//!
//! Kolejność jest stała: najpierw rodzaj dopasowania ([`Fit`]), potem miejsce w nazwie, a przy
//! remisie kolejność pozycji na liście.

/// Rodzaj dopasowania, od najlepszego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// Cała nazwa.
    Exact,
    /// Początek nazwy.
    Start,
    /// Każde słowo zapytania zaczyna inne słowo nazwy.
    Words,
    /// Ciąg w środku nazwy.
    Inside,
    /// Pierwsze litery kolejnych słów (`zd` → „Zmień dziennik”).
    Initials,
    /// Słowo kluczowe albo opis pozycji.
    Keyword,
    /// Jedna literówka w słowie (dwie w długim).
    Typo,
    /// Litery zapytania w tej samej kolejności, z przerwami.
    Scattered,
}

/// Dopasowanie pozycji: ranga i znaki nazwy do zaznaczenia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub fit: Fit,
    /// Miejsce i rozrzut dopasowania; mniej znaczy lepiej.
    pub cost: usize,
    /// Numery pasujących znaków nazwy, rosnąco.
    pub marked: Vec<usize>,
}

/// Literówka w słowie kluczowym jest zawsze za literówką w nazwie.
const KEYWORD_COST: usize = 1 << 16;

/// Zapytanie przygotowane raz dla całej listy.
#[derive(Debug, Clone, Default)]
pub struct Query {
    text: Vec<char>,
    words: Vec<Vec<char>>,
}

/// Mała litera bez znaku diakrytycznego. Jeden znak daje jeden znak, więc numery znaków się
/// nie przesuwają.
fn fold(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'ą' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ć' | 'ç' | 'č' => 'c',
        'ę' | 'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ł' => 'l',
        'ń' | 'ñ' => 'n',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' | 'œ' => 'o',
        'ś' | 'š' | 'ß' => 's',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ё' => 'е',
        '\u{a0}' => ' ',
        other => other,
    }
}

fn folded(text: &str) -> Vec<char> {
    text.chars().map(fold).collect()
}

/// Początki i końce słów: ciągów liter i cyfr.
fn word_ranges(text: &[char]) -> Vec<(usize, usize)> {
    let mut words = Vec::new();
    let mut start = None;
    for (index, c) in text.iter().enumerate() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(index),
            (false, Some(from)) => {
                words.push((from, index));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push((from, text.len()));
    }
    words
}

fn position(text: &[char], wanted: &[char]) -> Option<usize> {
    text.windows(wanted.len()).position(|part| part == wanted)
}

impl Query {
    #[must_use]
    pub fn new(text: &str) -> Self {
        let text = folded(text.trim());
        let words = text
            .split(|c| c.is_whitespace())
            .filter(|word| !word.is_empty())
            .map(<[char]>::to_vec)
            .collect();
        Self { text, words }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Dopasowanie do nazwy albo do słów kluczowych; `None`, gdy pozycja nie pasuje.
    #[must_use]
    pub fn find(&self, name: &str, keywords: &str) -> Option<Match> {
        if self.is_empty() {
            return None;
        }
        let name = folded(name);
        let words = word_ranges(&name);
        let keywords = folded(keywords);
        self.in_name(&name, &words)
            .or_else(|| self.in_keywords(&keywords))
            .or_else(|| self.with_typos(&name, &words))
            .or_else(|| {
                let found = self.with_typos(&keywords, &word_ranges(&keywords))?;
                Some(Match {
                    cost: found.cost + KEYWORD_COST,
                    marked: Vec::new(),
                    ..found
                })
            })
            .or_else(|| self.scattered(&name, &words))
    }

    fn in_name(&self, name: &[char], words: &[(usize, usize)]) -> Option<Match> {
        let first = words.first().map_or(0, |word| word.0);
        let last = words.last().map_or(name.len(), |word| word.1);
        let run = |from: usize| (from..from + self.text.len()).collect();
        if name[first..].starts_with(&self.text) {
            let whole = first + self.text.len() == last;
            return Some(Match {
                fit: if whole { Fit::Exact } else { Fit::Start },
                cost: 0,
                marked: run(first),
            });
        }
        if let Some(marked) = self.word_starts(name, words) {
            return Some(marked);
        }
        if let Some(at) = position(name, &self.text) {
            return Some(Match {
                fit: Fit::Inside,
                cost: at,
                marked: run(at),
            });
        }
        self.initials(name, words)
    }

    /// Każde słowo zapytania zaczyna inne słowo nazwy, w dowolnej kolejności.
    fn word_starts(&self, name: &[char], words: &[(usize, usize)]) -> Option<Match> {
        let mut used = vec![false; words.len()];
        let mut marked = Vec::new();
        let mut cost = 0;
        for wanted in &self.words {
            let at = words.iter().enumerate().position(|(index, (from, to))| {
                !used[index] && name[*from..*to].starts_with(wanted)
            })?;
            used[at] = true;
            cost += at;
            marked.extend(words[at].0..words[at].0 + wanted.len());
        }
        marked.sort_unstable();
        Some(Match {
            fit: Fit::Words,
            cost,
            marked,
        })
    }

    /// Pierwsze litery kolejnych słów nazwy; co najmniej dwie.
    fn initials(&self, name: &[char], words: &[(usize, usize)]) -> Option<Match> {
        if self.words.len() != 1 || self.text.len() < 2 {
            return None;
        }
        let initials: Vec<char> = words.iter().map(|word| name[word.0]).collect();
        let at = position(&initials, &self.text)?;
        Some(Match {
            fit: Fit::Initials,
            cost: at,
            marked: words[at..at + self.text.len()]
                .iter()
                .map(|word| word.0)
                .collect(),
        })
    }

    fn in_keywords(&self, keywords: &[char]) -> Option<Match> {
        let words = word_ranges(keywords);
        let starts = |wanted: &Vec<char>| {
            let mut words = words.iter();
            words.any(|(from, to)| keywords[*from..*to].starts_with(wanted))
        };
        let inside = position(keywords, &self.text);
        let cost = if self.words.iter().all(starts) {
            0
        } else {
            1 + inside?
        };
        Some(Match {
            fit: Fit::Keyword,
            cost,
            marked: Vec::new(),
        })
    }

    /// Słowa zapytania z literówką. Słowa krótsze niż cztery znaki muszą się zgadzać.
    fn with_typos(&self, name: &[char], words: &[(usize, usize)]) -> Option<Match> {
        let mut used = vec![false; words.len()];
        let mut marked = Vec::new();
        let mut cost = 0;
        for wanted in &self.words {
            let allowed = match wanted.len() {
                0..4 => 0,
                4..8 => 1,
                _ => 2,
            };
            let mut best: Option<(usize, usize, usize)> = None;
            for (index, (from, to)) in words.iter().enumerate() {
                if used[index] {
                    continue;
                }
                let (errors, length) = prefix_distance(wanted, &name[*from..*to]);
                if errors <= allowed && best.is_none_or(|(least, ..)| errors < least) {
                    best = Some((errors, index, length));
                }
            }
            let (errors, index, length) = best?;
            used[index] = true;
            cost += errors * 16 + index;
            marked.extend(words[index].0..words[index].0 + length);
        }
        marked.sort_unstable();
        Some(Match {
            fit: Fit::Typo,
            cost,
            marked,
        })
    }

    /// Wszystkie litery w tej samej kolejności. Dopasowanie zaczyna się na początku słowa i nie
    /// jest rozrzucone szerzej niż trzykrotna długość zapytania.
    fn scattered(&self, name: &[char], words: &[(usize, usize)]) -> Option<Match> {
        let letters: Vec<char> = self.words.concat();
        if letters.len() < 3 {
            return None;
        }
        let mut best: Option<Match> = None;
        for (start, _) in words {
            let mut marked = Vec::with_capacity(letters.len());
            let mut wanted = letters.iter().peekable();
            for (index, c) in name.iter().enumerate().skip(*start) {
                if wanted.next_if_eq(&c).is_some() {
                    marked.push(index);
                } else if marked.is_empty() {
                    break;
                }
            }
            if wanted.peek().is_some() {
                continue;
            }
            let span = marked.last().map_or(0, |last| last - start + 1);
            if span <= letters.len() * 3 && best.as_ref().is_none_or(|b| span < b.cost) {
                best = Some(Match {
                    fit: Fit::Scattered,
                    cost: span,
                    marked,
                });
            }
        }
        best
    }
}

/// Najmniejsza liczba poprawek (zamiana, brak, nadmiar, przestawienie sąsiednich liter), która
/// zmienia `wanted` w początek słowa `word`, i długość tego początku.
fn prefix_distance(wanted: &[char], word: &[char]) -> (usize, usize) {
    let width = word.len() + 1;
    let mut before = vec![usize::MAX; width];
    let mut previous: Vec<usize> = (0..width).collect();
    for (row, c) in wanted.iter().enumerate() {
        let mut current = vec![row + 1; width];
        for column in 1..width {
            let same = word[column - 1] == *c;
            let mut cost = (previous[column - 1] + usize::from(!same))
                .min(previous[column] + 1)
                .min(current[column - 1] + 1);
            if row > 0
                && column > 1
                && *c == word[column - 2]
                && wanted[row - 1] == word[column - 1]
            {
                cost = cost.min(before[column - 2] + 1);
            }
            current[column] = cost;
        }
        before = std::mem::replace(&mut previous, current);
    }
    let mut best = (usize::MAX, 0_usize);
    for (length, errors) in previous.iter().enumerate() {
        // Przy tej samej liczbie poprawek wygrywa początek tak długi jak zapytanie.
        let closer = length.abs_diff(wanted.len()) < best.1.abs_diff(wanted.len());
        if *errors < best.0 || (*errors == best.0 && closer) {
            best = (*errors, length);
        }
    }
    best
}

/// Numery pasujących pozycji w stałej kolejności, razem z dopasowaniem. Pozycja to nazwa
/// i słowa kluczowe.
#[must_use]
pub fn rank<'a>(
    query: &Query,
    items: impl Iterator<Item = (&'a str, &'a str)>,
) -> Vec<(usize, Match)> {
    let mut found: Vec<(usize, Match)> = items
        .enumerate()
        .filter_map(|(index, (name, keywords))| Some((index, query.find(name, keywords)?)))
        .collect();
    found.sort_by_key(|(index, m)| (m.fit, m.cost, *index));
    found
}

#[cfg(test)]
#[path = "palette_search_tests.rs"]
mod tests;
