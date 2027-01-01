// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Stan, polecenia i łącze WSJT-X / JTDX (`v1.6.0` #4, `4A`). Ramki są złożone według opisu
//! w źródłach obu programów (`docs/DIGITAL_MODES_CONTRACT.md`), a nie nagrane z nich.

use super::*;
use crate::digital::wsjtx_queue::{
    CommandSender, InboxReceiver, MAX_WAITING_OTHER, commands, inbox,
};
use std::net::Ipv4Addr;

const WAIT: Duration = Duration::from_secs(5);

/// `Status` do pola `DX grid` włącznie, takie samo w obu programach.
fn common(id: &str) -> QtWriter {
    let mut w = QtWriter::header(1, id);
    w.0.extend_from_slice(&14_074_000_u64.to_be_bytes());
    for text in ["FT8", "K1ABC", "-07", "FT8"] {
        w.utf8(text);
    }
    for flag in [true, false, true] {
        w.bool(flag);
    }
    w.u32(1500);
    w.u32(1200);
    for text in ["SP6INA", "JO81", "FN42"] {
        w.utf8(text);
    }
    w
}

fn wsjtx_status(id: &str, special: u8, period: u32) -> Vec<u8> {
    let mut w = common(id);
    w.bool(true);
    w.utf8("A");
    w.bool(true);
    w.u8(special);
    w.u32(u32::MAX);
    w.u32(period);
    w.utf8("Default");
    w.utf8("K1ABC SP6INA JO81");
    w.0
}

fn jtdx_status(tx_first: bool) -> Vec<u8> {
    let mut w = common("JTDX");
    w.bool(false);
    w.utf8("");
    w.bool(false);
    w.bool(tx_first);
    w.0
}

fn status(packet: &[u8]) -> WsjtxStatus {
    match parse_packet(packet) {
        Some(WsjtxMessage::Status(status)) => *status,
        other => panic!("{other:?}"),
    }
}

#[test]
fn v160_4a_wsjtx_status_is_read_to_the_end() {
    let read = status(&wsjtx_status("WSJT-X", 7, 15));
    assert_eq!((read.rx_df, read.tx_df), (1500, 1200));
    assert!(read.tx_watchdog && read.fast_mode);
    assert_eq!(read.sub_mode, "A");
    assert_eq!(read.special, Some(SpecialOperation::Hound));
    assert_eq!(read.tx_first, None);
    assert_eq!((read.freq_tolerance, read.tr_period), (None, Some(15)));
    assert_eq!(read.config_name, "Default");
    assert_eq!(read.tx_message, "K1ABC SP6INA JO81");
    assert_eq!(read.period(), Duration::from_secs(15));

    // Nowsza wersja: nieznany rodzaj zawodów i pole, którego jeszcze nie znamy.
    let mut newer = wsjtx_status("WSJT-X - radio2", 42, u32::MAX);
    newer.extend_from_slice(b"more");
    let read = status(&newer);
    assert_eq!(read.special, Some(SpecialOperation::Other(42)));
    assert_eq!(
        (read.tr_period, read.period()),
        (None, Duration::from_secs(15))
    );
}

/// `Tx first` z JTDX stoi tam, gdzie WSJT-X podaje rodzaj zawodów.
#[test]
fn v160_4a_tx_first_from_jtdx_is_never_a_contest_mode() {
    for tx_first in [false, true] {
        let read = status(&jtdx_status(tx_first));
        assert_eq!((read.tx_first, read.special), (Some(tx_first), None));
        assert_eq!(read.tr_period, None);
    }
    // Program, którego nie znamy, kończy ramkę tym samym bajtem: nie wiadomo, co znaczy.
    let mut unknown = common("MyProgram");
    unknown.bool(false);
    unknown.utf8("");
    unknown.bool(false);
    unknown.bool(true);
    let read = status(&unknown.0);
    assert_eq!((read.tx_first, read.special), (None, None));
    let read = status(&wsjtx_status("MyProgram", 1, 15));
    assert_eq!(read.special, Some(SpecialOperation::NaVhf));
}

/// Ucięcie ramki w dowolnym miejscu ani losowe bajty nie kończą się paniką, a pola przed
/// ucięciem zostają prawdziwe.
#[test]
fn v160_4a_truncated_and_random_packets_are_safe() {
    let full = wsjtx_status("WSJT-X", 6, 15);
    for len in 0..full.len() {
        if let Some(WsjtxMessage::Status(read)) = parse_packet(&full[..len]) {
            assert!(read.dial_freq == 14_074_000 || read.dial_freq == 0, "{len}");
            assert!(read.special.is_none_or(|s| s == SpecialOperation::Fox));
        }
    }
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..20_000 {
        let mut packet = full.clone();
        packet[11] = (random() % 16) as u8;
        for _ in 0..4 {
            let at = 12 + (random() as usize) % (packet.len() - 12);
            packet[at] = random() as u8;
        }
        packet.truncate(12 + (random() as usize) % (packet.len() - 12));
        let _ = parse_packet(&packet);
    }
}

#[test]
fn v160_4a_markers_after_the_message_are_not_its_part() {
    let grid = |message: &str| {
        let decode = decode("X", message);
        decode.grid().map(str::to_string)
    };
    assert_eq!(grid("CQ K1ABC FN42 ? a1").as_deref(), Some("FN42"));
    assert_eq!(grid("CQ K1ABC FN42 q35").as_deref(), Some("FN42"));
    assert_eq!(grid("SP6INA K1ABC RR73 a2"), None);
    assert_eq!(grid("? a1"), None);
}

#[test]
fn v160_4a_halt_and_replay_match_the_program_layout() {
    let mut halt = QtWriter::header(8, "JTDX");
    halt.bool(true);
    assert_eq!(encode_halt_tx("JTDX", true), halt.0);
    assert_eq!(encode_halt_tx("JTDX", false).last(), Some(&0));
    assert_eq!(encode_replay("JTDX"), QtWriter::header(7, "JTDX").0);
    // Nazwa z adresem istnieje tylko w SPLogbook; program dostaje własny identyfikator.
    let label = "JTDX @ 127.0.0.1:50000";
    assert_eq!(encode_replay(label), encode_replay("JTDX"));
    assert_eq!(wire_id("Me @ home"), "Me @ home");
}

#[test]
fn v160_4a_the_same_id_from_two_programs_gets_two_names() {
    let start = Instant::now();
    let (first, second): (SocketAddr, SocketAddr) = (
        "127.0.0.1:50001".parse().unwrap(),
        "127.0.0.1:50002".parse().unwrap(),
    );
    let mut peers = PeerTable::default();
    assert_eq!(peers.label("WSJT-X", first, start), "WSJT-X");
    let other = peers.label("WSJT-X", second, start);
    assert_eq!(other, "WSJT-X @ 127.0.0.1:50002");
    assert_eq!(peers.label("WSJT-X", first, start), "WSJT-X");
    assert_eq!(peers.get("WSJT-X"), Some(first));
    assert_eq!(peers.get(&other), Some(second));
    // Ten sam program słyszany przez pętlę zwrotną i kartę sieciową.
    let lan: SocketAddr = "192.168.1.5:50001".parse().unwrap();
    peers.note_own(lan.ip());
    assert_eq!(peers.label("WSJT-X", lan, start), "WSJT-X");
    assert_eq!(peers.get("WSJT-X"), Some(first));
    // Program uruchomiony ponownie po ciszy wraca do zwykłej nazwy.
    let later = start + Duration::from_secs(61);
    let third: SocketAddr = "127.0.0.1:50003".parse().unwrap();
    assert_eq!(peers.label("WSJT-X", third, later), "WSJT-X");
    assert_eq!(peers.get("WSJT-X"), Some(third));
}

fn decode(id: &str, message: &str) -> WsjtxDecode {
    WsjtxDecode {
        id: id.to_string(),
        is_new: true,
        time_ms: 45_015_000,
        snr: -12,
        delta_time: 0.2,
        delta_freq: 1234,
        mode: "~".to_string(),
        message: message.to_string(),
        low_confidence: false,
        off_air: false,
    }
}

/// Lista operatora bez adresów innych komputerów.
pub(super) fn nobody_else() -> tokio::sync::watch::Receiver<Vec<IpAddr>> {
    tokio::sync::watch::channel(Vec::new()).1
}

struct Link {
    addr: SocketAddr,
    inbox: InboxReceiver,
    out: CommandSender,
    task: tokio::task::JoinHandle<()>,
}

async fn link() -> Link {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = socket.local_addr().unwrap();
    let (tx, inbox) = inbox();
    let (out, out_rx) = commands();
    let task = tokio::spawn(run_link(socket, tx, out_rx, nobody_else(), || {}));
    Link {
        addr,
        inbox,
        out,
        task,
    }
}

impl Link {
    async fn next(&mut self) -> WsjtxMessage {
        tokio::time::timeout(WAIT, async {
            loop {
                if let Some(message) = self.inbox.try_recv() {
                    return message;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap()
    }
}

/// Atrapa programu na losowym porcie pętli zwrotnej.
struct Program(UdpSocket);

impl Program {
    async fn new(link: &Link) -> Self {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        socket.connect(link.addr).await.unwrap();
        Self(socket)
    }

    async fn send(&self, packet: &[u8]) {
        self.0.send(packet).await.unwrap();
    }

    async fn next(&self) -> Vec<u8> {
        let mut buf = [0u8; 1024];
        let len = tokio::time::timeout(WAIT, self.0.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        buf[..len].to_vec()
    }

    async fn silent(&self) -> bool {
        let mut buf = [0u8; 1024];
        tokio::time::timeout(Duration::from_millis(150), self.0.recv(&mut buf))
            .await
            .is_err()
    }
}

/// Dwie instancje o tym samym identyfikatorze: każda raz dostaje `Replay`, a zatrzymanie
/// trafia tylko do wskazanej. Setki pakietów od programów nie wywołują niczego więcej.
#[tokio::test]
async fn v160_4a_commands_reach_only_the_chosen_program_and_replay_is_asked_once() {
    let mut link = link().await;
    let (a, b) = (Program::new(&link).await, Program::new(&link).await);
    a.send(&wsjtx_status("WSJT-X", 0, 15)).await;
    assert_eq!(a.next().await, encode_replay("WSJT-X"));
    assert_eq!(link.next().await.client_id(), "WSJT-X");
    b.send(&wsjtx_status("WSJT-X", 0, 15)).await;
    assert_eq!(b.next().await, encode_replay("WSJT-X"));
    let second = link.next().await.client_id().to_string();
    assert!(second.starts_with("WSJT-X @ 127.0.0.1:"), "{second}");
    for _ in 0..300 {
        a.send(&wsjtx_status("WSJT-X", 0, 15)).await;
        let _ = link.next().await;
        b.send(&QtWriter::header(0, "WSJT-X").0).await;
        let _ = link.next().await;
    }
    assert!(a.silent().await && b.silent().await, "nothing is sent");

    let halt = encode_halt_tx(&second, false);
    assert!(link.out.send(WsjtxOutgoing {
        client_id: second,
        packet: halt.clone(),
    }));
    assert_eq!(b.next().await, halt);
    assert_eq!(wsjtx_id(&halt), "WSJT-X");
    assert!(a.silent().await);

    // Program zamknięty i uruchomiony ponownie jest pytany jeszcze raz.
    a.send(&QtWriter::header(6, "WSJT-X").0).await;
    assert!(matches!(link.next().await, WsjtxMessage::Close { .. }));
    a.send(&wsjtx_status("WSJT-X", 0, 15)).await;
    assert_eq!(a.next().await, encode_replay("WSJT-X"));
    drop(link.out);
    tokio::time::timeout(WAIT, link.task)
        .await
        .unwrap()
        .unwrap();
}

fn wsjtx_id(packet: &[u8]) -> String {
    let mut rdr = Cursor::new(&packet[12..]);
    read_utf8_string(&mut rdr).unwrap()
}

/// Gdy program długo nie czyta pakietów, zatrzymanie nadal wychodzi, a żadna łączność nie ginie.
#[tokio::test]
async fn v160_4a_a_full_inbox_delays_qsos_but_never_the_halt() {
    let mut link = link().await;
    let program = Program::new(&link).await;
    let logged = |number: usize| {
        let record = format!(
            "<CALL:{}>K{number:05}A<BAND:3>20m<MODE:3>FT8<QSO_DATE:8>20261225<TIME_ON:6>120000<EOR>",
            7
        );
        let mut w = QtWriter::header(12, "WSJT-X");
        w.utf8(&record);
        w.0
    };
    let total = MAX_WAITING_OTHER + 20;
    for number in 0..total {
        program.send(&logged(number)).await;
        if number == 0 {
            assert_eq!(program.next().await, encode_replay("WSJT-X"));
        }
        // Atrapa nie zalewa bufora gniazda; bada kolejkę programu, a nie systemu.
        if number % 50 == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let halt = encode_halt_tx("WSJT-X", false);
    assert!(link.out.send(WsjtxOutgoing {
        client_id: "WSJT-X".to_string(),
        packet: halt.clone(),
    }));
    assert_eq!(program.next().await, halt);
    for number in 0..total {
        let WsjtxMessage::QsoLogged { qso, .. } = link.next().await else {
            panic!("{number}");
        };
        assert_eq!(qso.callsign, format!("K{number:05}A"));
    }
}

/// `QSO Logged` zaczęte i skończone 26.12.2026 o 12:00 UTC.
fn logged(call: &str, mode: &str, hz: u64) -> Vec<u8> {
    let mut w = QtWriter::header(5, "WSJT-X");
    let noon = |w: &mut QtWriter| {
        w.0.extend_from_slice(&2_461_401_u64.to_be_bytes());
        w.u32(43_200_000);
        w.u8(1);
    };
    noon(&mut w);
    w.utf8(call);
    w.utf8("FN42");
    w.0.extend_from_slice(&hz.to_be_bytes());
    for text in [mode, "-05", "-12", "50", "", ""] {
        w.utf8(text);
    }
    noon(&mut w);
    w.0
}

/// `Logged ADIF` o tej samej łączności.
fn logged_adif(call: &str, mode: &str, band: &str) -> Vec<u8> {
    let record = format!(
        "<CALL:{}>{call}<BAND:{}>{band}{mode}<QSO_DATE:8>20261226<TIME_ON:6>120000\
         <RST_SENT:3>-05<RST_RCVD:3>-12<TX_PWR:2>50<EOR>",
        call.len(),
        band.len()
    );
    let mut w = QtWriter::header(12, "WSJT-X");
    w.utf8(&record);
    w.0
}

/// Wszystkie QSO, które łącze oddało programowi.
async fn received(packets: &[Vec<u8>]) -> Vec<QsoRecord> {
    let mut link = link().await;
    let program = Program::new(&link).await;
    for packet in packets {
        program.send(packet).await;
    }
    program.send(&QtWriter::header(6, "WSJT-X").0).await;
    let mut qsos = Vec::new();
    let mut closed = false;
    // Po pakiecie `Close` łącze może jeszcze oddać QSO, które czekało na drugi pakiet.
    let quiet = Duration::from_millis(1500);
    while let Ok(message) = tokio::time::timeout(quiet, link.next()).await {
        match message {
            WsjtxMessage::QsoLogged { qso, .. } => qsos.push(*qso),
            WsjtxMessage::Close { .. } => closed = true,
            _ => {}
        }
    }
    assert!(closed);
    qsos
}

/// Program wysyła o jednej łączności dwa pakiety; do dziennika trafia jedno QSO.
#[tokio::test]
async fn v160_7b_two_packets_about_one_contact_are_one_qso() {
    for (mode, adif) in [
        ("FT8", "<MODE:3>FT8"),
        ("FST4", "<MODE:4>MFSK<SUBMODE:4>FST4"),
        ("FST4W", "<MODE:4>MFSK<SUBMODE:5>FST4W"),
        ("FT2", "<MODE:4>MFSK<SUBMODE:3>FT2"),
        ("JT65", "<MODE:4>JT65<SUBMODE:5>JT65A"),
    ] {
        let pair = [
            logged("K1ABC", mode, 14_074_000),
            logged_adif("K1ABC", adif, "20m"),
        ];
        let qsos = received(&pair).await;
        assert_eq!(qsos.len(), 1, "{mode}: {qsos:?}");
        assert_eq!(qsos[0].tx_pwr.as_deref(), Some("50"), "{mode}");
        if mode.starts_with('F') && mode != "FT8" {
            let stored = (qsos[0].mode.as_str(), qsos[0].submode.as_deref());
            assert_eq!(stored, ("MFSK", Some(mode)));
        }
    }
}

/// Bez CAT pierwszy pakiet nie ma częstotliwości: pasmo podaje drugi. Gdy drugi nie przyjdzie,
/// QSO i tak trafia do programu.
#[tokio::test]
async fn v160_7b_a_contact_without_a_frequency_gets_the_band_of_the_second_packet() {
    let first = logged("K1ABC", "FT8", 0);
    let qsos = received(&[first.clone(), logged_adif("K1ABC", "<MODE:3>FT8", "20m")]).await;
    assert_eq!(qsos.len(), 1, "{qsos:?}");
    assert_eq!((qsos[0].band.as_str(), qsos[0].freq), ("20m", None));
    let alone = received(&[first]).await;
    assert_eq!(alone.len(), 1);
}

/// Dwie instancje zapisują QSO naraz, a ich pakiety się przeplatają.
#[tokio::test]
async fn v160_7b_packets_of_two_programs_may_interleave() {
    let ft8 = "<MODE:3>FT8";
    let qsos = received(&[
        logged("K1ABC", "FT8", 14_074_000),
        logged("K2ABC", "FT8", 7_074_000),
        logged_adif("K1ABC", ft8, "20m"),
        logged_adif("K2ABC", ft8, "40m"),
    ])
    .await;
    let calls: Vec<_> = qsos.iter().map(|q| q.callsign.as_str()).collect();
    assert_eq!(calls, ["K1ABC", "K2ABC"]);
}

/// `B22`: z obcego komputera przechodzi tylko QSO, i to z adresem do pytania; dopisany adres
/// działa jak ten komputer.
#[test]
fn v160_7b_packets_from_another_computer_wait_for_the_operator() {
    let now = Instant::now();
    let other: SocketAddr = "192.0.2.7:2237".parse().unwrap();
    let this: SocketAddr = "127.0.0.1:2237".parse().unwrap();
    let heartbeat = || WsjtxMessage::Heartbeat {
        id: "WSJT-X".to_string(),
    };
    let logged = |call: &str| WsjtxMessage::QsoLogged {
        id: "WSJT-X".to_string(),
        qso: Box::new(QsoRecord::new(call, "20m", "FT8")),
        from: None,
    };
    let mut intake = Intake::default();
    assert_eq!(intake.take(heartbeat(), this, &[], now).len(), 1);
    let first = intake.take(heartbeat(), other, &[], now);
    assert!(
        matches!(&first[..], [WsjtxMessage::Stranger { address, .. }] if *address == other.ip())
    );
    let close = WsjtxMessage::Close {
        id: "WSJT-X".to_string(),
    };
    for packet in [heartbeat(), close] {
        assert_eq!(intake.take(packet, other, &[], now).len(), 0);
    }
    assert_eq!(intake.peers.get("WSJT-X"), Some(this));
    for (call, from, trusted, asks) in [
        ("K1ABC", other, vec![], true),
        ("W1AW", this, vec![], false),
        ("K2ABC", other, vec![other.ip()], false),
    ] {
        let messages = intake.take(logged(call), from, &trusted, now);
        let [WsjtxMessage::QsoLogged { from: asked, .. }] = &messages[..] else {
            panic!("{messages:?}");
        };
        assert_eq!(asked.is_some(), asks, "{from}");
    }
}

/// `D-09-MED-03`: instancja usunięta z braku miejsca znika też z okna programu.
#[test]
fn v160_7b_a_forgotten_instance_is_closed_in_the_window_too() {
    let from: SocketAddr = "127.0.0.1:2237".parse().unwrap();
    let start = Instant::now();
    let mut intake = Intake::default();
    let mut open = std::collections::BTreeSet::new();
    for number in 0..500_u32 {
        let now = start + Duration::from_millis(u64::from(number));
        let id = format!("instance {number}");
        for message in intake.take(WsjtxMessage::Heartbeat { id }, from, &[], now) {
            match message {
                WsjtxMessage::Close { id } => assert!(open.remove(&id)),
                other => assert!(open.insert(other.client_id().to_string())),
            }
        }
    }
    assert_eq!(open.len(), MAX_PEERS);
    assert!(open.contains("instance 499"));
}

/// QSO, które przeszły dalej: znak, pasmo i czy trzeba o nie zapytać.
fn passed(messages: Vec<WsjtxMessage>) -> Vec<(String, String, bool)> {
    let qsos = messages.into_iter().filter_map(|message| match message {
        WsjtxMessage::QsoLogged { qso, from, .. } => Some((qso.callsign, qso.band, from.is_some())),
        _ => None,
    });
    qsos.collect()
}

/// `RG-2-HIGH-01`: pakiet z obcego komputera nie podaje pasma własnemu QSO i go nie usuwa.
#[test]
fn v160_7c_a_stranger_never_changes_or_removes_an_own_contact() {
    let now = Instant::now();
    let other: SocketAddr = "192.0.2.7:2237".parse().unwrap();
    let this: SocketAddr = "127.0.0.1:2237".parse().unwrap();
    let ft8 = "<MODE:3>FT8";
    let mut take = {
        let mut intake = Intake::default();
        move |packet: &[u8], from| {
            passed(intake.take(parse_packet(packet).unwrap(), from, &[], now))
        }
    };
    let own = |band: &str| vec![("K1ABC".to_string(), band.to_string(), false)];
    let foreign = |call: &str| vec![(call.to_string(), "160m".to_string(), true)];

    assert_eq!(take(&logged("K1ABC", "FT8", 0), this), []);
    let forged = logged_adif("K1ABC", ft8, "160m");
    assert_eq!(take(&forged, other), foreign("K1ABC"));
    let twin = logged_adif("K1ABC", ft8, "20m");
    assert_eq!(take(&twin, this), own("20m"));

    let forged = logged_adif("K2ABC", ft8, "160m");
    assert_eq!(take(&forged, other), foreign("K2ABC"));
    let real = logged("K2ABC", "FT8", 1_840_000);
    let real = take(&real, this);
    assert_eq!(real, [("K2ABC".to_string(), "160m".to_string(), false)]);
}

/// `RD-2-HIGH-02`: dwa programy bez CAT zapisują tę samą stację w tej samej minucie na dwóch
/// pasmach. Zostają oba QSO, każde ze swoim pasmem.
#[test]
fn v160_7c_two_programs_keep_their_own_contacts_and_bands() {
    let now = Instant::now();
    let ft8 = "<MODE:3>FT8";
    let programs: [SocketAddr; 2] =
        ["127.0.0.1:2301", "127.0.0.1:2302"].map(|a| a.parse().unwrap());
    for second_call in ["K1ABC", "K2ABC"] {
        for first_hz in [0, 14_074_000] {
            let mut intake = Intake::default();
            let mut qsos = Vec::new();
            for (program, packet) in [
                (0, logged("K1ABC", "FT8", first_hz)),
                (1, logged(second_call, "FT8", 0)),
                (0, logged_adif("K1ABC", ft8, "20m")),
                (1, logged_adif(second_call, ft8, "40m")),
            ] {
                let message = parse_packet(&packet).unwrap();
                qsos.extend(passed(intake.take(message, programs[program], &[], now)));
            }
            qsos.sort_by(|a, b| a.1.cmp(&b.1));
            let expected = [("K1ABC", "20m"), (second_call, "40m")]
                .map(|(call, band)| (call.to_string(), band.to_string(), false));
            assert_eq!(qsos, expected, "{first_hz}");
        }
    }
}
