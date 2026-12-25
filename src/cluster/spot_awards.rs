// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Referencje aktywacji (POTA, SOTA, WWFF) jednego spotu: ta sama stacja bywa w kilku
//! programach naraz, a każdy serwis zgłasza ją osobno.

use super::aggregator::DEDUP_WINDOW_SECS;
use super::award_spots::AwardProgram;
use super::telnet::DxSpot;
use crate::core::awards::normalize_wwff_ref;

/// Program i referencja aktywowanego parku, szczytu albo obszaru.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotAward {
    pub program: AwardProgram,
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tag {
    award: SpotAward,
    /// Kiedy serwis ostatnio zgłosił tę referencję.
    seen: i64,
}

/// Referencje zgłoszone przez serwisy programów, od najświeższej w każdym programie.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpotAwards(Vec<Tag>);

impl SpotAwards {
    /// Najwięcej referencji jednego programu (stacja na granicy kilku parków).
    pub const MAX_PER_PROGRAM: usize = 4;

    #[must_use]
    pub fn one(program: AwardProgram, reference: &str, seen: i64) -> Self {
        Self(vec![Tag {
            award: SpotAward {
                program,
                reference: reference.to_string(),
            },
            seen,
        }])
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &SpotAward> {
        self.0.iter().map(|tag| &tag.award)
    }

    /// Dokłada referencje innego zgłoszenia tej samej stacji; wynik nie zależy od kolejności
    /// scalania. W obrębie programu referencja niezgłaszana od [`DEDUP_WINDOW_SECS`] ustępuje
    /// nowszej: stacja przeniosła się do innego parku.
    pub fn merge(&mut self, other: Self) {
        for tag in other.0 {
            match self.0.iter_mut().find(|known| known.award == tag.award) {
                Some(known) => known.seen = known.seen.max(tag.seen),
                None => self.0.push(tag),
            }
        }
        self.0.sort_by(|a, b| {
            let order = a.award.program.cmp(&b.award.program);
            order
                .then(b.seen.cmp(&a.seen))
                .then_with(|| a.award.reference.cmp(&b.award.reference))
        });
        let mut newest: Option<(AwardProgram, i64)> = None;
        let mut kept = 0;
        self.0.retain(|tag| {
            let newest_seen = match newest {
                Some((program, seen)) if program == tag.award.program => seen,
                _ => {
                    newest = Some((tag.award.program, tag.seen));
                    kept = 0;
                    tag.seen
                }
            };
            kept += 1;
            kept <= Self::MAX_PER_PROGRAM && newest_seen - tag.seen <= DEDUP_WINDOW_SECS
        });
    }
}

/// Referencje stacji ze spotu (F-08): z serwisów programów, a dla programu, którego serwis jej
/// nie zgłosił, z komentarza.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpotRefs(Vec<SpotAward>);

impl SpotRefs {
    #[must_use]
    pub fn of(spot: &DxSpot) -> Self {
        let mut found = CommentRefs::read(&spot.comment);
        let mut refs = Vec::new();
        for program in AwardProgram::ALL {
            let tagged = spot.awards.iter().filter(|a| a.program == program);
            let before = refs.len();
            refs.extend(tagged.cloned());
            if refs.len() == before
                && let Some(reference) = found.take(program)
            {
                refs.push(SpotAward { program, reference });
            }
        }
        Self(refs)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &SpotAward> {
        self.0.iter()
    }

    /// Najświeższa referencja programu.
    #[must_use]
    pub fn first(&self, program: AwardProgram) -> Option<&str> {
        let mut of_program = self.0.iter().filter(|a| a.program == program);
        of_program.next().map(|a| a.reference.as_str())
    }
}

/// Referencje rozpoznane w komentarzu; w każdym programie ostatnia.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommentRefs {
    pub pota: Option<String>,
    pub sota: Option<String>,
    pub wwff: Option<String>,
}

impl CommentRefs {
    /// Wyodrębnia referencje POTA (np. `SP-0123`), SOTA (np. `SP/BZ-001`) i WWFF (np.
    /// `SPFF-0001`).
    #[must_use]
    pub fn read(comment: &str) -> Self {
        let mut refs = Self::default();
        if !comment.contains('-') {
            return refs;
        }
        let upper = comment.to_uppercase();
        for word in upper.split_whitespace() {
            let clean = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '/');
            if let Some(reference) = normalize_wwff_ref(clean) {
                refs.wwff = Some(reference);
                continue;
            }
            // POTA: [1-2 litery]-[3-5 cyfr], bez nazw radiostacji (np. IC-7300, FT-891).
            if let Some((prefix, number)) = clean.split_once('-')
                && (1..=2).contains(&prefix.len())
                && prefix.chars().all(|c| c.is_ascii_alphabetic())
                && !matches!(prefix, "IC" | "FT" | "TS" | "KX" | "TM")
                && (3..=5).contains(&number.len())
                && number.chars().all(|c| c.is_ascii_digit())
            {
                refs.pota = Some(clean.to_string());
            }
            // SOTA: [1-3 znaki]/[2 znaki]-[3-4 cyfry]
            let parts: Vec<&str> = clean.split('/').collect();
            if let [_, summit] = parts.as_slice()
                && let Some((region, number)) = summit.split_once('-')
                && region.len() == 2
                && number.len() >= 3
                && number.chars().all(|c| c.is_ascii_digit())
            {
                refs.sota = Some(clean.to_string());
            }
        }
        refs
    }

    fn take(&mut self, program: AwardProgram) -> Option<String> {
        match program {
            AwardProgram::Pota => self.pota.take(),
            AwardProgram::Sota => self.sota.take(),
            AwardProgram::Wwff => self.wwff.take(),
        }
    }
}

#[cfg(test)]
#[path = "spot_awards_tests.rs"]
mod tests;
