// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)
//! Zamiana GUID-u na zapis „packed GUID” używany przez MSI i Inno Setup.
//!
//! Windows przechowuje GUID w kolejności little-endian: pierwsze trzy pola (4, 2 i 2 bajty)
//! są odwrócone, a pozostałe osiem bajtów zachowuje kolejność. Klucz
//! `Software\Classes\Installer\UpgradeCodes\<packed>` musi używać dokładnie tej postaci,
//! inaczej blokada instalacji Inno Setup nad istniejącym MSI nie działa.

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

    let mut bytes = [0u8; 16];
    for (index, byte) in bytes.iter_mut().enumerate() {
        let pair: String = hex[index * 2..index * 2 + 2].iter().collect();
        *byte = u8::from_str_radix(&pair, 16).ok()?;
    }

    let mut packed = [0u8; 16];
    packed[0..4].copy_from_slice(&[bytes[3], bytes[2], bytes[1], bytes[0]]);
    packed[4..6].copy_from_slice(&[bytes[5], bytes[4]]);
    packed[6..8].copy_from_slice(&[bytes[7], bytes[6]]);
    packed[8..16].copy_from_slice(&bytes[8..16]);

    let mut result = String::with_capacity(32);
    for byte in packed {
        use std::fmt::Write as _;
        let _ = write!(result, "{byte:02X}");
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::packed_guid;

    #[test]
    fn packs_the_msi_upgrade_code_in_little_endian_order() {
        assert_eq!(
            packed_guid("{B7D14532-6A10-4F8A-9A4B-3DE189E502B0}").as_deref(),
            Some("3245D1B7106A8A4F9A4B3DE189E502B0")
        );
        assert_eq!(
            packed_guid("c8e28541-7b21-4a9b-8f5c-4ef298f613c1").as_deref(),
            Some("4185E2C8217B9B4A8F5C4EF298F613C1")
        );
    }

    #[test]
    fn rejects_invalid_guids() {
        assert_eq!(packed_guid(""), None);
        assert_eq!(packed_guid("{B7D14532-6A10-4F8A-9A4B}"), None);
        assert_eq!(packed_guid("not-a-guid"), None);
    }
}
