// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz WoĹşniak (SP6INA)
//! Protocol conformance â€” SOFTWARE-ONLY verification against official documentation.
//!
//! Every assertion in this file is grounded in an official manufacturer / official project
//! reference document (see `docs/HARDWARE_VALIDATION_MATRIX.md` and `ADR-73`, `ADR-74`, `ADR-122`).
//!
//! The tests call the **real** production codecs and clients. No hardware, no serial port, no
//! real `rigctld`, no real transceiver and no RF is involved. Loopback TCP listeners are
//! test-owned devices, not real daemons.

use std::time::Duration;

use splogbook::cat::backend::RigBackend;
use splogbook::cat::flrig::{FlrigClient, XmlRpcRequest};
use splogbook::cat::hamlib::HamlibClient;
use splogbook::cat::native::elecraft::ElecraftCodec;
use splogbook::cat::native::elecraft::codec::ElecraftCat;
use splogbook::cat::native::flexradio::protocol::FlexCommand;
use splogbook::cat::native::icom::codec::{IcomCiVCodec, IcomCiVFrame, command, subcommand};
use splogbook::cat::native::kenwood::codec::KenwoodCat;
use splogbook::cat::native::kenwood::models::KenwoodPttContract;
use splogbook::cat::native::yaesu::codec::YaesuCat;
use splogbook::cat::tci::TciProtocol;
use tokio::io::AsyncReadExt;

#[path = "support/protocol_double.rs"]
mod protocol_double;

#[path = "support/flrig_wire.rs"]
mod flrig_wire;

use flrig_wire::{FlrigReply, spawn_flrig_wire};
use protocol_double::{DocumentedPttProtocol, DoubleFaults, ProtocolDouble};

/// The documented protocol table must cover every production PTT-capable backend exactly once,
/// and every entry must carry an official source.
#[test]
fn documented_ptt_table_covers_every_ptt_backend_with_an_official_source() {
    let table = [
        DocumentedPttProtocol::ICOM_CI_V,
        DocumentedPttProtocol::YAESU_CAT,
        DocumentedPttProtocol::KENWOOD_CAT,
        DocumentedPttProtocol::ELECRAFT_CAT,
        DocumentedPttProtocol::FLEX_SMARTSDR,
        DocumentedPttProtocol::TCI,
        DocumentedPttProtocol::HAMLIB_RIGCTLD,
        DocumentedPttProtocol::FLRIG,
    ];
    assert_eq!(table.len(), 8, "every PTT-capable backend is represented");
    for entry in table {
        assert!(!entry.source.trim().is_empty(), "official source required");
        assert!(!entry.ptt_on.trim().is_empty());
        assert!(!entry.ptt_off.trim().is_empty());
        assert_ne!(entry.ptt_on, entry.ptt_off, "ON and OFF must differ");
        assert_eq!(entry.frame_for(true), entry.ptt_on);
        assert_eq!(entry.frame_for(false), entry.ptt_off);
    }
}

/// Icom CI-V `1C 00`: official IC-7610 guide row `1C 00 *1 00 or 01 Transceiver's status
/// (00=RX, 01=TX)`. The real codec must produce exactly that frame and parse the answer.
#[test]
fn icom_civ_documented_ptt_frames_match_the_production_codec() {
    let documented = DocumentedPttProtocol::ICOM_CI_V;
    let on = IcomCiVFrame::new(
        0x94,
        0xE0,
        command::SET_PTT,
        Some(subcommand::PTT_CTRL),
        vec![0x01],
    )
    .encode();
    let off = IcomCiVFrame::new(
        0x94,
        0xE0,
        command::SET_PTT,
        Some(subcommand::PTT_CTRL),
        vec![0x00],
    )
    .encode();
    assert_eq!(hex(&on), documented.ptt_on);
    assert_eq!(hex(&off), documented.ptt_off);
    assert_eq!(hex(&on), "FE FE 94 E0 1C 00 01 FD");
    assert_eq!(hex(&off), "FE FE 94 E0 1C 00 00 FD");

    // Documented answer frame: the transceiver reports its own status (01 = TX).
    let codec = IcomCiVCodec::new(0xE0, 0x94);
    let mut buffer = vec![0xFE, 0xFE, 0xE0, 0x94, 0x1C, 0x00, 0x01, 0xFD];
    let frame = codec
        .extract_frame(&mut buffer)
        .expect("documented frame parses")
        .expect("complete frame");
    assert_eq!(frame.command, command::SET_PTT);
    assert_eq!(frame.subcommand, Some(subcommand::PTT_CTRL));
    assert_eq!(frame.data, vec![0x01], "01 = TX");
}

/// Yaesu CAT: official CAT Operation Reference (FT-891 1909-C, FT-991A 1711-D/1808-D,
/// FT-710 2306-C, FTDX10 2308-F): Set `TX1;` (P1=1), Set `TX0;` (P1=0), Read `TX;`,
/// Answer `TX P1;` â€” P1=2 means "RADIO TX ON, CAT TX OFF".
#[test]
fn yaesu_cat_documented_ptt_frames_match_the_production_codec() {
    let documented = DocumentedPttProtocol::YAESU_CAT;
    assert_eq!(YaesuCat::set_ptt(true), documented.ptt_on);
    assert_eq!(YaesuCat::set_ptt(false), documented.ptt_off);
    assert_eq!(YaesuCat::read_ptt(), documented.ptt_read.unwrap());
    assert_eq!(YaesuCat::set_ptt(true), "TX1;");
    assert_eq!(YaesuCat::set_ptt(false), "TX0;");

    assert_eq!(YaesuCat::parse_ptt_resp("TX1;"), Some(true));
    assert_eq!(YaesuCat::parse_ptt_resp("TX0;"), Some(false));
    assert_eq!(
        YaesuCat::parse_ptt_resp("TX2;"),
        Some(true),
        "documented Answer P1=2: RADIO TX ON, CAT TX OFF"
    );
    assert_eq!(YaesuCat::parse_ptt_resp("TX9;"), None);
}

/// Kenwood PC CONTROL COMMAND Reference (B5A-0316-20/01 TS-590S/SG, B5A-2944-00/01 TS-890S,
/// B5A-3170-00 TS-990S): `TX;` keys the transmitter (P1 omitted = SEND/PTT) and `RX;` returns to
/// receive. Every supported model carries its own documented contract.
#[test]
fn kenwood_documented_ptt_frames_match_the_production_codec() {
    let documented = DocumentedPttProtocol::KENWOOD_CAT;
    assert_eq!(KenwoodCat::set_ptt_cmd(true), documented.ptt_on);
    assert_eq!(KenwoodCat::set_ptt_cmd(false), documented.ptt_off);
    assert_eq!(KenwoodCat::set_ptt_cmd(true), "TX;");
    assert_eq!(KenwoodCat::set_ptt_cmd(false), "RX;");
    assert_eq!(KenwoodCat::parse_ptt_resp("RX;"), Some(false));
    // Documented Answer values: TX0 = SEND, TX1 = DATA SEND, TX2 = TX Tune — all are transmit.
    assert_eq!(KenwoodCat::parse_ptt_resp("TX0;"), Some(true));
    assert_eq!(KenwoodCat::parse_ptt_resp("TX1;"), Some(true));
    assert_eq!(KenwoodCat::parse_ptt_resp("TX2;"), Some(true));

    // Per-model documented contracts (no brand-wide assumption).
    let models = [
        ("TS-590S", true),
        ("TS-590SG", true),
        ("TS-890S", false),
        ("TS-990S", false),
    ];
    for (model_id, documents_if) in models {
        let contract = KenwoodPttContract::for_model(model_id)
            .unwrap_or_else(|| panic!("{model_id} has no documented PTT contract"));
        assert_eq!(contract.ptt_on, KenwoodCat::set_ptt_cmd(true));
        assert_eq!(contract.ptt_off, KenwoodCat::set_ptt_cmd(false));
        assert_eq!(contract.documents_status_read(), documents_if, "{model_id}");
        assert!(contract.document.contains("PC CONTROL COMMAND"));
    }
    assert!(KenwoodPttContract::for_model("TS-2000").is_none());
}

/// CAT-018 (conformant after the fix): the official references define `TX P1;` with `P1 = 0` as
/// SEND (transmit). The production parser now matches that documented Answer model; a bare `TX;`
/// is **not** a documented Answer and yields no PTT state.
#[test]
fn kenwood_tx0_answer_is_the_documented_send_answer() {
    assert_eq!(
        KenwoodCat::parse_ptt_resp("TX0;"),
        Some(true),
        "documented P1=0 = SEND = transmit"
    );
    assert_eq!(KenwoodCat::parse_ptt_resp("TX;"), None);
    assert_eq!(
        KenwoodCat::set_ptt_cmd(false),
        "RX;",
        "the release path uses the documented RX; command"
    );
}

/// Elecraft: K3S/K3/KX3/KX2 Programmer's Reference Rev. G5 (2019-02-20) and K4 Rev. D12:
/// Set `TX;` / `RX;`, TQ query answers `TQ0;` (receive) or `TQ1;` (transmit).
#[test]
fn elecraft_documented_ptt_frames_match_the_production_codec() {
    let documented = DocumentedPttProtocol::ELECRAFT_CAT;
    assert_eq!(ElecraftCat::set_ptt(true), documented.ptt_on);
    assert_eq!(ElecraftCat::set_ptt(false), documented.ptt_off);
    assert_eq!(ElecraftCat::set_ptt(true), "TX;");
    assert_eq!(ElecraftCat::set_ptt(false), "RX;");
    let codec = ElecraftCodec::default();
    assert_eq!(codec.encode_command("TQ"), b"TQ;".to_vec());
    assert_eq!(codec.encode_command(documented.ptt_on), b"TX;".to_vec());
    assert_eq!(codec.encode_command(documented.ptt_off), b"RX;".to_vec());
}

/// TCI Protocol 2.1 (Expert Electronics, Sep. 2026): `TRX:arg1,arg2;` with `arg2 = true/false`
/// and a documented `TRX:arg1,arg2;` reply.
#[test]
fn tci_documented_ptt_frames_match_the_production_codec() {
    let documented = DocumentedPttProtocol::TCI;
    assert_eq!(TciProtocol::cmd_set_trx(0, true), documented.ptt_on);
    assert_eq!(TciProtocol::cmd_set_trx(0, false), documented.ptt_off);
    assert_eq!(TciProtocol::cmd_set_trx(0, true), "trx:0,true;");
    assert_eq!(TciProtocol::cmd_set_trx(0, false), "trx:0,false;");
}

/// FlexRadio SmartSDR TCP/IP API (`TCPIP xmit`, rev 177f09f, 2024-07-01): `xmit 1` / `xmit 0`,
/// answered with `R<seq>|0|`.
#[test]
fn flexradio_documented_ptt_frames_match_the_production_codec() {
    let documented = DocumentedPttProtocol::FLEX_SMARTSDR;
    assert_eq!(documented.ptt_on, "xmit 1");
    assert_eq!(documented.ptt_off, "xmit 0");
    assert_eq!(
        FlexCommand::new(19, documented.ptt_on).encode(),
        "C19|xmit 1\n"
    );
    assert_eq!(
        FlexCommand::new(20, documented.ptt_off).encode(),
        "C20|xmit 0\n"
    );
}

/// Hamlib `rigctld` 4.7.2: `T 1` / `T 0` are the documented set commands. The real production
/// client must put exactly those bytes on the wire (test-owned loopback listener).
#[tokio::test]
async fn hamlib_documented_ptt_frames_are_sent_by_the_production_client() {
    for (ptt, expected) in [(true, "T 1\n"), (false, "T 0\n")] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("test-owned loopback listener");
        let port = listener.local_addr().expect("local addr").port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buffer = vec![0u8; 64];
            let read = socket.read(&mut buffer).await.expect("read");
            String::from_utf8_lossy(&buffer[..read]).to_string()
        });
        HamlibClient::set_ptt("127.0.0.1", port, ptt)
            .await
            .expect("production client writes the command");
        let sent = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("listener completes")
            .expect("join");
        assert_eq!(sent, expected, "documented rigctld set-PTT frame");
    }
}

/// FLRig 2.0.00 `xml_server.cxx`: `rig.set_ptt` is documented with the **integer** parameter
/// type (`n:i`, "set PTT 1/0"), and `rig.get_ptt` returns `<int>`. CAT-019 (conformant after the
/// fix): the production client must put exactly the documented `<int>` payload on the wire.
#[tokio::test]
async fn flrig_documented_set_ptt_parameter_is_an_integer() {
    let documented_on = XmlRpcRequest::new("rig.set_ptt").param_int(1).to_xml();
    let documented_off = XmlRpcRequest::new("rig.set_ptt").param_int(0).to_xml();
    assert!(documented_on.contains("<int>1</int>"));
    assert!(documented_off.contains("<int>0</int>"));
    assert!(!documented_on.contains("<boolean>"));

    // The real production client against a test-only loopback XML-RPC daemon.
    let wire = spawn_flrig_wire(FlrigReply::Nil).await;
    let client = FlrigClient::new("127.0.0.1", wire.port());
    for (ptt, expected) in [
        (true, documented_on.clone()),
        (false, documented_off.clone()),
    ] {
        let _ = client.set_ptt(ptt).await;
        assert_eq!(
            wire.last_body(),
            expected,
            "the production client must send the documented integer payload"
        );
    }
    assert!(
        !wire.last_body().contains("<boolean>"),
        "no boolean parameter is ever sent"
    );
    wire.shutdown().await;
}

/// Every documented double implements the documented ONâ†’OFF order and never keys PTT on a
/// preflight failure.
#[tokio::test]
async fn doubles_reflect_documented_silence_and_error_behaviour() {
    // Silent ON: the documented command timeout is a controlled error with no confirmed ON.
    let mut silent = ProtocolDouble::with_faults(
        DocumentedPttProtocol::ICOM_CI_V,
        DoubleFaults {
            silent_on: true,
            ..Default::default()
        },
    );
    let counters = silent.counters();
    let outcome = silent
        .execute(&splogbook::cat::rig::RigCommand::SetPtt(true))
        .await;
    assert!(outcome.is_err(), "documented timeout is an error");
    assert!(!counters.confirmed_on());

    // Documented error code line: a rejected command is an error.
    let mut rejected = ProtocolDouble::with_faults(
        DocumentedPttProtocol::HAMLIB_RIGCTLD,
        DoubleFaults {
            reject_on: true,
            ..Default::default()
        },
    );
    let outcome = rejected
        .execute(&splogbook::cat::rig::RigCommand::SetPtt(true))
        .await;
    assert!(outcome.is_err());
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn icom_profiles_power_scaling_6byte_bcd_and_mode_support() {
    use splogbook::cat::native::icom::codec::IcomCiVCodec;
    use splogbook::cat::native::registry::{
        ICOM_IC705, ICOM_IC905, ICOM_IC2730E, ICOM_IC7300, ICOM_IC7300MK2, ICOM_IC7760,
        ICOM_IC9700, ICOM_ICR8600, find_profile_by_model,
    };

    // Profile lookup & default CI-V addresses
    assert_eq!(
        find_profile_by_model("IC-7300MK2").and_then(|p| p.default_ci_v_address),
        Some(0xB6)
    );
    assert_eq!(
        find_profile_by_model("IC-9700").and_then(|p| p.default_ci_v_address),
        Some(0xA2)
    );
    assert_eq!(
        find_profile_by_model("IC-7760").and_then(|p| p.default_ci_v_address),
        Some(0xB2)
    );
    assert_eq!(
        find_profile_by_model("IC-905").and_then(|p| p.default_ci_v_address),
        Some(0xAC)
    );
    assert_eq!(
        find_profile_by_model("IC-R8600").and_then(|p| p.default_ci_v_address),
        Some(0x96)
    );
    assert_eq!(
        find_profile_by_model("IC-2730E").and_then(|p| p.default_ci_v_address),
        Some(0x90)
    );

    // Per-model max power scaling (0..=255 -> watts)
    assert_eq!(ICOM_IC705.max_power_watts(), 10.0);
    assert_eq!(ICOM_IC7300.max_power_watts(), 100.0);
    assert_eq!(ICOM_IC7300MK2.max_power_watts(), 100.0);
    assert_eq!(ICOM_IC7760.max_power_watts(), 200.0);
    assert_eq!(ICOM_IC9700.max_power_watts(), 100.0);
    assert_eq!(ICOM_IC905.max_power_watts(), 10.0);
    assert_eq!(ICOM_IC2730E.max_power_watts(), 50.0);
    assert_eq!(ICOM_ICR8600.max_power_watts(), 0.0);
    assert!(!ICOM_ICR8600.capabilities.ptt);
    assert!(!ICOM_ICR8600.capabilities.power);

    // 50% of max power -> ~128/255
    assert_eq!(
        ((5.0 / ICOM_IC705.max_power_watts()) * 255.0).round() as u16,
        128
    );
    assert_eq!(
        ((100.0 / ICOM_IC7760.max_power_watts()) * 255.0).round() as u16,
        128
    );
    assert_eq!(
        ((50.0 / ICOM_IC7300.max_power_watts()) * 255.0).round() as u16,
        128
    );

    // 6-byte BCD for IC-905 (10 GHz) vs 5-byte BCD for IC-7300
    assert_eq!(ICOM_IC905.frequency_bytes, 6);
    assert_eq!(ICOM_IC7300.frequency_bytes, 5);
    let bcd_10g = IcomCiVCodec::encode_frequency_bcd(10_368_100_000, ICOM_IC905.frequency_bytes)
        .expect("10 GHz must fit in 6-byte BCD");
    assert_eq!(bcd_10g.len(), 6);
    assert_eq!(
        IcomCiVCodec::decode_frequency_bcd(&bcd_10g).expect("decode 10 GHz"),
        10_368_100_000
    );
    assert!(
        IcomCiVCodec::encode_frequency_bcd(10_368_100_000, ICOM_IC7300.frequency_bytes).is_err(),
        "10 GHz must not silently truncate in 5-byte BCD"
    );

    // Modes: PSK, PSK-R, DD roundtrip + per-model gating
    assert_eq!(IcomCiVCodec::mode_to_code("PSK"), (0x12, Some(0x01)));
    assert_eq!(IcomCiVCodec::mode_to_code("PSK-R"), (0x13, Some(0x01)));
    assert_eq!(IcomCiVCodec::mode_to_code("DD"), (0x22, None));
    assert_eq!(IcomCiVCodec::code_to_mode(0x12), "PSK");
    assert_eq!(IcomCiVCodec::code_to_mode(0x13), "PSK-R");
    assert_eq!(IcomCiVCodec::code_to_mode(0x22), "DD");

    assert!(IcomCiVCodec::mode_to_code_for_model("IC-7300", "DV").is_none());
    assert!(IcomCiVCodec::mode_to_code_for_model("IC-7300", "WFM").is_none());
    assert!(IcomCiVCodec::mode_to_code_for_model("IC-7300", "DD").is_none());
    assert_eq!(
        IcomCiVCodec::mode_to_code_for_model("IC-7760", "PSK"),
        Some((0x12, Some(0x01)))
    );
    assert_eq!(
        IcomCiVCodec::mode_to_code_for_model("IC-9700", "DD"),
        Some((0x22, None))
    );
    assert!(IcomCiVCodec::supports_data_mode("IC-7300MK2"));
    assert!(IcomCiVCodec::supports_data_mode("IC-7760"));
    assert!(IcomCiVCodec::supports_data_mode("IC-9700"));
    assert!(IcomCiVCodec::supports_data_mode("IC-905"));
    assert!(!IcomCiVCodec::supports_data_mode("IC-R8600"));
    assert!(!IcomCiVCodec::supports_data_mode("IC-2730E"));
}

#[test]
fn yaesu_st_split_8digit_fa_clarifier_offsets_and_modes() {
    use splogbook::cat::native::registry::{
        YAESU_FT450D, YAESU_FTDX101D, YAESU_FTDX101MP, YAESU_FTDX3000, find_profile_by_model,
    };
    use splogbook::cat::native::yaesu::codec::YaesuCat;

    for model in ["FT-891", "FT-710", "FTDX10", "FTX-1"] {
        assert_eq!(YaesuCat::read_split_for_model(model), ("ST;", "ST"));
        assert_eq!(YaesuCat::set_split_for_model(model, true), Some("ST1;"));
        assert_eq!(YaesuCat::set_split_for_model(model, false), Some("ST0;"));
    }
    assert_eq!(YaesuCat::parse_split_resp("ST1;"), Some(true));
    assert_eq!(YaesuCat::parse_split_resp("ST0;"), Some(false));
    assert_eq!(YaesuCat::parse_split_resp("FT3;"), Some(true));
    assert_eq!(YaesuCat::parse_split_resp("FT2;"), Some(false));

    // Missing profiles and 8-digit vs 9-digit FA formatting
    assert_eq!(
        find_profile_by_model("FTDX101D").map(|p| p.model_id),
        Some("FTDX101D")
    );
    assert_eq!(
        find_profile_by_model("FTDX101MP").map(|p| p.max_power_watts()),
        Some(200.0)
    );
    assert_eq!(YAESU_FTDX101D.frequency_bytes, 9);
    assert_eq!(YAESU_FTDX101MP.frequency_bytes, 9);
    assert_eq!(YAESU_FTDX3000.frequency_bytes, 8);
    assert_eq!(YAESU_FT450D.frequency_bytes, 8);

    assert_eq!(
        YaesuCat::format_freq_checked(false, 14_074_000, YAESU_FTDX3000.frequency_digits()),
        Some("FA14074000;".to_string())
    );
    assert_eq!(
        YaesuCat::format_freq_checked(false, 14_074_000, YAESU_FT450D.frequency_digits()),
        Some("FA14074000;".to_string())
    );
    assert_eq!(
        YaesuCat::format_freq_checked(false, 14_074_000, YAESU_FTDX101MP.frequency_digits()),
        Some("FA014074000;".to_string())
    );
    // FTDX101D/MP mają `ST`. Tam i w FTDX3000 `FT0`/`FT1` tylko przełączają nadajnik.
    for (model, on, off) in [
        ("FTDX101D", "ST1;", "ST0;"),
        ("FTDX101MP", "ST1;", "ST0;"),
        ("FTDX3000", "FT3;", "FT2;"),
        ("FT-450D", "FT1;", "FT0;"),
    ] {
        assert_eq!(YaesuCat::set_split_for_model(model, true), Some(on));
        assert_eq!(YaesuCat::set_split_for_model(model, false), Some(off));
    }

    // Clarifier RIT/XIT offsets
    assert_eq!(
        YaesuCat::set_clarifier_offset_cmds(150),
        vec!["RC;".to_string(), "RU0150;".to_string()]
    );
    assert_eq!(
        YaesuCat::set_clarifier_offset_cmds(-250),
        vec!["RC;".to_string(), "RD0250;".to_string()]
    );
    assert_eq!(
        YaesuCat::set_clarifier_offset_cmds(0),
        vec!["RC;".to_string()]
    );

    // Mode F (DATA-FM-N) and A (DATA-FM)
    assert_eq!(
        YaesuCat::set_mode_for_model("FT-710", "DATA-FM-N"),
        Some("MD0F;".to_string())
    );
    assert_eq!(
        YaesuCat::map_mode_code_for_model("FTDX10", 'F'),
        Some("DATA-FM-N")
    );
    assert_eq!(
        YaesuCat::map_mode_code_for_model("FT-891", 'A'),
        Some("DATA-FM")
    );
}

#[test]
fn kenwood_rit_offsets_smeter_scales_and_safe_utf16_decode() {
    use splogbook::cat::native::kenwood::codec::{
        KenwoodCat, KenwoodCodec, KenwoodCodecError, KenwoodFamily,
    };

    // RIT/XIT offsets (5-digit Kenwood RU/RD)
    assert_eq!(
        KenwoodCat::set_rit_offset_cmds(120),
        vec!["RC;".to_string(), "RU00120;".to_string()]
    );
    assert_eq!(
        KenwoodCat::set_rit_offset_cmds(-80),
        vec!["RC;".to_string(), "RD00080;".to_string()]
    );
    assert_eq!(KenwoodCat::set_rit_offset_cmds(0), vec!["RC;".to_string()]);

    // S-meter: 0..=30 on TS-590S/SG, 0..=70 on TS-890S/TS-990S
    let (_, unit_590_full) = KenwoodCat::smeter_to_dbm_and_unit_for_model(KenwoodFamily::Ts590, 30);
    assert_eq!(unit_590_full, "S9+60dB");
    let (_, unit_890_s9) = KenwoodCat::smeter_to_dbm_and_unit_for_model(KenwoodFamily::Ts890, 35);
    assert_eq!(unit_890_s9, "S9");
    let (_, unit_890_full) = KenwoodCat::smeter_to_dbm_and_unit_for_model(KenwoodFamily::Ts890, 70);
    assert_eq!(unit_890_full, "S9+60dB");
    let (_, unit_990_full) = KenwoodCat::smeter_to_dbm_and_unit_for_model(KenwoodFamily::Ts990, 70);
    assert_eq!(unit_990_full, "S9+60dB");

    // UTF-16LE decoder rejects non-ASCII noise (> 0x7f) and oversize frames instead of stalling
    let codec = KenwoodCodec::new();
    let valid_utf16: Vec<u8> = "FA;".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let (frame, consumed) = codec
        .decode_utf16le_frame(&valid_utf16)
        .expect("valid utf16")
        .expect("complete frame");
    assert_eq!(frame.raw, "FA;");
    assert_eq!(consumed, 6);

    let noise = [0x80u8, 0x00, b';', 0x00];
    assert!(matches!(
        codec.decode_utf16le_frame(&noise),
        Err(KenwoodCodecError::InvalidUtf8 { .. })
    ));

    let oversize: Vec<u8> = "A"
        .repeat(codec.max_frame_len() + 2)
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(matches!(
        codec.decode_utf16le_frame(&oversize),
        Err(KenwoodCodecError::FrameTooLarge { .. })
    ));
}

#[test]
fn flexradio_profiles_exclude_sub_interlock_all_and_scale_power() {
    use splogbook::cat::native::flexradio::models::ALL_FLEX_PROFILES;

    for (profile, _) in ALL_FLEX_PROFILES {
        assert!(
            !profile.safe_poll_commands.contains(&"sub interlock all"),
            "{} must not include sub interlock all in safe_poll_commands",
            profile.model_id
        );
        if profile.model_id == "FLEX-6700R" || profile.model_id == "FLEX-GENERIC" {
            assert_eq!(profile.max_power_watts(), 0.0);
        } else {
            assert_eq!(profile.max_power_watts(), 100.0);
        }
    }
}

#[tokio::test]
async fn hamlib_backend_disconnect_sends_t0() {
    use splogbook::cat::backend::RigBackend;
    use splogbook::cat::hamlib::HamlibBackend;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.expect("read");
        assert!(n > 0, "expected T 0 on disconnect");
        assert_eq!(line, "T 0\n");
    });

    let mut backend = HamlibBackend::new("127.0.0.1", port);
    backend.connect().await.expect("connect");
    backend.disconnect().await;
    server.await.expect("server");
}

#[tokio::test]
async fn hamlib_proxy_passband_morse_and_dump_state() {
    use splogbook::cat::hamlib::RigState;
    use splogbook::cat::server::{HamlibProxyServer, RigServerCommand};
    use std::sync::{Arc, RwLock};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    // Reserve an ephemeral port cleanly.
    let probe = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = probe.local_addr().expect("addr").port();
    drop(probe);

    let state = Arc::new(RwLock::new(RigState::default()));
    let (server, mut rx) = HamlibProxyServer::new(port, state.clone());
    let server_handle = tokio::spawn(async move {
        let _ = server.run().await;
    });

    // Wait briefly for listener bind.
    let stream = loop {
        match TcpStream::connect(format!("127.0.0.1:{port}")).await {
            Ok(s) => break s,
            Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    };
    let (r, mut w) = stream.into_split();
    let mut reader = BufReader::new(r);
    let mut line = String::new();

    // 1. M USB 2400 must preserve passband.
    w.write_all(b"M USB 2400\n").await.expect("write M");
    line.clear();
    reader.read_line(&mut line).await.expect("read M");
    assert_eq!(line, "RPRT 0\n");
    assert_eq!(state.read().expect("state").passband_hz, 2400);
    assert_eq!(
        rx.recv().await.expect("cmd 1"),
        RigServerCommand::SetMode("USB".to_string())
    );
    assert_eq!(
        rx.recv().await.expect("cmd 2"),
        RigServerCommand::SetPassband(2400)
    );

    // 2. b CQ TEST and \stop_morse must be accepted (RPRT 0).
    w.write_all(b"b CQ TEST\n").await.expect("write b");
    line.clear();
    reader.read_line(&mut line).await.expect("read b");
    assert_eq!(line, "RPRT 0\n");

    w.write_all(b"\\stop_morse\n")
        .await
        .expect("write stop_morse");
    line.clear();
    reader.read_line(&mut line).await.expect("read stop_morse");
    assert_eq!(line, "RPRT 0\n");

    // 3. \dump_state must return complete v0 protocol fields including TX range & PKTUSB mask.
    w.write_all(b"\\dump_state\n")
        .await
        .expect("write dump_state");
    let mut dump_lines = Vec::new();
    for _ in 0..24 {
        line.clear();
        let n = reader.read_line(&mut line).await.expect("read dump_state");
        assert!(n > 0);
        dump_lines.push(line.trim().to_string());
    }
    assert_eq!(dump_lines[0], "0", "protocol v0");
    assert_eq!(dump_lines[1], "2", "RIG_MODEL_NETRIGCTL");
    assert!(dump_lines[3].contains("0x3ef"), "RX range includes PKTUSB");
    assert!(dump_lines[5].contains("1800000"), "TX range present");
    // has_get_level = RFPOWER | STRENGTH, has_set_level = RFPOWER.
    assert_eq!(dump_lines[20], "0x40001000", "has_get_level");
    assert_eq!(dump_lines[21], "0x1000", "has_set_level");

    w.write_all(b"q\n").await.expect("quit");
    server_handle.abort();
}

#[tokio::test]
async fn rotctld_empty_reply_fails_closed() {
    use splogbook::cat::rotor::RotorClient;
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        // Immediately drop without sending RPRT (EOF).
        drop(stream);
    });

    let res = RotorClient::set_position("127.0.0.1", port, 180.0, 0.0).await;
    assert!(
        res.is_err(),
        "rotctld EOF / empty reply must fail closed instead of returning Ok(())"
    );
    server.await.expect("server");
}

#[tokio::test]
async fn righub_remove_rig_releases_active_tx() {
    use splogbook::cat::backend::{BoxFuture, CatBackendKind, RigBackend};
    use splogbook::cat::hamlib::RigState;
    use splogbook::cat::hub::RigHub;
    use splogbook::cat::rig::{RigCapabilities, RigCommand, RigError};
    use splogbook::cat::routing::{RigId, RigTarget};
    use splogbook::cat::service::RigService;
    use std::sync::{Arc, Mutex};

    struct RecordingBackend {
        log: Arc<Mutex<Vec<RigCommand>>>,
        ptt: bool,
    }

    impl RigBackend for RecordingBackend {
        fn kind(&self) -> CatBackendKind {
            CatBackendKind::Hamlib
        }
        fn capabilities(&self) -> RigCapabilities {
            RigCapabilities::ALL
        }
        fn connect(&mut self) -> BoxFuture<'_, Result<(), RigError>> {
            Box::pin(async { Ok(()) })
        }
        fn poll(&mut self) -> BoxFuture<'_, Result<RigState, RigError>> {
            let ptt = self.ptt;
            Box::pin(async move {
                Ok(RigState {
                    frequency_hz: 14_074_000,
                    mode: "USB".to_string(),
                    ptt,
                    connected: true,
                    ..Default::default()
                })
            })
        }
        fn execute<'a>(&'a mut self, cmd: &'a RigCommand) -> BoxFuture<'a, Result<(), RigError>> {
            self.log.lock().expect("log").push(cmd.clone());
            if let RigCommand::SetPtt(on) = cmd {
                self.ptt = *on;
            }
            Box::pin(async { Ok(()) })
        }
        fn disconnect(&mut self) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    let log = Arc::new(Mutex::new(Vec::new()));
    let backend = RecordingBackend {
        log: log.clone(),
        ptt: false,
    };
    let mut hub = RigHub::new();
    let rig_id = RigId::new("RIG-1").expect("rig id");
    let (service, mut handle) =
        RigService::spawn(rig_id.clone(), Box::new(backend), Duration::from_millis(20));
    handle.attach_join_handle(tokio::spawn(service.run()));
    hub.register_service(handle).expect("register service");
    hub.set_active_tx_target(RigTarget::rig_only(rig_id.clone()))
        .expect("set tx");
    tokio::time::sleep(Duration::from_millis(80)).await;

    hub.request_tx(&rig_id, Duration::from_secs(2))
        .await
        .expect("request tx");
    tokio::time::sleep(Duration::from_millis(80)).await;

    hub.remove_rig(&rig_id, Duration::from_secs(2))
        .await
        .expect("remove rig");

    let cmds = log.lock().expect("log");
    assert!(
        cmds.iter().any(|c| matches!(c, RigCommand::SetPtt(false))),
        "remove_rig must send SetPtt(false) before tearing down active TX rig, got: {cmds:?}"
    );
}

#[test]
fn tci_case_insensitive_parser_cw_speed_prosigns_and_drive_scaling() {
    use splogbook::cat::cw_keyer::tci_morse_text;
    use splogbook::cat::tci::{TciCodec, TciMessage};

    // Case-insensitive instruction names and READY token.
    assert_eq!(
        TciCodec::decode_instruction("READY").expect("READY"),
        TciMessage::Ready
    );
    assert_eq!(
        TciCodec::decode_instruction("VFO:0,0,14074000").expect("VFO upper"),
        TciCodec::decode_instruction("vfo:0,0,14074000").expect("vfo lower")
    );
    assert_eq!(
        TciCodec::decode_instruction("TRX:0,TRUE").expect("TRX upper"),
        TciMessage::Trx {
            receiver: 0,
            transmitting: true,
        }
    );
    assert_eq!(
        TciCodec::decode_instruction("MODULATION:0,DIGU").expect("MODULATION upper"),
        TciMessage::Modulation {
            receiver: 0,
            mode: "DIGU".to_string(),
        }
    );
    assert_eq!(
        TciCodec::decode_instruction("DRIVE:0,50").expect("DRIVE upper"),
        TciMessage::Drive {
            receiver: 0,
            value: 50,
        }
    );

    // WPM clamp strictly to 1..=60.
    assert_eq!(TciCodec::cmd_cw_speed(0), "cw_macros_speed:1;");
    assert_eq!(TciCodec::cmd_cw_speed(28), "cw_macros_speed:28;");
    assert_eq!(TciCodec::cmd_cw_speed(99), "cw_macros_speed:60;");

    // TCI prosigns preserved through both tci_morse_text and cmd_send_cw.
    let cleaned = tci_morse_text("tu 599 |sk| |ar|");
    assert_eq!(cleaned, "TU 599 |SK| |AR|");
    assert_eq!(
        TciCodec::cmd_send_cw(0, &cleaned),
        "cw_macros:0,TU 599 |SK| |AR|;"
    );

    // Non-100W drive scaling (e.g., 20W QRP/SunSDR2 Pro and 5W SunSDR2 QRP).
    assert!((TciCodec::drive_percent_to_watts(50, 20.0) - 10.0).abs() < 0.01);
    assert_eq!(TciCodec::watts_to_drive_percent(10.0, 20.0), 50);
    assert!((TciCodec::drive_percent_to_watts(100, 5.0) - 5.0).abs() < 0.01);
    assert_eq!(TciCodec::watts_to_drive_percent(2.5, 5.0), 50);
}

#[tokio::test]
async fn winkeyer_ptt_pin_config_lead_tail_and_wk1_status_bit() {
    use splogbook::cat::cw_keyer::{CwCommand, CwEvent, CwKeyerSettings, spawn_winkeyer};
    use splogbook::cat::winkeyer::{WinkeyerProtocol, WinkeyerStatus};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // Wire encoding for <09> PinConfig and <04> PTT Lead/Tail.
    assert_eq!(
        WinkeyerProtocol::set_pin_config(true, true),
        vec![0x09, 0x07]
    );
    assert_eq!(
        WinkeyerProtocol::set_pin_config(false, true),
        vec![0x09, 0x06]
    );
    assert_eq!(
        WinkeyerProtocol::set_pin_config(true, false),
        vec![0x09, 0x05]
    );
    assert_eq!(WinkeyerProtocol::set_ptt_timing(30, 150), vec![0x04, 3, 15]);
    assert_eq!(
        WinkeyerProtocol::set_ptt_timing(5000, 5000),
        vec![0x04, 250, 250]
    );

    // WK1 vs WK2/WK3 bit 3 (0x08) decoding.
    let status_bit3 = WinkeyerStatus(0xCC); // BUSY (0x04) + bit 3 (0x08)
    assert!(status_bit3.is_keydown(false), "WK1 bit 3 is KEYDOWN");
    assert!(
        !status_bit3.is_pushbutton(false),
        "WK1 bit 3 is not pushbutton"
    );
    assert!(
        !status_bit3.is_keydown(true),
        "WK2/WK3 bit 3 is not KEYDOWN"
    );
    assert!(
        status_bit3.is_pushbutton(true),
        "WK2/WK3 bit 3 is pushbutton"
    );

    // End-to-end duplex test: initialise sends <09> + <04> and WK1 status 0xCC is not dropped.
    let (host, mut device) = tokio::io::duplex(256);
    let settings = CwKeyerSettings {
        line_ptt: true,
        ptt_lead_ms: 40,
        ptt_tail_ms: 120,
        ..CwKeyerSettings::default()
    };
    let handle = spawn_winkeyer(host, settings);

    let mut open = [0u8; 2];
    device.read_exact(&mut open).await.expect("open");
    assert_eq!(open, [0x00, 0x02]);
    device.write_all(&[31]).await.expect("version");

    let mut init = [0u8; 11];
    device.read_exact(&mut init).await.expect("init");
    assert_eq!(
        init,
        [0x0E, 0x04, 0x02, 24, 0x01, 6, 0x09, 0x07, 0x04, 4, 12]
    );

    assert!(handle.send(CwCommand::Send("A".to_string())));
    let mut sent = [0u8; 1];
    device.read_exact(&mut sent).await.expect("text");
    assert_eq!(&sent, b"A");

    // Send WK1 status with BUSY + KEYDOWN (0xCC), echo 'A', then idle (0xC0).
    device.write_all(&[0xCC, b'A', 0xC0]).await.expect("status");

    let mut saw_idle = false;
    for _ in 0..50 {
        if handle.drain_events().contains(&CwEvent::Idle) {
            saw_idle = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        saw_idle,
        "WK1 status byte 0xCC (BUSY+KEYDOWN) must transition busy=true so subsequent 0xC0 emits Idle"
    );
    drop(handle);
}

#[test]
fn wsjtx_clear_encoding_qdatetime_timespecs_and_peer_table_cap() {
    use splogbook::digital::wsjtx::{
        MAX_PEERS, PeerTable, WsjtxMessage, encode_clear_highlights, encode_clear_window,
        encode_highlight, parse_packet,
    };
    use std::net::SocketAddr;
    use std::time::Instant;

    // 1. No non-standard "CLEARALL!" sentinel; matches NetworkMessage.hpp empty callsign.
    let clear = encode_clear_highlights("WSJT-X");
    assert!(!clear.windows(9).any(|w| w == b"CLEARALL!"));
    assert_eq!(clear, encode_highlight("WSJT-X", "", None, None, false));

    let clear_win = encode_clear_window("WSJT-X", 2);
    assert_eq!(clear_win.last().copied(), Some(2));

    // 2. All 4 Qt::TimeSpec variants (0=LocalTime, 1=UTC, 2=OffsetFromUTC, 3=TimeZone)
    // parse cleanly without stream desync, and invalid timespec (4) fails closed.
    let build_qso_logged = |timespec: u8, extra: &[u8]| -> Vec<u8> {
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&0xadbccbda_u32.to_be_bytes()); // magic
        pkt.extend_from_slice(&2_u32.to_be_bytes()); // schema
        pkt.extend_from_slice(&5_u32.to_be_bytes()); // type 5 = QsoLogged
        // id = "WSJT-X"
        pkt.extend_from_slice(&6_u32.to_be_bytes());
        pkt.extend_from_slice(b"WSJT-X");
        // QDateTime Off: JDN 2460000 (2023-02-24), 12:00:00.000
        pkt.extend_from_slice(&2_460_000_i64.to_be_bytes());
        pkt.extend_from_slice(&43_200_000_u32.to_be_bytes());
        pkt.push(timespec);
        pkt.extend_from_slice(extra);
        // dx_call = "K1ABC"
        pkt.extend_from_slice(&5_u32.to_be_bytes());
        pkt.extend_from_slice(b"K1ABC");
        // dx_grid = "FN31"
        pkt.extend_from_slice(&4_u32.to_be_bytes());
        pkt.extend_from_slice(b"FN31");
        // dial_freq = 14_074_000
        pkt.extend_from_slice(&14_074_000_u64.to_be_bytes());
        // mode = "FT8"
        pkt.extend_from_slice(&3_u32.to_be_bytes());
        pkt.extend_from_slice(b"FT8");
        pkt
    };

    // timespec 0 (LocalTime)
    let p0 = build_qso_logged(0, &[]);
    assert!(matches!(
        parse_packet(&p0),
        Some(WsjtxMessage::QsoLogged { ref qso, .. }) if qso.callsign == "K1ABC"
    ));

    // timespec 1 (UTC) -> 20230224 120000
    let p1 = build_qso_logged(1, &[]);
    match parse_packet(&p1) {
        Some(WsjtxMessage::QsoLogged { qso, .. }) => {
            assert_eq!(qso.callsign, "K1ABC");
            assert_eq!(qso.qso_date, "20230224");
            assert_eq!(qso.time_on, "120000");
        }
        other => panic!("expected QsoLogged for timespec 1, got {other:?}"),
    }

    // timespec 2 (OffsetFromUTC +3600s = +01:00) -> 12:00+01:00 == 11:00 UTC
    let p2 = build_qso_logged(2, &3600_i32.to_be_bytes());
    match parse_packet(&p2) {
        Some(WsjtxMessage::QsoLogged { qso, .. }) => {
            assert_eq!(qso.callsign, "K1ABC");
            assert_eq!(qso.qso_date, "20230224");
            assert_eq!(qso.time_on, "110000");
        }
        other => panic!("expected QsoLogged for timespec 2, got {other:?}"),
    }

    // timespec 3 (TimeZone "UTC+02" / "Europe/Warsaw" in Feb is CET = +01:00 -> 11:00 UTC)
    let mut tz_bytes = Vec::new();
    let tz = b"Europe/Warsaw";
    tz_bytes.extend_from_slice(&(tz.len() as u32).to_be_bytes());
    tz_bytes.extend_from_slice(tz);
    let p3 = build_qso_logged(3, &tz_bytes);
    match parse_packet(&p3) {
        Some(WsjtxMessage::QsoLogged { qso, .. }) => {
            assert_eq!(qso.callsign, "K1ABC");
            assert_eq!(qso.qso_date, "20230224");
            assert_eq!(qso.time_on, "110000");
        }
        other => panic!("expected QsoLogged for timespec 3, got {other:?}"),
    }

    // Invalid timespec 4 must fail closed.
    let p4 = build_qso_logged(4, &[]);
    assert!(parse_packet(&p4).is_none());

    // 3. PeerTable capped at MAX_PEERS (64) with oldest eviction.
    let mut table = PeerTable::default();
    let base = Instant::now();
    for i in 0..(MAX_PEERS + 16) {
        let addr: SocketAddr = format!("127.0.0.1:{}", 10000 + i).parse().expect("addr");
        table.insert(
            format!("client-{i}"),
            addr,
            base + Duration::from_millis(i as u64),
        );
    }
    assert_eq!(table.len(), MAX_PEERS);
    assert!(
        table.get("client-0").is_none(),
        "oldest peer must be evicted"
    );
    assert!(table.get(&format!("client-{}", MAX_PEERS + 15)).is_some());
}

#[tokio::test]
async fn js8call_zero_freq_fldigi_tx_rst_and_n1mm_broadcast() {
    use splogbook::digital::fldigi::{FldigiClient, FldigiError, default_rst_for_mode};
    use splogbook::digital::js8call::{build_qso_from_js8, value_as_u64_hz};
    use splogbook::digital::n1mm::{radioinfo_xml, send_broadcast};
    use tokio::net::UdpSocket;

    // 1. JS8Call: reject <= 0 Hz and return None for qso.freq when freq_hz == 0.
    assert_eq!(value_as_u64_hz(&serde_json::json!(0)), None);
    assert_eq!(value_as_u64_hz(&serde_json::json!(0.0)), None);
    assert_eq!(value_as_u64_hz(&serde_json::json!(-14078000.0)), None);
    assert_eq!(value_as_u64_hz(&serde_json::json!("0")), None);
    assert_eq!(
        value_as_u64_hz(&serde_json::json!(14_078_000)),
        Some(14_078_000)
    );

    let build = |dial_hz: u64| {
        let params = serde_json::json!({ "CALL": "SP6ABC", "FREQ": 0 });
        build_qso_from_js8(&params, "", dial_hz, "", jiff::Timestamp::UNIX_EPOCH)
            .expect("a callsign is enough")
    };
    assert_eq!(build(0).freq, None, "0 Hz must produce freq = None");
    assert_eq!(build(7_078_000).freq, Some(7.078));

    // 2. fldigi: mode-aware default RST + fail-closed tx().
    assert_eq!(default_rst_for_mode("USB"), "59");
    assert_eq!(default_rst_for_mode("LSB"), "59");
    assert_eq!(default_rst_for_mode("SSB"), "59");
    assert_eq!(default_rst_for_mode("FM"), "59");
    assert_eq!(default_rst_for_mode("AM"), "59");
    assert_eq!(default_rst_for_mode("CW"), "599");
    assert_eq!(default_rst_for_mode("BPSK31"), "599");
    assert_eq!(default_rst_for_mode("RTTY"), "599");

    let fldigi = FldigiClient::new("127.0.0.1", 7362);
    assert_eq!(fldigi.tx().await, Err(FldigiError::TxUnauthorized));

    // 3. N1MM: send_broadcast enables SO_BROADCAST and delivers datagram cleanly on loopback.
    let rx = UdpSocket::bind("127.0.0.1:0").await.expect("bind udp");
    let port = rx.local_addr().expect("addr").port();
    let xml = radioinfo_xml(14_074_000, "USB", "SP6INA", 1);
    let sent = send_broadcast("127.0.0.1", port, &xml)
        .await
        .expect("send_broadcast");
    assert_eq!(sent, xml.len());
    let mut buf = vec![0u8; 4096];
    let (n, _) = tokio::time::timeout(Duration::from_secs(1), rx.recv_from(&mut buf))
        .await
        .expect("udp recv timeout")
        .expect("udp recv");
    assert_eq!(&buf[..n], xml.as_bytes());
}
