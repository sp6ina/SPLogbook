# QRZ, Club Log, Wavelog and Cloudlog — service contract register

Status: **CURRENT** (read on 2026-12-25, `v1.6.0` gate #4, order 4B)
Purpose: what each service documents, how sure we are, and what SPLogbook does about the gaps.
LoTW and eQSL are in [LOTW_EQSL_CONTRACT.md](LOTW_EQSL_CONTRACT.md).

No account was used, no login was attempted and nothing was sent to or read from any of these
services. All tests talk to doubles on `127.0.0.1`. The doubles are written from the descriptions
below; **they are not recordings of real answers**.

Confidence levels:

| Level | Meaning |
|---|---|
| **A** | description published by the service |
| **B** | source code or live test of another program, or the server's own source code |
| **C** | not established; SPLogbook takes the careful path described next to it |

---

## 1. Rules common to all services

* One request per attempt, no redirects, the size of every answer is limited.
* Outcomes of an upload: accepted, already there, rejected, suspend the service, too early, not
  sent, mixed batch, **unknown**. An unknown outcome is repeated by the queue only when the service
  recognises duplicates (table below), at most 5 times; otherwise the operator decides.
* 401 and 403 suspend the service after exactly one request until the operator changes the login
  details or presses "Resume". 429 waits for the whole `Retry-After` (30 seconds to one hour when it
  is missing, never longer than a day).
* A QSO corrected after its attempt has started is never shown as simply "sent": the service got the
  old text, so the QSO is marked "changed after sending". The correction leaves a trace in the queue
  item in the same transaction as the QSO, so it also survives a crash. Only a change of the content
  counts, not a confirmation, a mark of sending or a local field.
* After an unknown result the service may hold the old text. A later "already there", or the
  operator's "treat as sent", therefore marks a QSO corrected in the meantime as changed; a later
  "accepted" does not, because then the new text has been taken.
* A refusal of the old text does not concern the corrected one: the QSO goes back to the queue.
* "Do not send" is `I` for LoTW and eQSL (there `N` is the default and means "not sent yet") and `N` for
  all other services. The same rule holds for the choice of QSOs, a live save, sending again, the file
  with the whole log and the moment just before sending. Set for a QSO that already waits, it takes
  the QSO out of the queue without sending. A request already on its way cannot be called back; an
  unknown result stays for the operator.
* A marker of an incremental download moves only after everything read has been stored.
* Secrets live in the system keyring. They are cut out of every error text, also when a service sends
  them back written as in an address, in HTML or in JSON, and are never written to
  the log, the queue, `confirmations.json` or the QSO history.
* An answer in an unknown form is an error message, never "0 results".

| Service | Recognises duplicates | Level | QSOs in one request | Gap between requests |
|---|---|---|---|---|
| LoTW (TQSL) | yes | A | 500 | 5 s |
| eQSL | yes (`Warning: … Duplicate`) | A | 250 | 5 s |
| Club Log, token | yes (`duplicate`) | A | 100 | 5 s |
| Club Log, older way | yes | B | 5000 (file) | 5 s |
| QRZ | yes (`REASON=… duplicate`) | B | 1 | 1 s |
| HamQTH, HRDLog | not established | C | 1 | 1 s |
| Wavelog | yes, by callsign, minute, band, mode and station; the queue does not repeat an unknown result, it only splits a mixed batch | B | 50 after the connection check | 0.25 s |
| Cloudlog, or a server that was not recognised | not established | C | 1 | 0.25 s |

---

## 2. QRZ Logbook

Address: `https://logbook.qrz.com/api` (form POST with `KEY` and `ACTION`).

The page with the official description (`https://www.qrz.com/docs/logbook/QRZLogbookAPI.html`)
refuses automated reading, so it was **not** read. Everything here is level **B** or **C**.

| Fact | Level | Source |
|---|---|---|
| `FETCH` needs a paid subscription | B | search results that quote the description |
| options are separated by commas in one `OPTION` | B | [qrz-mcp issue 9](https://github.com/qso-graph/qrz-mcp/issues/9), [PR 13](https://github.com/qso-graph/qrz-mcp/pull/13) |
| `MAX:250,AFTERLOGID:n` pages by record number, oldest first; the end is a page shorter than `MAX` | B | same |
| `STATUS:CONFIRMED` selects confirmed QSOs, `MAX:0` only counts | B | [Log4OM forum](https://forum.log4om.com/viewtopic.php?p=41439), [second thread](https://forum.log4om.com/viewtopic.php?p=45470), [qspylib](https://qspylib.readthedocs.io/en/latest/_modules/qspylib/qrz.html), [k0swe/qrz-logbook](https://github.com/k0swe/qrz-logbook) |
| `ADIF` is the last field and takes the rest of the body; only the tag marks are encoded (`&lt;call:6&gt;`), and lengths count characters | B | qrz-mcp, as above |
| `APP_QRZLOG_STATUS` = `C` is a confirmation, dated `APP_QRZLOG_QSLDATE` | B | [Wavelog source](https://raw.githubusercontent.com/wavelog/wavelog/master/application/controllers/Qrz.php) |
| a duplicate on `INSERT` is `RESULT=FAIL` with `REASON=Unable to add QSO to database: duplicate` | B | same |
| whether `MODSINCE` reports a changed confirmation status | **C** | one author gave it up for this reason |
| meaning of `RESULT=AUTH`, request limits | **C** | — |

What SPLogbook does:

* **Uploads one QSO per `INSERT`.** `OPTION=REPLACE` is sent only on a separate command for one QSO.
* **Confirmations are always read in full** with `STATUS:CONFIRMED`, because `MODSINCE` cannot be
  trusted to show a late confirmation. Cost: one request per 250 confirmed QSOs with a one-second
  pause. A log of 200,000 QSOs of which 30% are confirmed takes about 240 requests, some 5 to 10
  minutes. "Compare with QRZ" reads everything: about 800 requests for 200,000 QSOs.
* The read stops with an error when the record number does not grow, after 4000 pages, after two
  hours, or when a page is over 8 MiB. Nothing is stored in these cases.
* A confirmation is stored as `QRZCOM_QSO_DOWNLOAD_STATUS` and `QRZCOM_QSO_DOWNLOAD_DATE`
  (ADIF 3.1.8). It never counts for an award, because ARRL and CQ do not accept it.
* `RESULT=AUTH` is treated as a refusal: the service is suspended.

---

## 3. Club Log

Description: [REST API v1](https://clublog.org/support/knowledgebase/rest-api/access-and-limits/getting-started/),
[list of operations](https://clublog.org/support/knowledgebase/rest-api/for-llms/club-log-api-information-for-llms/),
[live QSOs](https://clublog.org/support/knowledgebase/rest-api/uploads-and-adif/how-to-upload-qsos-in-real-time/),
[whole files](https://clublog.org/support/knowledgebase/rest-api/uploads-and-adif/how-to-upload-batches-of-qsos-directly-into-club-log/),
[IP bans](https://clublog.org/support/knowledgebase/rest-api/access-and-limits/ip-address-bans/),
[limits](https://clublog.org/support/knowledgebase/rest-api/access-and-limits/excessive-api-usage/).
Level **A** unless stated. The detailed OpenAPI reference needs a login and was **not** read.

* Base `https://clublog.org/api/v1`, header `Authorization: Bearer cl_…`. The user creates the token
  in the account settings; it expires after half a year without use.
* `User-Agent: Program/version (CALLSIGN)` is mandatory, with the callsign of the account that owns
  the token. SPLogbook sends it **only to Club Log** and only with the callsign typed by the
  operator; without it nothing is sent.
* `POST /qso`: 201 `created`, 200 `duplicate` or `updated`, 422 rejected.
  `POST /qso/batch`: up to 100 QSOs with a result for each.
  `POST /logs/{call}/uploads`: a file, answer 202, then questions at least 5 seconds apart; the same
  file within 3 days is 409. A token marked as a test token stores nothing; SPLogbook says so and
  suspends the service instead of marking the QSOs as sent.
* The description of the file upload has an option that erases the log first. **It does not occur in
  our code**, and the guard `v160_4b_clublog_code_never_asks_to_clear_the_log` keeps it that way.
* Limits: 60 requests a minute; 500 general requests and 10,000 QSO uploads a UTC day. One counter in
  the program is shared by the queue, the downloads and the file upload. It also follows
  `X-RateLimit-*` and `Retry-After`. 444 (closed without a body), like 401 and 403, stops every request
  until the operator changes the login details or presses "Resume".
* `GET /logs/{call}/matches` and `/oqrs-matches`: `since`, `limit`, `cursor`. The end is a missing
  `next_cursor`; a short page is not the end.

| Not established | What SPLogbook does |
|---|---|
| names of the fields in `matches` rows (**C**) | accepts several likely names; a row that cannot be read makes the whole answer "unknown form" |
| whether an edited QSO replaces the old one (**C**) | sends it again and stores what the server answered; an edited callsign leaves the old QSO in Club Log |
| whether a QSO that is absent from `matches` is absent from the other log (**C**) | the program never says "not in the other station's log" |
| end date of `putlogs.php` (**C**) | the older way keeps working for those who use it; nothing is switched by itself |

A match means "the QSO is in the other station's log". **It is not a confirmation**: it is kept in
`APP_SPLOGBOOK_CLUBLOG_MATCH`, sets no `*_RCVD` field and counts for no award. A card request (OQRS) is
only a request. The list of matches is always read from the beginning; when a limit interrupts it,
the next download continues from the same page.

---

## 4. Wavelog and Cloudlog

Sources (level **B**, the servers' own code, read 2026-12-25):
[Wavelog API description](https://docs.wavelog.org/developer/api/),
[Wavelog `Api.php`](https://raw.githubusercontent.com/wavelog/wavelog/master/application/controllers/Api.php),
[Cloudlog `Api.php`](https://raw.githubusercontent.com/magicbug/Cloudlog/master/application/controllers/Api.php).
A server run by the operator can be older than this code.

| Operation | Wavelog | Cloudlog |
|---|---|---|
| `GET api/auth/{key}` | XML with `Valid` and the rights `r` or `rw` | same |
| `GET api/station_info/{key}` | list of station profiles | same |
| `POST api/version` | since 2.0 | absent |
| `POST api/qso` | 201 `created`; 400 `abort` when **any** QSO is bad or a duplicate, although the good ones **are stored**; 401 key or profile, 403 read-only key | 201 `created`, `messages` for failed records; 401 also for another callsign, with the **earlier QSOs of the batch already stored** |
| `POST api/get_contacts_adif` | yes, by record number | not confirmed |

What SPLogbook does:

* The station callsign in the ADIF comes from the QSO or, when it is empty there, from the log, never from
  the profile number.
* "Check the connection" accepts the address with and without `index.php`, recognises Wavelog by
  `api/version`, shows the rights of the key and offers the profiles as a list. Until a server is
  recognised as Wavelog it gets one QSO per request.
* A batch answered with `abort` where every message speaks of a duplicate is stored completely. Any
  other message halves the batch until the answer concerns one QSO.
* The key is part of the address of `auth` and `station_info`. These addresses never appear in the log
  or in an error. `http://` is allowed only in the local network.
* **New QSOs** are read from the last record number, compared with the log and imported only after a
  preview. The marker moves after the import. The imported QSOs are marked as already sent to this
  server, so they do not return to it, and those sent from here are recognised and not offered again.
* **Confirmations** are read from the whole profile every time: Wavelog gives QSOs by record number,
  so a confirmation added later to an old QSO never appears among the new ones. Cost: one request per
  1000 QSOs, about 200 requests for 200,000 QSOs. LoTW, eQSL, QRZ and paper confirmations go to their
  own fields. A QSO that is already confirmed is not changed, and an operator's decision about a paper
  card (`V`, `I`) stays.

---

## 5. What is not verified

* No real service answered any request of this version. The first real use may show a difference in
  the wording of an answer; then the QSO is reported as "unknown", not as sent.
* The field names in the Club Log lists, the QRZ description page and the behaviour of old Wavelog
  and Cloudlog versions.
