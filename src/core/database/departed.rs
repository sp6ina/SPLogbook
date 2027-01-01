// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Czego w dzienniku nie ma, bo operator to usunął albo zmienił (`v1.6.0` 7B, `D-07-HIGH-01`).
//!
//! Historia zmian mówi, że QSO tu było. Bywa przycięta, a duże usunięcie nie zapisuje wersji, więc
//! o części QSO wiadomo tylko tyle, że mogły tu być.

use super::LogDatabase;
use crate::core::qso::{QsoIdentity, QsoRecord, utc_epoch_seconds};
use crate::core::qso_change::from_snapshot;
use rusqlite::{OptionalExtension, Result, params};
use std::collections::{HashMap, HashSet};

/// Dlaczego QSO nie ma w dzienniku.
#[derive(Debug, Clone, PartialEq)]
pub enum Departed {
    Deleted {
        before: Box<QsoRecord>,
    },
    /// QSO jest, ale z innym znakiem, pasmem, emisją, czasem albo częstotliwością.
    Changed {
        before: Box<QsoRecord>,
        now: Box<QsoRecord>,
    },
    /// Historia nie sięga tak daleko.
    Unknown,
}

/// Zegary stacji się różnią, a czas QSO bywa wpisany z błędem. QSO zapisane tuż po chwili, od
/// której historia wie wszystko, też mogło tu być, więc idzie do decyzji operatora.
const CLOCK_DOUBT: i64 = 24 * 60 * 60;

impl LogDatabase {
    /// `id` QSO o podanej tożsamości.
    pub fn id_of_identity(&self, journal_id: &str, identity: &QsoIdentity) -> Result<Option<i64>> {
        let Some(key) = identity.canonical_key() else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM qso_records WHERE journal_id = ?1 AND identity_key = ?2 LIMIT 1",
        )?;
        stmt.query_row(params![journal_id, key], |row| row.get(0))
            .optional()
    }

    /// Te z `missing`, które kiedyś były w dzienniku albo mogły być. Czego tu nie ma w wyniku,
    /// tego dziennik nigdy nie miał albo ma to teraz.
    pub fn departed(
        &self,
        journal_id: &str,
        missing: &HashSet<QsoIdentity>,
    ) -> Result<HashMap<QsoIdentity, Departed>> {
        let mut found = HashMap::new();
        if missing.is_empty() {
            return Ok(found);
        }
        let mut last: HashMap<QsoIdentity, (i64, Box<QsoRecord>)> = HashMap::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT qso_id, before_json FROM qso_history \
             WHERE journal_id = ?1 AND op IN ('U', 'D') AND before_json IS NOT NULL ORDER BY seq",
        )?;
        let mut rows = stmt.query(params![journal_id])?;
        while let Some(row) = rows.next()? {
            let json: String = row.get(1)?;
            let Ok(before) = from_snapshot(&json) else {
                continue;
            };
            let identity = before.identity();
            if missing.contains(&identity) {
                last.insert(identity, (row.get(0)?, Box::new(before)));
            }
        }
        let ids: Vec<i64> = last.values().map(|(id, _)| *id).collect();
        let current = self.qsos_with_extras_by_ids(journal_id, &ids)?;
        let mut current: HashMap<i64, QsoRecord> = current
            .into_iter()
            .filter_map(|qso| Some((qso.id?, qso)))
            .collect();
        let since = self.history_reaches(journal_id)?;
        for identity in missing {
            let known = last.remove(identity);
            let before_history = since.is_some_and(|since| {
                utc_epoch_seconds(&identity.date, &identity.time)
                    .is_none_or(|at| at < since.saturating_add(CLOCK_DOUBT))
            });
            if (known.is_none() && !before_history)
                || self.id_of_identity(journal_id, identity)?.is_some()
            {
                continue;
            }
            let departed = match known {
                None => Departed::Unknown,
                Some((id, before)) => match current.remove(&id) {
                    Some(now) => Departed::Changed {
                        before,
                        now: Box::new(now),
                    },
                    None => Departed::Deleted { before },
                },
            };
            found.insert(identity.clone(), departed);
        }
        Ok(found)
    }

    /// Od kiedy historia mówi o dzienniku wszystko; `None`: od początku bazy. QSO nie da się
    /// usunąć, zanim zostało zrobione, więc dużo późniejsze niż ta chwila historia na pewno zna.
    fn history_reaches(&self, journal_id: &str) -> Result<Option<i64>> {
        let first = self
            .conn
            .query_row(
                "SELECT seq, op, qso_id, at_utc FROM qso_history ORDER BY seq LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;
        let start = match first {
            None => (self.last_qso_id()? > 0).then_some(i64::MAX),
            // Pierwszy wiersz historii dodaje pierwsze QSO bazy: nic nie jest przycięte ani
            // starsze od historii.
            Some((1, op, qso_id, _)) if (op == "I" || op == "B") && qso_id <= 1 => None,
            Some((.., at)) => Some(at),
        };
        let large_delete: Option<i64> = self.conn.query_row(
            "SELECT MAX(at_utc) FROM qso_history WHERE journal_id = ?1 AND op = 'B' \
             AND json_extract(after_json, '$.kind') = 'delete'",
            params![journal_id],
            |row| row.get(0),
        )?;
        Ok(start.max(large_delete))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn qso(call: &str, time: &str) -> QsoRecord {
        let mut qso = QsoRecord::new(call, "20m", "CW");
        qso.qso_date = "20261018".into();
        qso.time_on = time.into();
        qso
    }

    fn asked(qsos: &[&QsoRecord]) -> HashSet<QsoIdentity> {
        qsos.iter().map(|qso| qso.identity()).collect()
    }

    /// Usunięte, zmienione i nigdy niewidziane QSO to trzy różne odpowiedzi.
    #[test]
    fn v160_7b_history_tells_deleted_changed_and_never_seen_apart() {
        let db = LogDatabase::open_in_memory().unwrap();
        let (gone, old, stays) = (
            qso("SP1AAA", "1200"),
            qso("SP2BBB", "1201"),
            qso("SP3C", "1202"),
        );
        let id = db.insert_qso(&gone).unwrap();
        let changed = db.insert_qso(&old).unwrap();
        db.insert_qso(&stays).unwrap();
        db.delete_records("DEFAULT", &[id]).unwrap();
        let mut new = db.get_qso_by_id(changed).unwrap().unwrap();
        new.callsign = "SP2BBC".into();
        db.update_qso(changed, &new).unwrap();
        let never = qso("SP4DDD", "1203");

        let found = db
            .departed("DEFAULT", &asked(&[&gone, &old, &stays, &never]))
            .unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(matches!(
            &found[&gone.identity()],
            Departed::Deleted { before } if before.callsign == "SP1AAA"
        ));
        assert!(matches!(
            &found[&old.identity()],
            Departed::Changed { before, now }
                if before.callsign == "SP2BBB" && now.callsign == "SP2BBC"
        ));
        let elsewhere = db.departed("INNY", &asked(&[&gone, &old])).unwrap();
        assert_eq!(elsewhere, HashMap::new(), "another journal never had them");
    }

    /// QSO usunięte i zapisane od nowa jest w dzienniku, więc nie ma o co pytać.
    #[test]
    fn v160_7b_a_contact_logged_again_is_not_departed() {
        let db = LogDatabase::open_in_memory().unwrap();
        let qso = qso("SP1AAA", "1200");
        let id = db.insert_qso(&qso).unwrap();
        db.delete_records("DEFAULT", &[id]).unwrap();
        db.insert_qso(&qso).unwrap();
        assert_eq!(db.departed("DEFAULT", &asked(&[&qso])).unwrap().len(), 0);
    }

    /// Przycięta historia: o starszym QSO nie wiadomo, czy tu było, a późniejsze na pewno nie.
    #[test]
    fn v160_7b_a_pruned_history_does_not_pretend_to_know() {
        let db = LogDatabase::open_in_memory().unwrap();
        for n in 0..5 {
            let id = db.insert_qso(&qso(&format!("SP{n}AAA"), "1200")).unwrap();
            db.delete_records("DEFAULT", &[id]).unwrap();
        }
        let old = qso("SP0AAA", "1200");
        let mut future = qso("SP9ZZZ", "1200");
        future.qso_date = "20991231".into();
        let ask = asked(&[&old, &future]);
        let whole = db.departed("DEFAULT", &ask).unwrap();
        assert!(matches!(whole[&old.identity()], Departed::Deleted { .. }));
        assert_eq!(whole.len(), 1);
        db.prune_history(2, i64::from(i32::MAX), std::time::Duration::from_secs(5))
            .unwrap();
        let pruned = db.departed("DEFAULT", &ask).unwrap();
        assert_eq!(pruned.get(&old.identity()), Some(&Departed::Unknown));
        assert_eq!(pruned.len(), 1, "a later contact is certainly new");
    }

    /// Duże usunięcie nie zapisuje wersji, więc starsze QSO dziennika są do decyzji.
    #[test]
    fn v160_7b_a_large_deletion_leaves_a_question() {
        let db = LogDatabase::open_in_memory().unwrap();
        let many: Vec<QsoRecord> = (0..=crate::core::database::delta::BATCH_DELTA_LIMIT)
            .map(|n| qso(&format!("DL{n}ABC"), "1200"))
            .collect();
        db.batch_insert_qsos(&many).unwrap();
        let never = qso("SP9ZZZ", "1200");
        assert_eq!(db.departed("DEFAULT", &asked(&[&never])).unwrap().len(), 0);
        let ids: Vec<i64> = db
            .get_all_qsos()
            .unwrap()
            .iter()
            .filter_map(|q| q.id)
            .collect();
        db.delete_records("DEFAULT", &ids).unwrap();
        let found = db.departed("DEFAULT", &asked(&[&many[7]])).unwrap();
        assert_eq!(found.get(&many[7].identity()), Some(&Departed::Unknown));
    }

    /// `RG-3-MED-05`: zegar drugiej stacji się spieszy, więc usunięte QSO ma czas późniejszy niż
    /// usunięcie. Nie wraca po cichu.
    #[test]
    fn v160_7c_a_fast_clock_does_not_bring_deleted_contacts_back() {
        let db = LogDatabase::open_in_memory().unwrap();
        let at = |hours: i64| {
            let time = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(hours);
            (
                time.strftime("%Y%m%d").to_string(),
                time.strftime("%H%M%S").to_string(),
            )
        };
        let (date, time) = at(1);
        let many: Vec<QsoRecord> = (0..=crate::core::database::delta::BATCH_DELTA_LIMIT)
            .map(|n| {
                let mut qso = qso(&format!("DL{n}ABC"), &time);
                qso.qso_date.clone_from(&date);
                qso
            })
            .collect();
        db.batch_insert_qsos(&many).unwrap();
        let all = db.get_all_qsos().unwrap();
        let ids: Vec<i64> = all.iter().filter_map(|qso| qso.id).collect();
        db.delete_records("DEFAULT", &ids).unwrap();
        let mut later = qso("SP9ZZZ", &at(72).1);
        later.qso_date = at(72).0;
        let found = db.departed("DEFAULT", &asked(&[&many[7], &later])).unwrap();
        assert_eq!(found.get(&many[7].identity()), Some(&Departed::Unknown));
        assert_eq!(found.len(), 1, "a much later contact is certainly new");
    }
}
