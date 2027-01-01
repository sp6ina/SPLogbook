// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! QSO z innych komputerów, które czekają na zgodę operatora (`B22`, `D-09-MED-06`).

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

#[derive(Debug, Default)]
pub struct ForeignQsos {
    pub sources: Vec<ForeignSource>,
    /// Adresy odrzucone przez operatora; obowiązuje do zamknięcia programu.
    refused: BTreeSet<IpAddr>,
    /// QSO dopuszczone, które czekają na zapis.
    pub accepted: VecDeque<(QsoProgram, QsoRecord)>,
}

impl ForeignQsos {
    /// Odezwał się program z obcego adresu.
    pub fn heard(&mut self, address: IpAddr, name: &str) -> Option<&mut ForeignSource> {
        if self.refused.contains(&address) {
            return None;
        }
        let known = self.sources.iter().position(|s| s.address == address);
        let index = match known {
            Some(index) => index,
            None if self.sources.len() >= MAX_ADDRESSES => return None,
            None => {
                self.sources.push(ForeignSource {
                    address,
                    name: name.to_string(),
                    waiting: Vec::new(),
                    lost: 0,
                });
                self.sources.len() - 1
            }
        };
        self.sources.get_mut(index)
    }

    /// QSO czeka na odpowiedź operatora.
    pub fn hold(&mut self, address: IpAddr, name: &str, program: QsoProgram, qso: QsoRecord) {
        let call = qso.callsign.clone();
        match self.heard(address, name) {
            Some(source) if source.waiting.len() < MAX_WAITING => {
                source.waiting.push((program, qso));
            }
            Some(source) => source.lost += 1,
            None => log::warn!("QSO with {call} from {address} refused"),
        }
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
