# Digital mode programs — contract register (current as of 2027-01-01)

Status: **CURRENT** — established for `v1.6.0` gate `4A`, extended in gate `7B` (section 2.7, limits).
Purpose: the single place that records *what WSJT-X, JTDX, JS8Call and FLDigi really send and
accept* and what SPLogbook does with it, so that no code change relies on memory, on another
program or on a guess.

The facts were read in the published source code of the programs on 2026-12-25; no code was copied.
**Nothing was tested with the real programs.** The tests use local stand-ins on random loopback
ports, and their frames are built from the sources below. They are not recordings.

---

## 1. JS8Call

Sources: [`MessageServer.cpp`](https://raw.githubusercontent.com/js8call/js8call/main/MessageServer.cpp),
[`mainwindow.cpp`](https://raw.githubusercontent.com/js8call/js8call/main/mainwindow.cpp),
[`Configuration.cpp`](https://raw.githubusercontent.com/js8call/js8call/main/Configuration.cpp),
[`Configuration.ui`](https://raw.githubusercontent.com/js8call/js8call/main/Configuration.ui)
("older version" below), and JS8Call-improved
([`networkMessage.cpp`](https://raw.githubusercontent.com/JS8Call-improved/JS8Call-improved/master/JS8_Mainwindow/networkMessage.cpp),
[`docs/API.md`](https://github.com/JS8Call-improved/JS8Call-improved/blob/master/docs/API.md),
"newer version", API 3.0 / 3.1).

### 1.1 Connection

| Item | In the source | SPLogbook |
|---|---|---|
| Transport | TCP server of JS8Call, default port `2442`, one JSON object per line. Port `2242` is the UDP port | TCP client, off by default |
| Settings in JS8Call | `Enable TCP Server API` (off by default) and `Accept TCP Requests`; without the second one questions are ignored | the settings tab names both when there is no answer |
| Number of clients | `TCP Max Connections`, default **1**; the next client gets `API.ERROR` "Connections Full" and is disconnected | clear message, next attempt after 30 s. The client listens for a moment before it asks, because a question sent to a socket that is being closed would destroy the unread reason |
| Name that cannot be resolved | — | an error; the program connects to nothing (earlier versions connected to `127.0.0.1` without a word) |
| Retries | — | 0.5, 1, 2, 5, then every 10 s; received data starts the count again |
| Line length | — | 64 KiB; a longer line ends the connection, a line that is not JSON or not UTF-8 is skipped |
| Field length | — | a callsign longer than 32 bytes or a locator longer than 16 bytes is not used |
| Waiting for the window | — | 256 states (older ones are skipped, the newest one always arrives) and 1000 QSOs (then receiving waits, no QSO is lost) |
| JS8Call on another computer | no password | its QSOs wait for the operator, as in section 2.7 |

### 1.2 Messages

* An answer repeats the `_ID` of the question. JS8Call delivers to TCP clients only messages with an
  `_ID` it knows or with `_ID` ≤ 0. The status that JS8Call sends by itself has another identifier, so
  it **does not reach TCP clients**. SPLogbook asks for the frequency every 10 s and also takes `DIAL`
  from received messages.
* An unknown question has no answer. SPLogbook waits 5 s and then shows "unknown".
* After connecting SPLogbook asks `STATION.GET_CALLSIGN`, `STATION.GET_GRID`, `RIG.GET_FREQ` and
  `STATION.VERSION`. Only the newer version knows the last one.
* `RIG.FREQ` and `STATION.STATUS`: `FREQ` is `DIAL` + `OFFSET`. SPLogbook uses `DIAL`, and
  `FREQ` − `OFFSET` only when `DIAL` is missing.
* `STATION.CLOSING` (newer version): JS8Call is being closed.

### 1.3 `LOG.QSO`

Sent when the operator saves a QSO in JS8Call. `value` is an ADIF record **without** `<EOR>`; `params`:

| Field | Meaning | In the log |
|---|---|---|
| `CALL`, `GRID`, `NAME`, `COMMENTS` | the other station | callsign (required), locator, name, comment |
| `UTC.ON`, `UTC.OFF` | milliseconds since 1970 | date, start and end time |
| `RPT.SENT`, `RPT.RECV` | text such as `-07` | reports; a missing report stays **empty** |
| `FREQ` | dial **plus** audio offset, Hz | frequency and band |
| `MODE`, `SUBMODE` | `MFSK`, `JS8` | mode `JS8` (ADIF export writes `MFSK` / `JS8`) |
| `STATION.OP`, `STATION.CALL`, `STATION.GRID` | the operator's side | operator, station callsign, own locator |

A field missing in `params` is taken from the ADIF record when the record is about the same callsign.
The older names `QSO_DATE`, `TIME_ON`, `RST_SENT`, `RST_RCVD` and `SNR`, which earlier versions of
SPLogbook read, are still accepted. Without any time the moment of receipt is used, because the
message is sent at the moment of saving.

### 1.4 Window: messages and stations

* Messages come from `RX.DIRECTED`, which JS8Call has already put together. The older version repeats
  the header `FROM: TO CMD` in `TEXT`, the newer one gives the body only; both give the same message.
  `♢` marks the received end. A heartbeat updates the station and is not a message.
* At most 300 messages and 300 stations are kept in memory; the oldest leaves first. Nothing is saved.
* At most 1000 events wait for the window. More are dropped with an entry in the program log.
* Spots of the stations heard (off by default) are automatic reports with the frequency from the message.

### 1.5 Commands

| Command | In the source | SPLogbook |
|---|---|---|
| `TX.SET_TEXT` | ignored without a word when a message is queued; `TX.TEXT` answers with what the box really holds | compares the answer with the text and says what is in the box |
| `TX.SEND_MESSAGE` | queued, no answer. JS8Call transmits by itself only with Auto Reply on or for heartbeats, acknowledgements and high priority; otherwise the text waits in the box | needs consent and a loopback address; asks `TX.GET_TEXT` once after 2 s and says whether the text waits, was queued or transmitting has started |
| `STATION.SEND_HB` | API 3.0, one heartbeat at once | only when `STATION.CONFIG` reports `CAN_HB`; one per click |
| `RIG.TX_HALT` | API 3.0 | always allowed; the older version gets no command and the operator is told to stop in JS8Call |
| `STATION.GET_CONFIG`, `RIG.GET_PTT` | API 3.0 | read every 10 s and 2 s; Auto Reply and the repeated heartbeat are shown and never changed |

* A command that cannot be written at once is lost with a clear result. Nothing waits for a new
  connection and nothing is repeated. When the connection breaks after writing, the result is "not
  known whether it was sent".
* The alphabet is A–Z, 0–9, space and `. - + ? ! " /`. Other characters are shown before sending.

---

## 2. WSJT-X and JTDX

Sources: WSJT-X 2.7.0
([`NetworkMessage.hpp`](https://sources.debian.org/data/main/w/wsjtx/2.7.0+repack-1/Network/NetworkMessage.hpp),
[`MessageClient.cpp`](https://sources.debian.org/data/main/w/wsjtx/2.7.0+repack-1/Network/MessageClient.cpp),
[`mainwindow.cpp`](https://sources.debian.org/data/main/w/wsjtx/2.7.0+repack-1/widgets/mainwindow.cpp),
[`Configuration.ui`](https://sources.debian.org/data/main/w/wsjtx/2.7.0+repack-1/Configuration.ui)) and JTDX 2.2.159
([`NetworkMessage.hpp`](https://sources.debian.org/data/main/j/jtdx/2.2.159+improved-3/NetworkMessage.hpp),
[`MessageClient.cpp`](https://sources.debian.org/data/main/j/jtdx/2.2.159+improved-3/MessageClient.cpp),
[`mainwindow.cpp`](https://sources.debian.org/data/main/j/jtdx/2.2.159+improved-3/mainwindow.cpp),
[`mainwindow.ui`](https://sources.debian.org/data/main/j/jtdx/2.2.159+improved-3/mainwindow.ui)).

### 2.1 `Status` (type 1)

The fields up to the DX grid are the same in both programs. The rest differs:

| Order after the DX grid | WSJT-X | JTDX |
|---|---|---|
| 1 | Tx watchdog (bool) | Tx watchdog (bool) |
| 2 | sub-mode (utf8) | sub-mode (utf8) |
| 3 | fast mode (bool) | fast mode (bool) |
| 4 | **special operation** (quint8: 0 none, 1 NA VHF, 2 EU VHF, 3 Field Day, 4 RTTY RU, 5 WW DIGI, 6 Fox, 7 Hound, 8 ARRL Digi) | **Tx first** (bool) |
| 5–8 | frequency tolerance and T/R period (quint32, `0xffffffff` = not applicable), configuration name, Tx message (utf8) | — |

The fourth field has the same place and the same size, so the program is recognised by its identifier
(`WSJT-X…`, `JTDX…`). `Tx first` is never read as a contest mode. A program with another identifier
that ends the packet at this byte leaves both values unknown; a longer packet is read as WSJT-X.
A shorter packet leaves the missing fields unknown, extra bytes at the end are skipped.

### 2.2 Commands sent by SPLogbook

| Type | Command | When it is sent | Can it start a transmission |
|---|---|---|---|
| 4 | **Reply** | one click on "Reply" = one packet; a held Enter counts once | **yes** |
| 7 | Replay | once, after the first packet of an instance | no |
| 8 | HaltTx | button, Command Palette, shortcut | no, it stops one |
| 13 | HighlightCallsign | marks in Band Activity | no |

* WSJT-X ignores **every** incoming command, HaltTx and Replay included, unless `Accept UDP requests`
  is on (Settings → Reporting). JTDX has the same option for HaltTx and Reply, and also the menu
  `Accept UDP Reply messages` with three levels: CQ/QRZ, also 73/RR73, any message.
* Reply works only when the exact line is still in the Band Activity window. It sets the station; the
  transmission is switched on only with `Double-click on call sets Tx enable` (Settings → General).
* There is no confirmation. SPLogbook follows the next `Status` packets of the same instance:
  accepted (the station is set and Tx is enabled), transmitting, station set without transmitting
  (after 1.5 s), no reaction (after 4 s). The last two say what to check.
* HaltTx with `false` stops at once, with `true` it only switches Enable Tx off, so the current message
  ends. SPLogbook warns when Tx is still enabled after 4 s.
* A command goes only to the exact address of one instance, never to a multicast group. Two running
  programs with the same identifier are two instances; the second one is shown with its address.
* A Reply is refused, with the reason, while SPLogbook transmits or does not know the state of the
  transmitter. HaltTx never depends on any setting or state.

### 2.3 Queues

| Queue | Limit | When it is full |
|---|---|---|
| received decodes | 2000 | the oldest decode is lost |
| other received packets | 1000 | a newer state replaces an unread older one of the same instance; if that is not enough, receiving waits. A logged QSO and Close are never lost |
| commands | 2000 | the command is refused and the operator is told |
| HaltTx | 256, separate | goes before every other command and removes a waiting Reply to the same instance |

Decodes sent again after Replay have `New = false`. They only fill the list: no alert, no spot, no
plugin hook.

### 2.4 Station list

* One row per station, instance and band, at most 1000 rows; the station heard longest ago leaves first.
  A row leaves after 1 to 60 minutes of silence (default 5). `Clear` empties the "Decodes" view only.
* The rating is the one shown on cluster spots. A locator is used only when it was received in a
  message; `RR73` is never a locator. A grid square is "new" only for the band of the instance and only
  after the log is loaded.
* `CQ NA`, `CQ DX`, `CQ JA` and similar are compared with the operator's own country and continent. Words
  that are not places (`TEST`, `POTA`) and US states are not judged.
* "Reply" answers the last CQ or QRZ line of that station, also when newer decodes moved the list.
* The eQSL AG list is `AGMemberListDated.txt` from `www.eqsl.cc`: the first line gives the date of the
  list, every other line a callsign and the date of the last upload. The undated file of the same
  service was several weeks old when it was checked.

### 2.5 "To call" list

* At most 100 stations, chosen by the operator only, kept until the program closes and never saved.
* A station can be called when its last line is a CQ or QRZ and that line is from the current period or
  one of the two before it. The period is `Tr Period` from `Status`, or 15 s for FT8 and 7.5 s for FT4.
* One click, key press or palette command sends at most one `Reply`; a held key counts once. The keyboard
  and palette commands work only while the list is on the screen, so the callsign has been shown.
* When the instance transmits, has Tx enabled with a callsign in `DX call`, or that station is calling the
  operator, the first click only asks. Fox has its own queue in WSJT-X, so the list is read-only there.

### 2.6 Grid squares on the maps

* Only locators received in messages count. A callsign prefix never makes a square and `RR73` is not one.
* A square keeps the stations heard in the chosen time; the numbers are limited and the oldest leave
  first. The shapes are rebuilt after a change of data, settings or view, not in every frame.
* Squares worked and confirmed come from the log of the active journal for the chosen band. In the far
  view squares are joined into two-letter fields.

---

### 2.7 Programs on another computer

WSJT-X and JTDX have no password, and with multicast every computer in the local network can send the
same packets.

* Everything is accepted from the computer that runs SPLogbook, also when a packet comes through its
  network card. An address is "this computer" when a socket can be opened on it.
* Another address is accepted after the operator adds it to the list in the WSJT-X settings.
* A QSO from an address that is not on the list is kept and the program asks: accept (the waiting QSOs
  are saved and the address is added to the list) or refuse (until the program is closed). At most 200
  QSOs from each of 8 addresses wait; the question shows how many did not fit.
* All other packets from such an address are skipped, and the WSJT-X window says so. They do not
  create an instance, take over an existing one or receive commands.
* The sender address of a UDP packet can be forged. The list protects against mistakes and against
  another station in the club network; it does not replace a firewall.
* The list of instances in the window has the same limit as the list of addresses (64): an instance
  that leaves the second one is removed from the first.

## 3. FLDigi

Sources: FLDigi 4.2.13
([`xmlrpc.cxx`](https://sources.debian.org/data/main/f/fldigi/4.2.13-1/src/misc/xmlrpc.cxx),
[`xmlrpc_log.cxx`](https://sources.debian.org/data/main/f/fldigi/4.2.13-1/src/logbook/xmlrpc_log.cxx),
[`logsupport.cxx`](https://sources.debian.org/data/main/f/fldigi/4.2.13-1/src/logbook/logsupport.cxx),
[`adif_io.cxx`](https://sources.debian.org/data/main/f/fldigi/4.2.13-1/src/logbook/adif_io.cxx)).

### 3.1 Reading the state (XML-RPC)

* Default address `127.0.0.1:7362`, off by default. One reading a second; without an answer the pause
  grows up to 30 s.
* The client can call only the methods on its fixed list: `fldigi.version`, `main.get_frequency`,
  `main.get_trx_status`, `modem.get_name`, the `log.get_*` fields, and the existing `main.set_frequency`
  and `main.rx` (back to receiving). Methods that transmit, tune, run
  a macro or add transmit text are not in the program, and a request to transmit is refused.
* A field that could not be read is missing. It is never replaced by a default value.
* A connection error, a timeout or an HTTP code other than 2xx ends the reading as "not connected". So
  does an answer in which no field could be read, because another server may use this port. A refusal
  of one method is still an answer of FLDigi.

### 3.2 Saved contacts (UDP)

* FLDigi can send every saved contact as one ADIF record ending with `<EOR>`, by default to
  `127.0.0.1:9876`. It is off by default in both programs. It was chosen instead of comparing the entry
  fields, because it is sent exactly when the operator saves the contact and has the fields of the record.
* The record holds only the fields ticked in the FLDigi settings. `TIME_OFF` of this version repeats
  `TIME_ON`, so an end time equal to the start is not stored. The test datagram of FLDigi is ignored.
* A change of another FLDigi setting keeps the open port, so no contact is lost in between.
* SPLogbook listens on `127.0.0.1` only. A record without a callsign, a date or a time is not a
  contact: it is not stored, and the program says so. The contact is also written to the log of FLDigi;
  SPLogbook does not change that log.
* `MODE` and `SUBMODE` go through one table to the common mode names of the program, and from there to
  ADIF 3.1.8 names on export.
