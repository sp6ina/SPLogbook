# PSK Reporter — official contract register (current as of 2026-12-25)

Status: **CURRENT** — established for `v1.6.0` gate `3A`, corrected in `3A.1` and `3B`.
Purpose: the single place that records *what the service documents* and what SPLogbook does with
it, so that no code change relies on memory, on another program or on a guess.

Source: https://pskreporter.info/pskdev.html ("PSKReporter - Developer Information"), read on
2026-12-25. During the gate nothing was sent to the service: no query, no report and no test
packet. The code was tested against local servers and the examples of the page.

---

## 1. Asking who hears the station (reception)

| Item | Documented | SPLogbook |
|---|---|---|
| Address | `https://retrieve.pskreporter.info/query` | the same, HTTPS, no redirects |
| Callsign | `senderCallsign` | the callsign of the station profile |
| Time range | `flowStartSeconds`, at most 24 hours | the last 24 hours, later only new records |
| Records only | `rronly` | set |
| Continuation | `lastseqno` | kept in memory for each callsign |
| Contact | `appcontact` | the contact address of the program, never of the operator |
| Interval | no more often than once every five minutes | at least 5 minutes plus a random delay; kept in a file, so a restart, a change of the callsign, clicks and a moved clock do not shorten it |
| When to ask | five minutes after a transmission | automatically only after the station transmitted, or with **Check now** |

Asking is **off by default**, because the query contains the callsign of the operator. A setting of
older versions (`psk_reporter_enabled`) belonged to a function that never sent anything; it is
ignored and is not treated as consent.

## 2. Reporting own QSOs (sending)

| Item | Documented | SPLogbook |
|---|---|---|
| Address | `report.pskreporter.info`, UDP port 4739 | the same |
| Format | IPFIX with record format descriptors | own encoder; the complete 172-byte example of the page is a test |
| Rate | at most one packet every five minutes, not tied to the system clock | at least 5 minutes plus a random delay; the first packet waits at least one minute |
| Repeats | the same callsign ideally once per hour | once per hour and band |
| Descriptors | in the first three packets, then once per hour | the same |
| Source port and identifier | constant in a session | constant until the program is closed |
| Sequence number | counts reports, not packets | the same |
| `informationSource` | `1` automatic, `2` from a log (QSO), `3` other manual entry; `0x80` = test | `2`; a test packet `0x82` |
| `senderLocator` | highly desirable for a QSO | only a locator typed by the operator, never one from a callbook or a country file |
| `sNR`, `iMD` | optional | never sent: `599` is not a measurement |
| Frequency | four bytes, up to about 4 GHz; five bytes possible | four bytes; a QSO above that range is not reported |
| Text | variable length | at most 254 bytes |

**The answer.** The service does not answer a packet. The program therefore says *sent* and never
*accepted*.

### Which QSOs are reported

Only a QSO that the operator saves by hand in the entry form or in the contest window, at most 10
minutes after its time, with a known frequency, in CW, SSB or AM. Three modes have their own switches,
off by default and with a warning:

- **FM**, because most FM contacts go through a repeater, and then the repeater is heard, not the
  station. It is meant for direct contacts only.
- **RTTY** and **PSK**, because a decoding program may already report them.

Switching one of them off withdraws the waiting reports of that mode at once; the others stay.

A radio adds the sideband or the filter to the name of the mode. `CW-U`, `CW-R`, `CWR`, `FM-N` or
`AM-N` are therefore reported as CW, FM and AM, by the same function that compares a spot with the log
(`core::qso::station_mode`). A data variant (`USB-D`, `AM-D`, `DATA-U`, `PKTUSB`, `DIGU`) is not
phone and is not reported.

Never reported: QSOs from WSJT-X, JTDX and JS8Call and all their modes, ADIF imports, LAN, the REST
API, plugins, spots, edits, undone and restored QSOs, digital voice, QSOs with an unknown, default or
band-centre frequency, QSOs on the frequencies of the next section. An edited or deleted QSO
that still waits in the queue is withdrawn. Changing the callsign of the station, switching the
function off or closing the program clears the queue.

### Repeaters and satellites

A report says that the station itself was heard. The entry form and the contest window do not ask
whether a contact went through a repeater or a satellite and do not save `SAT_NAME` or `PROP_MODE`, so
the program decides by the mode and the frequency. The tab shows the reason when a QSO is not reported.

These frequencies are not reported in any mode, also after FM is switched on. The limits belong to the
segments. The table is `src/core/relay_frequencies.rs`; its source is the IARU Region 1 band plans for
[HF](https://www.iaru-r1.org/wp-content/uploads/2021/06/hf_r1_bandplan.pdf),
[VHF](https://www.iaru-r1.org/wp-content/uploads/2020/12/VHF-Bandplan.pdf) and
[UHF](https://www.iaru-r1.org/wp-content/uploads/2021/03/UHF-Bandplan.pdf), read on 2026-12-25.

| Band | Satellites and space communication | FM repeaters |
|---|---|---|
| 10 m | 29 300–29 510 kHz | 29 520–29 590 kHz, 29 610 kHz (a 6 kHz channel: 29 607–29 613 kHz), 29 620–29 700 kHz |
| 2 m | 144.000–144.025, 145.194–145.206, 145.794–146.000 MHz | 144.975–145.194, 145.575–145.7935 MHz |
| 70 cm | 435–438 MHz | not in the table |
| 23 cm | 1260–1270 MHz | not in the table |
| 13 cm | 2400–2450 MHz | not in the table |

**What the program does not know.** Outside this table it cannot tell whether a contact went through a
repeater or a satellite. The repeater segments of 6 m, 70 cm and 23 cm are mixed with other use and
differ between countries, so only the FM switch, off by default, keeps such contacts out. The same table
is used outside Region 1: it rather leaves out a good report than sends a false one.

A record that names the path itself, with a satellite name or with `PROP_MODE` `SAT`, `RPT`, `ECH`,
`IRL` or `INTERNET` (ADIF 3.1.8, in any letter case), is not reported either.

### Consent

Sending is **off by default**. The tab shows the callsign, the locator (four or six characters), the
program name and the data of the last QSO before the switch is turned on. Later it shows the queue
and the time of the next packet.

## 3. Test packet

| Item | Documented | SPLogbook |
|---|---|---|
| Address | `pskreporter.info`, UDP port 14739 | only on a click, at most once every 5 minutes |
| Content | — | one made-up report with the callsign of the station, bit `0x80` set |
| Result | page "packet analysis" | the program shows the address of the page |

## 4. Open points

- "Field Notes" say that `informationSource` "really must be set to the value 1" for a normal record
  and that a record with `2` is "marked specially" as a QSO. SPLogbook sends `2`, because its records
  are QSOs and not automatic decodes.
- The real service has not received a packet from this version. The first check is the test packet,
  sent by the operator.
- The hourly limit for a repeated callsign is kept in memory: after a restart the same station can be
  reported again, but not sooner than the five-minute interval allows.
