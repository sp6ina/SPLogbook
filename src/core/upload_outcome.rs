// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Wynik wysłania jednego QSO i decyzja kolejki (`v1.6.0` #4, `4B`).
//!
//! Czyste reguły, bez sieci, bazy i zegara. Wynik nieznany nie jest porażką: serwis mógł już
//! zapisać QSO, więc sam powtarza się tylko tam, gdzie serwis rozpoznaje duplikaty.

use crate::core::upload_plan::UploadTarget;

/// Powody, które podaje program, nie serwis. Okno zamienia je na zdanie w języku operatora.
pub const REASON_INTERRUPTED: &str = "@interrupted";
pub const REASON_OLD_QUEUE: &str = "@old_queue";
pub const REASON_RESTORED: &str = "@restored";
pub const REASON_HTTPS: &str = "@https";
pub const REASON_FILE: &str = "@file";
pub const REASON_JOURNAL: &str = "@journal";
/// QSO LoTW zrobione innym znakiem niż znak dziennika: po nim oba znaki i odpowiedź TQSL.
const REASON_OTHER_CALL: &str = "@other_call ";

/// Powód odmowy TQSL dla paczki zrobionej znakiem `own` w dzienniku znaku `journal`.
#[must_use]
pub fn other_call_reason(own: &str, journal: &str, answer: &str) -> String {
    format!("{REASON_OTHER_CALL}{own} {journal} {answer}")
}

/// Rozkłada [`other_call_reason`] na znak QSO, znak dziennika i odpowiedź TQSL.
#[must_use]
pub fn read_other_call(reason: &str) -> Option<(&str, &str, &str)> {
    let (own, rest) = reason.strip_prefix(REASON_OTHER_CALL)?.split_once(' ')?;
    let (journal, answer) = rest.split_once(' ')?;
    Some((own, journal, answer))
}

/// Czy serwis zastępuje swój wpis nową treścią QSO. W pozostałych zmianę po wysłaniu trzeba
/// poprawić ręcznie, więc program tylko o niej mówi.
#[must_use]
pub const fn replaces_records(target: UploadTarget) -> bool {
    matches!(target, UploadTarget::ClubLog | UploadTarget::Qrz)
}

/// Czy nadpisanie wpisu w serwisie wymaga osobnego polecenia dla każdego QSO (`OPTION=REPLACE`).
#[must_use]
pub const fn replaces_one_by_one(target: UploadTarget) -> bool {
    matches!(target, UploadTarget::Qrz)
}

/// Co stało się z jednym QSO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    /// Serwis potwierdził zapis.
    Accepted,
    /// Serwis miał już to QSO.
    AlreadyThere,
    /// Serwis nie przyjmie tego QSO; ponowienie bez poprawki nic nie zmieni.
    Rejected(String),
    /// Serwis odmawia całemu kontu (401, 403, blokada): żadnych następnych żądań.
    Suspend(String),
    /// Za wcześnie: serwis nie przyjął żądania; `retry_after` w sekundach, jeżeli je podał.
    TooEarly {
        reason: String,
        retry_after: Option<u64>,
    },
    /// Żądanie nie wyszło z programu (brak nazwy, brak połączenia).
    NotSent(String),
    /// Paczka przyjęta częściowo, bez wskazania które QSO.
    Mixed(String),
    /// Nie wiadomo, czy serwis zapisał QSO.
    Unknown(String),
}

impl SendOutcome {
    /// QSO jest w serwisie.
    #[must_use]
    pub const fn is_there(&self) -> bool {
        matches!(self, Self::Accepted | Self::AlreadyThere)
    }

    /// Powód słowami serwisu albo programu.
    #[must_use]
    pub fn reason(&self) -> &str {
        match self {
            Self::Accepted | Self::AlreadyThere => "",
            Self::Rejected(reason)
            | Self::Suspend(reason)
            | Self::NotSent(reason)
            | Self::Mixed(reason)
            | Self::Unknown(reason)
            | Self::TooEarly { reason, .. } => reason,
        }
    }
}

/// Czy serwis rozpoznaje duplikaty, więc wynik nieznany wolno powtórzyć. Źródła i poziom
/// pewności: `docs/CLOUD_SERVICES_CONTRACT.md`.
#[must_use]
pub const fn detects_duplicates(target: UploadTarget) -> bool {
    match target {
        UploadTarget::Lotw | UploadTarget::Eqsl | UploadTarget::ClubLog | UploadTarget::Qrz => true,
        UploadTarget::HamQth | UploadTarget::Cloudlog | UploadTarget::HrdLog => false,
    }
}

/// Czy paczkę o wyniku mieszanym wolno wysłać jeszcze raz w mniejszych częściach. Wavelog, jedyny
/// cel tego rodzaju z paczkami, rozpoznaje swoje QSO; Cloudlog dostaje zawsze po jednym.
const fn splits_batches(target: UploadTarget) -> bool {
    detects_duplicates(target) || matches!(target, UploadTarget::Cloudlog)
}

/// Ile razy z rzędu kolejka sama powtarza wynik nieznany; potem decyduje operator.
pub const MAX_UNKNOWN_REPEATS: u32 = 5;

const FIRST_DELAY_SECS: u64 = 30;
const LONGEST_DELAY_SECS: u64 = 3600;
/// Najdłuższe czekanie, o jakie może poprosić serwis (doba).
const LONGEST_RETRY_AFTER_SECS: u64 = 86_400;

/// Odstęp przed próbą numer `attempts + 1`: 30 s, 1 min, 2 min … najwyżej godzina.
#[must_use]
pub fn delay_after(attempts: u32) -> u64 {
    FIRST_DELAY_SECS
        .saturating_mul(1 << attempts.saturating_sub(1).min(20))
        .min(LONGEST_DELAY_SECS)
}

/// Co kolejka robi z pozycją po próbie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// QSO jest w serwisie: pozycja znika.
    Done,
    /// Następna próba nie wcześniej niż `at`; `batch` ogranicza wielkość następnej paczki.
    Retry { at: u64, batch: Option<usize> },
    /// Bez zmiany: czeka, aż operator wznowi serwis.
    Hold,
    /// Decyzja operatora: serwis odrzucił QSO.
    Rejected,
    /// Decyzja operatora: nie wiadomo, czy QSO doszło.
    Unknown,
}

/// Decyzja dla jednego QSO po próbie numer `attempts` (od 1) wysłanej w paczce `batch` QSO.
#[must_use]
pub fn decide(
    target: UploadTarget,
    outcome: &SendOutcome,
    attempts: u32,
    batch: usize,
    now: u64,
) -> Decision {
    let later = |batch| Decision::Retry {
        at: now.saturating_add(delay_after(attempts)),
        batch,
    };
    match outcome {
        SendOutcome::Accepted | SendOutcome::AlreadyThere => Decision::Done,
        SendOutcome::Rejected(_) => Decision::Rejected,
        SendOutcome::Suspend(_) => Decision::Hold,
        SendOutcome::NotSent(_) => later(None),
        SendOutcome::TooEarly { retry_after, .. } => Decision::Retry {
            at: now.saturating_add(
                retry_after
                    .unwrap_or_else(|| delay_after(attempts))
                    .clamp(1, LONGEST_RETRY_AFTER_SECS),
            ),
            batch: None,
        },
        // Połowa paczki, aż zostanie jedno QSO: wtedy odpowiedź dotyczy dokładnie jego.
        SendOutcome::Mixed(_) if splits_batches(target) && batch > 1 => Decision::Retry {
            at: now,
            batch: Some(batch.div_ceil(2)),
        },
        SendOutcome::Unknown(_) if detects_duplicates(target) && attempts < MAX_UNKNOWN_REPEATS => {
            later(None)
        }
        SendOutcome::Mixed(_) | SendOutcome::Unknown(_) => Decision::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UploadTarget::{Cloudlog, ClubLog, Eqsl, HamQth, HrdLog, Lotw, Qrz};

    const ALL: [UploadTarget; 7] = [Lotw, Eqsl, ClubLog, Qrz, HamQth, Cloudlog, HrdLog];

    #[test]
    fn v160_4b_unknown_result_is_repeated_only_where_duplicates_are_recognised() {
        let unknown = SendOutcome::Unknown("timeout".into());
        for target in ALL {
            let first = decide(target, &unknown, 1, 1, 1000);
            if detects_duplicates(target) {
                assert_eq!(
                    first,
                    Decision::Retry {
                        at: 1030,
                        batch: None
                    },
                    "{target:?}"
                );
                assert_eq!(
                    decide(target, &unknown, MAX_UNKNOWN_REPEATS, 1, 1000),
                    Decision::Unknown
                );
            } else {
                assert_eq!(first, Decision::Unknown, "{target:?}");
            }
        }
    }

    #[test]
    fn v160_4b_refusals_are_never_repeated_by_the_queue() {
        for target in ALL {
            for attempts in 1..10 {
                let rejected = SendOutcome::Rejected("bad band".into());
                assert_eq!(
                    decide(target, &rejected, attempts, 1, 5),
                    Decision::Rejected
                );
                let suspended = SendOutcome::Suspend("HTTP 403".into());
                assert_eq!(decide(target, &suspended, attempts, 1, 5), Decision::Hold);
            }
        }
    }

    #[test]
    fn v160_4b_unsent_and_too_early_requests_are_repeated_for_every_service() {
        for target in ALL {
            let offline = SendOutcome::NotSent("dns".into());
            assert_eq!(
                decide(target, &offline, 3, 1, 100),
                Decision::Retry {
                    at: 220,
                    batch: None
                }
            );
            for (retry_after, at) in [
                (Some(90), 190),
                (Some(0), 101),
                (Some(u64::MAX), 86_500),
                (None, 130),
            ] {
                let early = SendOutcome::TooEarly {
                    reason: "HTTP 429".into(),
                    retry_after,
                };
                assert_eq!(
                    decide(target, &early, 1, 1, 100),
                    Decision::Retry { at, batch: None },
                    "{retry_after:?}"
                );
            }
        }
    }

    #[test]
    fn v160_4b_a_mixed_batch_is_halved_until_one_qso_is_left() {
        let mixed = SendOutcome::Mixed("3 of 4".into());
        let mut batch = 500;
        let mut steps = 0;
        while let Decision::Retry {
            at: 7,
            batch: Some(next),
        } = decide(Lotw, &mixed, 1, batch, 7)
        {
            assert!(next < batch);
            batch = next;
            steps += 1;
        }
        assert_eq!((batch, steps), (1, 9));
        assert_eq!(decide(Lotw, &mixed, 1, 1, 7), Decision::Unknown);
        assert_eq!(decide(HamQth, &mixed, 1, 8, 7), Decision::Unknown);
        let halved = Decision::Retry {
            at: 7,
            batch: Some(25),
        };
        assert_eq!(decide(Cloudlog, &mixed, 1, 50, 7), halved);
        assert_eq!(decide(Cloudlog, &mixed, 1, 1, 7), Decision::Unknown);
    }

    #[test]
    fn v160_4b_delays_grow_to_one_hour() {
        let delays: Vec<u64> = (0..12).map(delay_after).collect();
        assert_eq!(delays[..5], [30, 30, 60, 120, 240]);
        assert_eq!(delays[11], 3600);
        assert_eq!(delay_after(u32::MAX), 3600);
    }
}
