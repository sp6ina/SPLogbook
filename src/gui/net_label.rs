// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Etykiety pól z adresem i portem. Nazwa łącza (`TCP`, `KNS`, `FLRig XML-RPC`) jest wszędzie
//! taka sama, a wyraz obok niej jest w języku programu.

use crate::core::i18n::{Key, Language, Msg, key};

fn label(text: Key, name: &str, lang: Language) -> String {
    Msg::new(text).arg("name", name).text(lang)
}

/// „Host TCP:”, „TCP host:”, „Хост TCP:”.
#[must_use]
pub fn host(name: &str, lang: Language) -> String {
    label(key::NET_HOST, name, lang)
}

/// „Port TCP:”, „TCP port:”, „Порт TCP:”.
#[must_use]
pub fn port(name: &str, lang: Language) -> String {
    label(key::NET_PORT, name, lang)
}
