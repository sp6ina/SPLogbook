# PSK Reporter — official contract register (current as of 2026-12-25)

Status: **CURRENT** — established for `v1.6.0` gate `3A`.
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
minutes after its time, with a known frequency, on CW or phone. RTTY and PSK have a separate switch
with a warning, because a decoding program may already report them.

Never reported: QSOs from WSJT-X, JTDX and JS8Call and all their modes, ADIF imports, LAN, the REST
API, plugins, spots, edits, undone and restored QSOs, digital voice, satellite, repeater and
internet contacts, QSOs with an unknown, default or band-centre frequency. An edited or deleted QSO
that still waits in the queue is withdrawn. Changing the callsign of the station, switching the
function off or closing the program clears the queue.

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
