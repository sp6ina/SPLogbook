// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO z innych komputerów, które czekają na zgodę operatora (`B22`, `D-09-MED-06`).

use crate::core::i18n::{Msg, key};
use crate::core::qso::QsoRecord;
use std::collections::{BTreeSet, VecDeque};
use std::net::IpAddr;

/// Najwięcej adresów, o które program pyta naraz.
const MAX_ADDRESSES: usize = 8;
/// Najwięcej QSO czekających z jednego adresu.
const MAX_WAITING: usize = 200;

/// Program, który przysłał QSO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QsoProgram {
    Wsjtx,
    Js8Call,
}

/// Komputer, którego operator jeszcze nie dopuścił.
#[derive(Debug, Clone)]
pub struct ForeignSource {
    pub address: IpAddr,
    /// Nazwa, którą przedstawił się program.
    pub name: String,
    pub waiting: Vec<(QsoProgram, QsoRecord)>,
    /// QSO, na które zabrakło miejsca.
    pub lost: usize,
}

/// QSO, których program nie dopisał i o które nie pyta.
#[derive(Debug, Clone)]
pub struct NotAdded {
    pub count: usize,
    /// Ostatnie z nich.
    pub call: String,
    pub address: IpAddr,
}

impl NotAdded {
    #[must_use]
    pub fn msg(&self) -> Msg {
        Msg::new(key::FOREIGN_QSO_NOT_ADDED)
            .arg("count", self.count)
            .arg("call", &self.call)
            .arg("address", self.address)
    }
}

#[derive(Debug, Default)]
pub struct ForeignQsos {
    pub sources: Vec<ForeignSource>,
    /// Adresy odrzucone przez operatora; obowiązuje do zamknięcia programu.
    refused: BTreeSet<IpAddr>,
    /// QSO dopuszczone, które czekają na zapis.
    pub accepted: VecDeque<(QsoProgram, QsoRecord)>,
    pub not_added: Option<NotAdded>,
    /// Operator zamyka program, a któreś QSO czeka na odpowiedź.
    pub closing: bool,
}

impl ForeignQsos {
    /// Odezwał się program z obcego adresu.
    pub fn heard(&mut self, address: IpAddr, name: &str) {
        let _ = self.source(address, name, false);
    }

    /// Czy któreś QSO czeka na odpowiedź operatora.
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        self.sources.iter().any(|source| !source.waiting.is_empty())
    }

    /// Wpis adresu; `None`, gdy operator go odrzucił albo nie ma miejsca.
    fn source(
        &mut self,
        address: IpAddr,
        name: &str,
        brings_qso: bool,
    ) -> Option<&mut ForeignSource> {
        if self.refused.contains(&address) {
            return None;
        }
        let known = self.sources.iter().position(|s| s.address == address);
        let index = if let Some(index) = known {
            index
        } else {
            if self.sources.len() >= MAX_ADDRESSES {
                // Adres bez QSO ustępuje temu, który je przysłał.
                let mut sources = self.sources.iter();
                let empty = sources.position(|source| source.waiting.is_empty());
                self.sources.remove(empty.filter(|_| brings_qso)?);
            }
            self.sources.push(ForeignSource {
                address,
                name: name.to_string(),
                waiting: Vec::new(),
                lost: 0,
            });
            self.sources.len() - 1
        };
        self.sources.get_mut(index)
    }

    /// QSO czeka na odpowiedź operatora. Zwraca ostrzeżenie, gdy program go nie przyjmie; przy
    /// wielu takich QSO coraz rzadziej, a ich liczbę pokazuje okno WSJT-X.
    #[must_use]
    pub fn hold(
        &mut self,
        address: IpAddr,
        name: &str,
        program: QsoProgram,
        qso: QsoRecord,
    ) -> Option<Msg> {
        let call = qso.callsign.clone();
        match self.source(address, name, true) {
            Some(source) if source.waiting.len() < MAX_WAITING => {
                source.waiting.push((program, qso));
                return None;
            }
            Some(source) => {
                source.lost += 1;
                return None;
            }
            None => {}
        }
        log::warn!("QSO with {call} from {address} refused");
        let count = self.not_added.as_ref().map_or(0, |lost| lost.count) + 1;
        let lost = self.not_added.insert(NotAdded {
            count,
            call,
            address,
        });
        count.is_power_of_two().then(|| lost.msg())
    }

    /// Odpowiedź operatora: `true` zapisuje czekające QSO, `false` pomija ten adres.
    pub fn answer(&mut self, address: IpAddr, accept: bool) {
        let Some(index) = self.sources.iter().position(|s| s.address == address) else {
            return;
        };
        let source = self.sources.remove(index);
        if accept {
            self.accepted.extend(source.waiting);
        } else {
            self.refused.insert(address);
        }
    }

    /// Operator dopisał adresy na listę w ustawieniach.
    pub fn listed(&mut self, addresses: &[IpAddr]) {
        for address in addresses {
            self.refused.remove(address);
            self.answer(*address, true);
        }
    }
}
