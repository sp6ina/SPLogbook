# Digital mode programs — contract register (current as of 2026-12-25)

Status: **CURRENT** — established for `v1.6.0` gate `4A`.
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
