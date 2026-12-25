// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Lista stacji słyszanych przez WSJT-X / JTDX (`v1.6.0` #4, `4A`): jeden wiersz na stację na
//! instancję i pasmo, z tym, co stacja właśnie robi. Czysta logika, czas podaje wywołujący.

use super::wsjtx::WsjtxDecode;

/// Najwięcej stacji na liście; najdawniej słyszane odpadają pierwsze.
pub const MAX_CALLERS: usize = 1_000;

const DAY_SECS: i64 = 24 * 60 * 60;

/// Co stacja robi, według ostatniego komunikatu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doing {
    /// Woła CQ albo QRZ; `to` to adresat kierunkowego CQ (`DX`, `NA`, `JA`), jeśli jest.
    Cq { to: Option<String> },
    /// Nadaje do operatora.
    CallsMe,
    /// W łączności z inną stacją.
    InQso { with: String },
    /// Kończy łączność z inną stacją (`RR73`, `RRR`, `73`): za chwilę może być wolna.
    Finishing { with: String },
}

/// Znak bez nawiasów skrótu; `None` dla `<...>` i słów, które nie są znakiem.
fn plain_call(word: &str) -> Option<&str> {
    let call = word.trim_matches(['<', '>']);
    let letters = call.bytes().any(|b| b.is_ascii_alphabetic());
    let digits = call.bytes().any(|b| b.is_ascii_digit());
    let valid = (3..=20).contains(&call.len())
        && call.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'/')
        && letters
        && digits;
    valid.then_some(call)
}

/// Najdłuższa część znaku między `/`: `SP6INA/P` i `DL/SP6INA` to dalej `SP6INA`.
fn home(call: &str) -> &str {
    call.split('/')
        .max_by_key(|part| part.len())
        .unwrap_or(call)
}

/// Ten sam operator, także z dodatkiem albo prefiksem kraju.
pub fn same_station(a: &str, b: &str) -> bool {
    let (a, b) = (home(a.trim()), home(b.trim()));
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// Kto nadał komunikat i co robi. `None`, gdy komunikat nie ma znaku nadawcy.
pub fn read_message(message: &str, own_call: &str) -> Option<(String, Doing)> {
    let words: Vec<&str> = message.split_whitespace().collect();
    let first = *words.first()?;
    if ["CQ", "QRZ", "CQDX"].contains(&first) {
        let at = words
            .iter()
            .skip(1)
            .position(|word| plain_call(word).is_some())?
            + 1;
        // Znaki kierunkowe jak `CQ 3A` nie istnieją; to, co stoi przed znakiem, jest adresatem.
        let to = match (first, at) {
            ("CQDX", _) => Some("DX".to_string()),
            ("CQ", 2..) => Some(words[1].to_ascii_uppercase()),
            _ => None,
        };
        let call = plain_call(words[at])?.to_ascii_uppercase();
        return Some((call, Doing::Cq { to }));
    }
    let sender = plain_call(words.get(1)?)?.to_ascii_uppercase();
    let to = first.trim_matches(['<', '>']).to_ascii_uppercase();
    let doing = if same_station(&to, own_call) {
        Doing::CallsMe
    } else if matches!(words.get(2), Some(&("RR73" | "RRR" | "73"))) {
        Doing::Finishing { with: to }
    } else if plain_call(first).is_some() || first == "<...>" {
        Doing::InQso { with: to }
    } else {
        return None;
    };
    Some((sender, doing))
}

/// Do kogo jest kierunkowe CQ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Do wszystkich albo także do operatora.
    ForMe,
    /// Wprost do kogoś innego.
    NotForMe,
    /// Słowo nie jest kierunkiem (`TEST`, `POTA`, `050`) albo nie wiadomo, kogo dotyczy.
    Unknown,
}

/// Położenie operatora i stacji, od którego zależy kierunkowe CQ.
#[derive(Debug, Clone, Copy)]
pub struct DirectionFacts<'a> {
    pub own_dxcc: Option<u32>,
    pub own_continent: Option<&'a str>,
    pub sender_continent: Option<&'a str>,
}

const UNITED_STATES: u32 = 291;

/// Słowa po `CQ`, które opisują pracę albo zawody, a nie miejsce adresata.
const ACTIVITIES: &[&str] = &[
    "TEST", "FD", "RU", "WW", "POTA", "SOTA", "WWFF", "IOTA", "BOTA", "LOTA", "QRP", "HOT", "YOTA",
    "UP", "SES", "FOX", "RTTY",
];

/// Czy CQ skierowane do `to` dotyczy operatora. `dxcc_of` podaje kraj prefiksu.
pub fn direction(
    to: Option<&str>,
    facts: &DirectionFacts<'_>,
    dxcc_of: impl Fn(&str) -> Option<u32>,
) -> Direction {
    let Some(to) = to else {
        return Direction::ForMe;
    };
    let known = |mine: bool| {
        if mine {
            Direction::ForMe
        } else {
            Direction::NotForMe
        }
    };
    match to {
        "DX" => match (facts.own_continent, facts.sender_continent) {
            (Some(own), Some(sender)) => known(!own.eq_ignore_ascii_case(sender)),
            _ => Direction::Unknown,
        },
        "AF" | "AN" | "AS" | "EU" | "NA" | "OC" | "SA" => {
            facts.own_continent.map_or(Direction::Unknown, |own| {
                known(own.eq_ignore_ascii_case(to))
            })
        }
        _ if ACTIVITIES.contains(&to) || to.bytes().any(|b| !b.is_ascii_alphabetic()) => {
            Direction::Unknown
        }
        // Dwie litery w USA to zwykle stan (`CQ TX`), którego nie znamy.
        _ if to.len() > 2 || facts.own_dxcc == Some(UNITED_STATES) => Direction::Unknown,
        _ => match (dxcc_of(to), facts.own_dxcc) {
            (Some(country), Some(own)) => known(country == own),
            _ => Direction::Unknown,
        },
    }
}

/// Chwila dekodu z jego czasu dnia (UTC): ostatnia taka przed `now`. Zegary mogą się różnić
/// o kilka minut, więc czas odrobinę w przyszłości to `now`.
pub fn decode_moment(time_ms: u32, now: i64) -> i64 {
    const AHEAD: i64 = 5 * 60;
    let second = i64::from(time_ms / 1000);
    if second >= DAY_SECS {
        return now;
    }
    let age = (now.rem_euclid(DAY_SECS) - second).rem_euclid(DAY_SECS);
    if age >= DAY_SECS - AHEAD {
        now
    } else {
        now - age
    }
}

/// Stacja na liście. `T` to dane dopisane przez program (ocena, kraj, odległość).
#[derive(Debug, Clone)]
pub struct Caller<T> {
    /// Stały numer wiersza: kliknięcie nigdy nie zależy od miejsca na liście.
    pub number: u64,
    /// Instancja programu.
    pub client: String,
    pub band: String,
    pub mode: String,
    pub call: String,
    pub doing: Doing,
    /// Ostatni dekod tej stacji.
    pub last: WsjtxDecode,
    /// Ostatnie CQ albo QRZ i jego chwila: tylko na nie można odpowiedzieć.
    pub last_cq: Option<(WsjtxDecode, i64)>,
    pub best_snr: i32,
    pub first_at: i64,
    pub last_at: i64,
    /// Lokator naprawdę odebrany w komunikacie.
    pub grid: Option<String>,
    pub info: T,
}

/// Skutek dopisania dekodu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Added {
    /// Miejsce wiersza w [`CallerList::rows`].
    pub index: usize,
    /// Stacji nie było na liście.
    pub new: bool,
    /// Lokator pojawił się albo zmienił.
    pub new_grid: bool,
}

#[derive(Debug, Clone)]
pub struct CallerList<T> {
    rows: Vec<Caller<T>>,
    next_number: u64,
    version: u64,
}

impl<T> Default for CallerList<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            next_number: 0,
            version: 0,
        }
    }
}

impl<T: Default> CallerList<T> {
    pub fn rows(&self) -> &[Caller<T>] {
        &self.rows
    }

    pub fn rows_mut(&mut self) -> &mut [Caller<T>] {
        self.version += 1;
        &mut self.rows
    }

    /// Rośnie z każdą zmianą listy.
    pub const fn version(&self) -> u64 {
        self.version
    }

    pub fn find(&self, number: u64) -> Option<&Caller<T>> {
        self.rows.iter().find(|row| row.number == number)
    }

    /// Dopisuje dekod z chwili `at`. `None`, gdy nie wiadomo, kto nadawał, albo to własny znak.
    pub fn add(
        &mut self,
        decode: &WsjtxDecode,
        band: &str,
        mode: &str,
        own_call: &str,
        at: i64,
    ) -> Option<Added> {
        let (call, doing) = read_message(&decode.message, own_call)?;
        if same_station(&call, own_call) {
            return None;
        }
        self.version += 1;
        let grid = decode.grid().map(str::to_ascii_uppercase);
        // Tylko CQ, na które program potrafi odpowiedzieć tej stacji.
        let is_cq = matches!(doing, Doing::Cq { .. })
            && decode
                .cq_caller()
                .is_some_and(|caller| caller.eq_ignore_ascii_case(&call));
        let same = |row: &Caller<T>| {
            row.call == call && row.client == decode.id && row.band.eq_ignore_ascii_case(band)
        };
        if let Some(index) = self.rows.iter().position(same) {
            let row = &mut self.rows[index];
            row.first_at = row.first_at.min(at);
            row.best_snr = row.best_snr.max(decode.snr);
            let new_grid = grid.is_some() && (row.grid.is_none() || at >= row.last_at) && {
                let changed = row.grid != grid;
                row.grid = grid;
                changed
            };
            if is_cq && row.last_cq.as_ref().is_none_or(|(_, known)| at >= *known) {
                row.last_cq = Some((decode.clone(), at));
            }
            // Powtórzony starszy dekod niczego nie cofa.
            if at >= row.last_at {
                (row.doing, row.last_at) = (doing, at);
                row.mode = mode.to_string();
                row.last = decode.clone();
            }
            return Some(Added {
                index,
                new: false,
                new_grid,
            });
        }
        if self.rows.len() >= MAX_CALLERS {
            let oldest = self
                .rows
                .iter()
                .enumerate()
                .min_by_key(|(_, row)| row.last_at);
            if let Some(index) = oldest.map(|(index, _)| index) {
                self.rows.swap_remove(index);
            }
        }
        self.next_number += 1;
        self.rows.push(Caller {
            number: self.next_number,
            client: decode.id.clone(),
            band: band.to_string(),
            mode: mode.to_string(),
            call,
            doing,
            last: decode.clone(),
            last_cq: is_cq.then(|| (decode.clone(), at)),
            best_snr: decode.snr,
            first_at: at,
            last_at: at,
            grid,
            info: T::default(),
        });
        let index = self.rows.len() - 1;
        Some(Added {
            index,
            new: true,
            new_grid: self.rows[index].grid.is_some(),
        })
    }

    /// Usuwa stacje, które ucichły dawniej niż `max_age` sekund temu.
    pub fn prune(&mut self, now: i64, max_age: i64) {
        self.retain(|row| now - row.last_at <= max_age);
    }

    pub fn retain(&mut self, keep: impl Fn(&Caller<T>) -> bool) {
        let before = self.rows.len();
        self.rows.retain(keep);
        if self.rows.len() != before {
            self.version += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(message: &str, snr: i32) -> WsjtxDecode {
        WsjtxDecode {
            id: "WSJT-X".to_string(),
            is_new: true,
            time_ms: 0,
            snr,
            delta_time: 0.0,
            delta_freq: 1500,
            mode: "~".to_string(),
            message: message.to_string(),
            low_confidence: false,
            off_air: false,
        }
    }

    fn add(list: &mut CallerList<()>, message: &str, at: i64) -> Option<Added> {
        list.add(&decode(message, -10), "20m", "FT8", "SP6INA", at)
    }

    #[test]
    fn a_message_says_who_is_calling_and_what_they_do() {
        let read = |message| read_message(message, "SP6INA");
        let cq = |to: Option<&str>| Doing::Cq {
            to: to.map(str::to_string),
        };
        let with = |call: &str| call.to_string();
        for (message, expected) in [
            ("CQ K1ABC FN42", Some(("K1ABC", cq(None)))),
            ("CQ DX K1ABC FN42", Some(("K1ABC", cq(Some("DX"))))),
            (
                "CQ POTA <K1ABC/P> FN42",
                Some(("K1ABC/P", cq(Some("POTA")))),
            ),
            ("CQDX K1ABC", Some(("K1ABC", cq(Some("DX"))))),
            ("QRZ K1ABC", Some(("K1ABC", cq(None)))),
            ("SP6INA K1ABC -05", Some(("K1ABC", Doing::CallsMe))),
            ("<SP6INA/P> K1ABC FN42", Some(("K1ABC", Doing::CallsMe))),
            (
                "SP9XYZ K1ABC R-05",
                Some((
                    "K1ABC",
                    Doing::InQso {
                        with: with("SP9XYZ"),
                    },
                )),
            ),
            (
                "<...> K1ABC -05",
                Some(("K1ABC", Doing::InQso { with: with("...") })),
            ),
            (
                "SP9XYZ K1ABC RR73",
                Some((
                    "K1ABC",
                    Doing::Finishing {
                        with: with("SP9XYZ"),
                    },
                )),
            ),
            ("SP9XYZ <...> -05", None),
            ("TNX BOB 73 GL", None),
            ("CQ", None),
            ("", None),
        ] {
            let expected = expected.map(|(call, doing)| (call.to_string(), doing));
            assert_eq!(read(message), expected, "{message}");
        }
        assert_eq!(
            read_message("SP6INA K1ABC -05", "").unwrap().1,
            Doing::InQso {
                with: "SP6INA".to_string()
            }
        );
    }

    #[test]
    fn a_directed_cq_is_compared_with_the_operators_place() {
        let poland = DirectionFacts {
            own_dxcc: Some(269),
            own_continent: Some("EU"),
            sender_continent: Some("NA"),
        };
        let dxcc = |prefix: &str| match prefix {
            "JA" => Some(339),
            "SP" => Some(269),
            _ => None,
        };
        let of = |to, facts: &DirectionFacts<'_>| direction(to, facts, dxcc);
        for (to, expected) in [
            (None, Direction::ForMe),
            (Some("DX"), Direction::ForMe),
            (Some("EU"), Direction::ForMe),
            (Some("NA"), Direction::NotForMe),
            (Some("JA"), Direction::NotForMe),
            (Some("SP"), Direction::ForMe),
            (Some("TEST"), Direction::Unknown),
            (Some("050"), Direction::Unknown),
            (Some("ZZ"), Direction::Unknown),
        ] {
            assert_eq!(of(to, &poland), expected, "{to:?}");
        }
        let near = DirectionFacts {
            sender_continent: Some("EU"),
            ..poland
        };
        assert_eq!(of(Some("DX"), &near), Direction::NotForMe);
        let unknown = DirectionFacts {
            own_continent: None,
            own_dxcc: None,
            ..poland
        };
        assert_eq!(of(Some("DX"), &unknown), Direction::Unknown);
        assert_eq!(of(Some("JA"), &unknown), Direction::Unknown);
        let states = DirectionFacts {
            own_dxcc: Some(UNITED_STATES),
            ..poland
        };
        assert_eq!(of(Some("JA"), &states), Direction::Unknown, "a state?");
    }

    #[test]
    fn one_row_per_station_program_and_band() {
        let mut list = CallerList::<()>::default();
        assert!(add(&mut list, "CQ K1ABC FN42", 100).unwrap().new);
        let mut louder = decode("SP9XYZ K1ABC -05", 3);
        let added = list.add(&louder, "20M", "FT8", "SP6INA", 130).unwrap();
        assert!(!added.new && !added.new_grid);
        let row = &list.rows()[0];
        assert_eq!((row.best_snr, row.last.snr), (3, 3));
        assert_eq!((row.first_at, row.last_at), (100, 130));
        assert_eq!(row.grid.as_deref(), Some("FN42"), "the locator stays");
        assert_eq!(row.last_cq.as_ref().unwrap().1, 100);

        list.add(&louder, "40m", "FT8", "SP6INA", 130).unwrap();
        louder.id = "JTDX".to_string();
        list.add(&louder, "20m", "FT8", "SP6INA", 130).unwrap();
        assert_eq!(list.rows().len(), 3);
        assert!(add(&mut list, "CQ SP6INA JO81", 131).is_none(), "own call");
        assert!(add(&mut list, "TNX BOB 73", 131).is_none());
    }

    #[test]
    fn an_older_replayed_decode_changes_only_the_past() {
        let mut list = CallerList::<()>::default();
        add(&mut list, "SP9XYZ K1ABC RR73", 200);
        let added = add(&mut list, "CQ K1ABC FN42", 100).unwrap();
        let row = &list.rows()[added.index];
        assert!(matches!(row.doing, Doing::Finishing { .. }));
        assert_eq!((row.first_at, row.last_at), (100, 200));
        assert_eq!(row.grid.as_deref(), Some("FN42"));
        assert_eq!(row.last_cq.as_ref().unwrap().1, 100);
    }

    #[test]
    fn the_longest_silent_station_leaves_first() {
        let mut list = CallerList::<()>::default();
        let limit = i64::try_from(MAX_CALLERS).unwrap();
        for n in 0..limit + 5 {
            add(&mut list, &format!("CQ K{}A{} FN42", n % 10, n), 1_000 + n);
        }
        // Znaki z cyframi na końcu są poprawne dla programu; liczy się ich liczba.
        assert_eq!(list.rows().len(), MAX_CALLERS);
        assert_eq!(list.rows().iter().map(|r| r.last_at).min(), Some(1_005));
        let version = list.version();
        list.prune(1_000 + limit + 4, 9);
        assert_eq!(list.rows().len(), 10);
        assert!(list.version() > version);
    }

    #[test]
    fn a_decode_time_is_the_last_such_moment() {
        let midnight = 20_000 * DAY_SECS;
        assert_eq!(
            decode_moment(43_200_000, midnight + 43_215),
            midnight + 43_200
        );
        assert_eq!(decode_moment(86_385_000, midnight + 10), midnight - 15);
        assert_eq!(
            decode_moment(20_000, midnight + 10),
            midnight + 10,
            "clock ahead"
        );
        assert_eq!(decode_moment(u32::MAX, midnight), midnight, "nonsense");
    }
}
