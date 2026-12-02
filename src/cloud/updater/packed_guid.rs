// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Zamiana GUID-u na zapis „packed GUID” używany przez MSI i Inno Setup.
//!
//! Windows Installer zapisuje GUID w rejestrze (`Installer\UpgradeCodes`) w postaci
//! spakowanej: pierwsze trzy grupy mają odwróconą kolejność znaków, a w dwóch ostatnich
//! parach wewnątrz każdego bajtu zamieniane są znaki. Użycie zwykłej kolejności bajtów
//! (little-endian pól) daje inną wartość i nie trafia w klucz rejestru.

/// Zamienia GUID w postaci `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` na packed GUID.
///
/// Zwraca `None`, gdy tekst nie zawiera dokładnie 32 cyfr szesnastkowych.
pub fn packed_guid(guid: &str) -> Option<String> {
    let hex: Vec<char> = guid
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect::<String>()
        .chars()
        .collect();
    if hex.len() != 32 {
        return None;
    }

    // Grupy: 8, 4, 4, 4, 12 znaków.
    let mut out = String::with_capacity(32);
    for group in [&hex[0..8], &hex[8..12], &hex[12..16]] {
        out.extend(group.iter().rev());
    }
    for group in [&hex[16..20], &hex[20..32]] {
        for pair in group.as_chunks::<2>().0 {
            out.push(pair[1]);
            out.push(pair[0]);
        }
    }
    Some(out.to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::packed_guid;

    #[test]
    fn packs_the_msi_upgrade_code_in_registry_order() {
        assert_eq!(
            packed_guid("{B7D14532-6A10-4F8A-9A4B-3DE189E502B0}").as_deref(),
            Some("23541D7B01A6A8F4A9B4D31E985E200B")
        );
        assert_eq!(
            packed_guid("{12345678-9ABC-DEF0-1234-56789ABCDEF0}").as_deref(),
            Some("87654321CBA90FED21436587A9CBED0F")
        );
    }

    #[test]
    fn rejects_invalid_guids() {
        assert_eq!(packed_guid(""), None);
        assert_eq!(packed_guid("{B7D14532-6A10-4F8A-9A4B}"), None);
        assert_eq!(packed_guid("not-a-guid"), None);
    }
}
