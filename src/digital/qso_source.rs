// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Skąd przychodzą dane WSJT-X, JTDX i JS8Call. Te programy nie znają haseł, więc bez pytania
//! QSO przyjmujemy tylko z tego komputera i z adresów, które dopisał operator (`B22`,
//! `D-09-MED-06`). Adres nadawcy UDP da się podrobić, dlatego lista nie zastępuje zapory.

use std::collections::HashMap;
use std::net::{IpAddr, UdpSocket};
use std::time::{Duration, Instant};

/// Adresy z listy wpisanej przez operatora i fragmenty, które adresem nie są.
#[must_use]
pub fn listed(text: &str) -> (Vec<IpAddr>, Vec<String>) {
    let (mut addresses, mut other) = (Vec::new(), Vec::new());
    for part in text.split([',', ';', ' ']).filter(|part| !part.is_empty()) {
        match part.parse::<IpAddr>() {
            Ok(address) => addresses.push(address.to_canonical()),
            Err(_) => other.push(part.to_string()),
        }
    }
    (addresses, other)
}

/// Czy adres należy do tego komputera: gniazdo da się otworzyć tylko na własnym adresie.
#[must_use]
pub fn is_this_computer(address: IpAddr) -> bool {
    let address = address.to_canonical();
    if address.is_loopback() {
        return true;
    }
    let broadcast = matches!(address, IpAddr::V4(v4) if v4.is_broadcast());
    !address.is_unspecified()
        && !address.is_multicast()
        && !broadcast
        && UdpSocket::bind((address, 0)).is_ok()
}

/// Pamięć odpowiedzi [`is_this_computer`], bo pakiety przychodzą po kilkadziesiąt na sekundę.
#[derive(Debug, Default)]
pub struct OwnAddresses(HashMap<IpAddr, (bool, Instant)>);

impl OwnAddresses {
    /// Komputer mógł zmienić adres, więc odpowiedź jest ważna przez chwilę.
    const VALID: Duration = Duration::from_secs(60);
    const REMEMBERED: usize = 256;

    pub fn contains(&mut self, address: IpAddr, now: Instant) -> bool {
        if address.is_loopback() {
            return true;
        }
        if let Some((own, at)) = self.0.get(&address)
            && now.saturating_duration_since(*at) < Self::VALID
        {
            return *own;
        }
        if self.0.len() >= Self::REMEMBERED {
            self.0.clear();
        }
        let own = is_this_computer(address);
        self.0.insert(address, (own, now));
        own
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v160_7b_only_real_addresses_get_on_the_list() {
        let (addresses, other) = listed(" 192.168.1.5, radio-pc;::ffff:10.0.0.2 ");
        let expected = ["192.168.1.5", "10.0.0.2"].map(|a| a.parse::<IpAddr>().unwrap());
        assert_eq!(addresses, expected);
        assert_eq!(other, ["radio-pc"]);
        assert_eq!(listed(""), (Vec::new(), Vec::new()));
    }

    /// `192.0.2.0/24` to adresy z dokumentacji, których nie ma żaden komputer.
    #[test]
    fn v160_7b_another_computer_is_not_this_one() {
        let mut own = OwnAddresses::default();
        let now = Instant::now();
        for (address, expected) in [
            ("127.0.0.1", true),
            ("127.0.0.7", true),
            ("::1", true),
            ("192.0.2.7", false),
            ("0.0.0.0", false),
            ("224.0.0.1", false),
            ("255.255.255.255", false),
        ] {
            let address = address.parse().unwrap();
            assert_eq!(own.contains(address, now), expected, "{address}");
            assert_eq!(own.contains(address, now), expected, "{address}");
        }
    }
}
