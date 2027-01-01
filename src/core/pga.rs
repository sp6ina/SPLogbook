// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
// Kompletna baza gmin programu Polska Gmina Award (PGA) wg spga.pl / PZK

use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgaGmina {
    pub code: &'static str,
    pub name: &'static str,
    pub powiat: &'static str,
}

impl PgaGmina {
    /// Nazwa bez uwag z listy: `(miasto)`, `(delete …)`, `(START …)`.
    #[must_use]
    pub fn short_name(&self) -> &'static str {
        self.name.split('(').next().unwrap_or_default().trim()
    }

    /// Czy gmina nadal jest na liście PGA. Skreślone zostają w starych QSO.
    #[must_use]
    pub fn is_active(&self) -> bool {
        !self.name.contains("(delete")
    }
}

pub static ALL_PGA_GMINAS: &[PgaGmina] = include!("pga_data.rs");

/// Wielkie litery nazw i powiatów, wyliczane raz (bez alokacji per zapytanie).
static ALL_PGA_UPPER: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
    ALL_PGA_GMINAS
        .iter()
        .map(|g| (g.short_name().to_uppercase(), g.powiat.to_uppercase()))
        .collect()
});

/// Wyszukuje gminę po kodzie PGA (dokładne dopasowanie, np. "BE01")
pub fn find_by_code(code: &str) -> Option<&'static PgaGmina> {
    let clean = code.trim().to_uppercase();
    ALL_PGA_GMINAS.iter().find(|g| g.code == clean)
}

/// Wyszukuje gminy z listy PGA po nazwie miejscowości, powiatu lub fragmencie kodu PGA;
/// najpierw te, których nazwa jest dokładnie taka albo się tak zaczyna.
pub fn search_pga(query: &str) -> Vec<&'static PgaGmina> {
    let query_upper = query.trim().to_uppercase();
    if query_upper.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, &'static PgaGmina)> = ALL_PGA_GMINAS
        .iter()
        .zip(ALL_PGA_UPPER.iter())
        .filter(|(gmina, _)| gmina.is_active())
        .filter_map(|(gmina, (name, powiat))| {
            let rank = if *name == query_upper {
                0
            } else if name.starts_with(&query_upper) || gmina.code.starts_with(&query_upper) {
                1
            } else if name.contains(&query_upper) || powiat.contains(&query_upper) {
                2
            } else if gmina.code.contains(&query_upper) {
                3
            } else {
                return None;
            };
            Some((rank, gmina))
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, gmina)| gmina).collect()
}

/// Gmina, której nazwą jest podane QTH. Gdy nazwę ma kilka gmin, wybiera operator
/// ([`search_pga`]).
pub fn suggest_pga_for_qth(qth: &str) -> Option<&'static PgaGmina> {
    let qth_upper = qth.trim().to_uppercase();
    if qth_upper.len() < 3 {
        return None;
    }
    let mut named = ALL_PGA_GMINAS
        .iter()
        .zip(ALL_PGA_UPPER.iter())
        .filter(|(gmina, (name, _))| gmina.is_active() && *name == qth_upper)
        .map(|(gmina, _)| gmina);
    named.next().filter(|_| named.next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pga_lookup() {
        assert!(ALL_PGA_GMINAS.len() > 2400, "Powinno być ponad 2400 gmin");

        let be01 = find_by_code("BE01").expect("Powinien znaleźć BE01");
        assert!(be01.name.contains("Bolesławiec"));
        assert!(be01.powiat.contains("Bolesławiec"));

        let results = search_pga("Wrocław");
        assert!(!results.is_empty(), "Powinno znaleźć gminy we Wrocławiu");

        // Nazwę „Bolesławiec” mają trzy gminy: wybiera operator z listy.
        assert_eq!(suggest_pga_for_qth("Bolesławiec"), None);
        let named = search_pga("Bolesławiec");
        let named = named.iter().take_while(|g| g.short_name() == "Bolesławiec");
        assert_eq!(named.count(), 3);
    }

    /// `D-05-MED-14`: skreślona gmina zostaje w starych QSO, ale program jej nie podpowiada.
    #[test]
    fn v160_7b_a_deleted_commune_is_known_but_not_suggested() {
        for code in ["AB04", "DP04"] {
            let gmina = find_by_code(code).unwrap();
            assert!(
                search_pga(code).iter().all(|found| found.code != code),
                "{code}"
            );
            let suggested = suggest_pga_for_qth(gmina.short_name());
            assert!(suggested.is_none_or(|found| found.code != code), "{code}");
        }
        assert_eq!(suggest_pga_for_qth("Wro"), None, "a fragment is not a name");
    }

    /// `RD-2-LOW-01`: fragment kodu znajduje gminę, po trafieniach w nazwie.
    #[test]
    fn v160_7c_a_part_of_the_code_finds_the_gmina() {
        assert!(search_pga("E01").iter().any(|gmina| gmina.code == "BE01"));
    }
}
