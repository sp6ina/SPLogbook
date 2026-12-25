// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

/// Kompletny pakiet z <https://pskreporter.info/pskdev.html>.
const PAGE_PACKET: &str = "
00 0A 00 AC 47 95 32 72 00 00 00 01 00 00 00 00
00 03 00 24 99 92 00 03 00 01 80 02 FF FF 00 00 76 8F 80 04 FF FF 00 00 76 8F 80 08 FF FF 00 00 76 8F 00 00
00 02 00 2C 99 93 00 05 80 01 FF FF 00 00 76 8F 80 05 00 04 00 00 76 8F 80 0A FF FF 00 00 76 8F 80 0B 00 01 00 00 76 8F 00 96 00 04
99 92 00 20 04 4E 31 44 51 06 46 4E 34 32 68 6E 0D 48 6F 6D 65 62 72 65 77 20 76 35 2E 36 00 00
99 93 00 2C 04 4E 31 44 51 00 D6 B3 27 03 50 53 4B 01 47 95 32 54 06 4B 42 31 4D 42 58 00 D6 B4 CB 03 50 53 4B 01 47 95 32 68 00 00";

/// Opis pól zgłoszenia z lokatorem z tej samej strony (numer łącza jest dowolny).
const PAGE_LOCATED_DESCRIPTOR: &str = "
00 02 00 34 99 94 00 06 80 01 FF FF 00 00 76 8F 80 05 00 04 00 00 76 8F 80 0A FF FF 00 00 76 8F
80 0B 00 01 00 00 76 8F 80 03 FF FF 00 00 76 8F 00 96 00 04";

fn bytes(hex: &str) -> Vec<u8> {
    hex.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn station() -> Station {
    Station {
        callsign: "N1DQ".to_string(),
        locator: "FN42hn".to_string(),
        software: "Homebrew v5.6".to_string(),
    }
}

fn record(callsign: &str, frequency_hz: u32, at: u32) -> SenderRecord {
    SenderRecord {
        callsign: callsign.to_string(),
        frequency_hz,
        mode: "PSK".to_string(),
        information_source: 1,
        locator: None,
        at,
    }
}

fn header(sequence: u32) -> Header {
    Header {
        sent_at: 1_200_960_114,
        sequence,
        session: 0,
    }
}

const FIRST: Descriptors = Descriptors {
    receiver: true,
    plain: true,
    located: false,
};

#[test]
fn v160_3a_a_packet_equals_the_one_in_the_psk_reporter_documentation() {
    let records = [
        record("N1DQ", 14_070_567, 1_200_960_084),
        record("KB1MBX", 14_070_987, 1_200_960_104),
    ];
    let (packet, taken) = encode(header(1), FIRST, &station(), &records);
    assert_eq!(packet, bytes(PAGE_PACKET));
    assert_eq!((packet.len(), taken), (172, 2));

    // Bez opisów pól: długość z drugiego przykładu strony.
    let (packet, _) = encode(header(4), Descriptors::default(), &station(), &records);
    assert_eq!(packet[..4], [0, 0x0A, 0, 0x5C]);
    assert_eq!(packet[16..], bytes(PAGE_PACKET)[96..]);
}

#[test]
fn v160_3a_a_report_with_a_locator_uses_its_own_descriptor() {
    let mut located = record("KB1MBX", 14_070_987, 1_200_960_104);
    located.locator = Some("FN42".to_string());
    let descriptors = Descriptors {
        located: true,
        ..Descriptors::default()
    };
    let (packet, taken) = encode(header(1), descriptors, &station(), &[located]);
    assert_eq!(taken, 1);
    let descriptor = bytes(PAGE_LOCATED_DESCRIPTOR);
    assert_eq!(packet[16..16 + descriptor.len()], descriptor);
    let data = bytes(
        "99 94 00 20 06 4B 42 31 4D 42 58 00 D6 B4 CB 03 50 53 4B 01 04 46 4E 34 32 47 95 32 68
         00 00 00",
    );
    assert_eq!(packet[packet.len() - data.len()..], data);
}

/// Długie i niełacińskie teksty nie psują długości pól; pakiet nigdy nie przekracza limitu.
#[test]
fn v160_3a_long_texts_and_many_reports_stay_within_the_limits() {
    let mut station = station();
    station.software = "ż".repeat(200);
    let (packet, _) = encode(header(1), Descriptors::default(), &station, &[]);
    let software = &packet[16 + 4 + 5 + 7..];
    assert_eq!(software[0], 254, "cut on a character boundary");
    assert!(std::str::from_utf8(&software[1..255]).is_ok());

    let records: Vec<SenderRecord> = (0..500)
        .map(|n| {
            let mut record = record("KB1MBX/P", 14_070_987 + n, 1_200_960_104);
            record.locator = (n % 2 == 0).then(|| "FN42".to_string());
            record
        })
        .collect();
    let all = Descriptors {
        located: true,
        ..FIRST
    };
    let (packet, taken) = encode(header(1), all, &station, &records);
    assert!(packet.len() <= MAX_PACKET_BYTES && packet.len() > MAX_PACKET_BYTES - 40);
    assert!(taken > 20 && taken < 500, "{taken}");
    assert_eq!(
        usize::from(u16::from_be_bytes([packet[2], packet[3]])),
        packet.len()
    );
    assert_eq!(packet.len() % 4, 0);
}
