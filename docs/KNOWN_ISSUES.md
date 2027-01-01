# SPLogbook — Known issues and open decisions

Public list of known defects, limitations and undecided questions that affect users,
packagers or maintainers. Findings already remediated in code are not repeated here.

Severity: **P0** — data loss, physical risk or crash on a normal path; **P1** — incorrect
behaviour with user-visible impact; **P2** — limitation with a workaround; **P3** — hygiene.

---

## 1. Open defects

### F-14 (P0) — panic after PTT is engaged — F-14 = Resolved (Verified)

A `Duration::clamp` computation in the HIL transmit path could receive an inverted range and
panic while PTT was keyed. The manifest accepted `max_test_duration_ms` in `1..=500`, while the
transmit path clamped against a hard-coded lower bound of 10 ms: a value in `1..=9` made
`min > max`, and `Ord::clamp` panics on that precondition. In `acquire_tx_guard_at` the clamp ran
**after** `SetPtt(true)` but **before** the `HilTxGuard` existed, so the panic left the
transmitter keyed with no release path; `panic = "abort"` in the release profile removed even the
unwinding `Drop`.

Resolution (2026-11-15, `ADR-73`, `ADR-74`, `ADR-122`, software-only verification):

- the range is now total and validated **before** PTT ON (`bounded_test_duration` returns
  `Result`; reversed/empty ranges are typed `SafetyViolation`, never a panic);
- the manifest rejects a maximum below the documented minimum (`HIL_MIN_TEST_DURATION_MS = 10`)
  and non-finite power/SWR limits;
- every controlled post-ON path attempts exactly one PTT OFF (ON error, arbiter-confirmation
  error, deadline, poll error, disconnect, cancellation), and the emergency `Drop` release is
  non-blocking and never fabricates `ConfirmedRx`;
- a failed, timed-out or unconfirmed release is reported as an error, never as success;
- the old panic path is guarded by `security_guard` plus the `cat_f14_fail_safe` suite
  (range matrix, fault injection, combinatorial invariants, deterministic stress).

Verification boundaries:

- F-14 = Resolved (Verified)
- Protocol conformance software verification = COMPLETED
- Hardware validation = NOT_EXECUTED
- NATIVE-7B = NOT_STARTED

The software fix does **not** prove any physical behaviour: no transceiver, serial port, dummy
load, real PTT or RF transmission was used. The 10 hardware tests remain
`#[ignore = "hardware-in-the-loop"]`.

Files: `src/cat/hil/session.rs`, `src/cat/hil/manifest.rs`.

### CAT-018 / CAT-019 — protocol conformance (software remediation 2026-11-15)

Both discrepancies recorded during the F-14 closure were resolved by the dedicated gate
`ADR-75`–`ADR-80`, against the **official model-specific** documents. Software-only
verification: no transceiver, serial port, real FLRig, PTT or RF was used.

- **CAT-018 — Resolved (Verified).** The official
  PC CONTROL COMMAND references (`B5A-0316-20/01` TS-590S/SG, `B5A-2944-00/01` TS-890S,
  `B5A-3170-00` TS-990S) define the Answer `TX P1;` where `P1=0` is `SEND`, `P1=1` is
  `DATA SEND` and `P1=2` is `TX Tune` — **every** documented `P1` means the transceiver is
  transmitting. The production parser now matches that documented Answer model (`TX0;`/`TX1;`/
  `TX2;` ⇒ TX, `RX;` ⇒ RX, anything else — including a bare `TX;` — yields no state), the
  mislabelled "PTT read" helper that returned the transmit command `TX;` is gone, and the
  documented error frames `?;` / `E;` / `O;` fail the operation closed. The confirmation channel
  is **model-specific**: `IF` exists only in `B5A-0316-20/01` (TS-590S/SG); the TS-890S/TS-990S
  use only the documented Auto-Information Answer and no longer receive an undocumented `IF;`.
  The documented `ID;` command replaced `IF;` as the probe fallback. Write success is never a
  confirmed TX, and an accepted `TX;` keeps a release obligation for `disconnect()`.
- **CAT-019 — Resolved (Verified).** FLRig **2.0.00**
  (`xml_server.cxx`, tag `v2.0.00`) documents `rig.set_ptt` as `n:i` — one **integer**
  parameter, nil return — and implements it as `PTT = int(params[0])`. The client now sends
  `<int>1</int>` / `<int>0</int>`, accepts the documented nil response, rejects any `<value>`
  (including the `<int>0</int>` "transceiver offline" answer), enforces the documented `<int>`
  type for `rig.get_ptt` and rejects non-200 HTTP statuses. No boolean/int fallback exists, and a
  PTT request is never retried.

`rig.set_verify_ptt` (`n:i`) and `rig.set_ptt_fast` (`n:i`, *"deprecated; use set_ptt"*) remain
documented in 2.0.00 but unused by SPLogbook; neither is required by the PTT path.

Status block:

```
CAT-018 = CLOSED / Verified
CAT-019 = CLOSED / Verified
SOFTWARE_ONLY_VERIFICATION=true
PROTOCOL_CONFORMANCE_SOFTWARE_VERIFIED=true
HARDWARE_BEHAVIOUR_NOT_VERIFIED=true
REAL_TRANSCEIVER_CONNECTED=false
REAL_PTT_EXECUTED=false
RF_TRANSMISSION_EXECUTED=false
HIL_EXECUTED=false
```

Tests: `cat_018_kenwood_conformance`, `cat_019_flrig_conformance`, the per-model rows in
`protocol_conformance`, and six `cat018_*` / `cat019_*` rules in `security_guard`. The synthetic
Kenwood wire (`tests/support/kenwood_wire.rs`) and the synthetic FLRig XML-RPC daemon
(`tests/support/flrig_wire.rs`) exist only in the test scope and are not an application feature.

### F-15 (P1) — HIL readiness is self-certifiable — F-15 = Resolved (Verified)

Readiness booleans default to true, so a manifest can declare itself HIL-READY without
independent evidence. Operator attestations (antenna disconnected, 50 Ω dummy load, PA
inhibited) are therefore the only real barrier.

Resolution (2026-11-15, `ADR-81`–`ADR-87`, software-only verification):

- the self-certifiable model is gone: every safety field is **required** and must be written
  explicitly, so a missing field is a parse error, never `true`;
- the test plan (`HilTestBenchManifest`), the operator declaration
  (`HilAttestationDocument`), the independent evidence (`HilIndependentEvidence`) and the
  authorization decision (`HilAuthorizationDecision`) are four separate layers;
- hardware execution is authorized only by `HilHardwareExecutionAuthorizer`, which requires an
  independent evidence document bound by SHA-256 to the plan **and** to the operator
  declaration, scoped to the test, rig, session, attempt and validity window, and covering every
  required measured fact;
- missing, malformed, expired, not-yet-valid, out-of-scope, replayed or provider-failed evidence
  is a controlled denial; a dry run never authorizes PTT;
- the evidence and decision types are deliberately **not** deserialisable, so an untrusted JSON
  document cannot forge an authorization;
- **no production evidence provider exists**: the test-only provider lives exclusively under
  `#[cfg(test)]`, and there is no CLI flag, GUI control, configuration key, environment variable
  or feature flag that can select it;
- the ten hardware tests remain `#[ignore = "hardware-in-the-loop"]`.

Verification boundaries:

- F-15 = Resolved (Verified)
- HIL readiness self-certification = REMOVED
- Production default = DENIED
- Hardware readiness = NOT_VERIFIED
- SOFTWARE_ONLY_VERIFICATION
- F-14 = Resolved (Verified)
- Hardware validation = NOT_EXECUTED
- Protocol conformance software verification = COMPLETED
- F-17 (P1) = still open at this measurement (resolved subsequently, see §1 F-17)
- NATIVE-7B = NOT_STARTED

SPLogbook cannot confirm the physical preparation of a test bench from a manifest or an operator
declaration alone. Without hardware in the current environment, HIL stays unavailable:
`HARDWARE_CONNECTED=false`, `REAL_TRANSCEIVER_CONNECTED=false`, `REAL_PTT_EXECUTED=false`,
`RF_TRANSMISSION_EXECUTED=false`, `HIL_EXECUTED=false`. The operator declaration describes what
the operator reports; it is never objective hardware evidence.

Files: `src/cat/hil/authorization.rs`, `src/cat/hil/manifest.rs`, `src/cat/hil/session.rs`,
`src/cat/hil/validator.rs`, `tests/cat_f15_independent_evidence.rs`,
`tests/cat_f14_fail_safe.rs`, `tests/security_guard.rs`.

### F-16 (P1) — GUI panic in logbook paging — F-16 = Resolved (Verified)

`src/gui/logbook_table.rs` computed the page start as `page * page_size` without clamping,
and the renderer sliced `cache.sorted_indices[page_start..page_end]` directly. The page index
was normalized only against the **unfiltered** row buffer and only when that buffer was
non-empty, while the renderer used the **filtered** index length. A stale page after a search,
an advanced filter, a journal switch, a deletion, an import or a sync could therefore produce
`start > end`, `start > len` or a multiplication overflow. The reproduced failures were
`range start index 100 out of range for slice of length 1`, `range start index 50 out of range
for slice of length 0` and `attempt to multiply with overflow` at
`src/gui/logbook_table.rs:442` / `:724`.

Resolution (2026-11-16, `ADR-97`–`ADR-102`, software-only verification):

- one pure, GUI-independent model (`src/gui/pagination.rs`) is the only place that computes
  the page count, the normalized page and the `start..end` window:
  `PaginationInput { requested_page, page_size, total_items }` →
  `PaginationWindow { normalized_page, page_count, start, end, effective_page_size, mode,
  was_clamped, arithmetic_guard_triggered }`;
- `LogViewState::pagination_window` normalizes the page before every slice and writes the
  normalized value back; `LogViewState::select_page_indices` obtains the page through
  `slice::get` and rebuilds an inconsistent cache once instead of panicking;
- the empty result has an explicit state (`page_count = 0`, page 0, range `0..0`); the existing
  `page_size = 0` mode (“all rows”) is a defined single-page window with `effective_page_size
  >= 1`, never a division by zero;
- multiplication and addition use `checked_mul` / `checked_add`; overflow is impossible for a
  normalized page (proof in the model report) and the defensive branch is signalled instead of
  wrapping, panicking or silently truncating;
- slicing goes through `slice::get`; the GUI no longer indexes `sorted_indices` or
  `recent_qsos` directly, and there is no `get_unchecked`, no `catch_unwind` and no `unwrap` /
  `expect` on a page range;
- selection remains keyed by the stable `id` (`INTEGER PRIMARY KEY AUTOINCREMENT`, IDs are not
  reused); deleting a record removes exactly that ID and never selects another QSO;
- filter contraction normalizes to the last existing page, filter expansion keeps a still-valid
  page, sorting keeps the page, page-size changes and empty journals are range-safe.

Verification boundaries:

```
F-16 = CLOSED
Status: Resolved (Verified)
Logbook pagination = PANIC_FREE_SOFTWARE_VERIFIED
Stale page normalization = VERIFIED
Filter transitions = VERIFIED
Selection stability = VERIFIED
Empty result = DEFINED
Page size zero = ALL_ROWS_SAFE
Checked arithmetic = VERIFIED
Safe slice access = VERIFIED
Real user data = NOT_USED
SOFTWARE_ONLY_VERIFICATION=true
```

Files: `src/gui/pagination.rs`, `src/gui/logbook_table.rs`,
`src/gui/state/log_view.rs`, `src/gui/app_qso.rs`, `src/gui/app_layout.rs`,
`tests/p1_f16_logbook_pagination.rs`, `tests/security_guard.rs`.

The verification is software-only and uses synthetic records only. It does **not** prove any
real user database, corrupted database or GUI session on real data: `REAL_USER_DATA_USED=false`,
no real log, callsign, journal or production profile was read. F-14, CAT-018, CAT-019, F-15 and
F-17 remain CLOSED, hardware readiness and hardware PTT remain NOT_VERIFIED, the ten
hardware-in-the-loop tests remain `#[ignore = "hardware-in-the-loop"]` and NATIVE-7B remains
NOT_STARTED. This defect must not be reopened without a reproducible regression.

### F-17 (P1) — single-key PTT toggle — F-17 = Resolved (Verified)

PTT was bound to a single key (F7) with `ConflictPolicy::AllowInTextEditing`, so a stray
keystroke — including one typed into a text field, a modal dialog, an active IME session or an
unfocused window — could key the transmitter, and the same event toggled TX/RX in either
direction.

Resolution (2026-11-16, `ADR-88`–`ADR-96`, software-only verification):

- the single-key toggle is gone: `F7` alone, `Shift+F7` and `Alt+F7` do nothing, and no other
  single key starts PTT;
- PTT is split into two disjoint, explicit intents: `Ctrl+Shift+F7` requests TX ON and `Ctrl+F7`
  requests TX OFF — the harder combination is the transmitting direction, so stopping is always
  the easier action;
- both bindings require **exact** modifiers (`Modifiers::matches_exact`), so an extra `Shift`,
  `Alt` or `Super` is an explicit mismatch, never a silent trigger;
- both bindings were blocked (since `1.4.0` text focus, and since `1.6.0` an open dialog, block only
  TX ON) by text focus (`Context::egui_wants_keyboard_input()` **and**
  `Context::text_edit_focused()`), by an active IME composition, by a window without focus and
  by any open modal window; gates that cannot be read fail closed;
- key repeat never retriggers and a release event never produces an intent; the shortcut is
  consumed exactly once per frame;
- all three user-interaction surfaces (shortcut, VFO-panel buttons, command palette) go through
  one central dispatcher (`src/gui/ptt_input.rs`), and the GUI no longer contains a toggle entry
  point;
- PTT ON requires the outcome `HardwareExecutionAuthorized`; in `1.3.0` the production gate of a GUI
  session always returned `NotEvaluated` and refused. **This changed in `1.4.0`:** the operator can key
  the transmitter from the program, see the historical note below;
- PTT OFF never requires authorization (a blocked OFF could leave a transmitter keyed), a port
  error is reported as a failure, and neither a denial nor an arbiter error ever shows TX in the
  GUI;
- losing window focus while transmitting performs exactly one controlled OFF attempt through the
  existing TxArbiter path (never a raw `SetPtt`), without retries and without a wall-clock timer.

Verification boundaries:

- F-17 = Resolved (Verified)
- Single-key PTT = REMOVED
- Text editing PTT = BLOCKED
- IME PTT = BLOCKED
- Window-unfocused PTT = BLOCKED
- Repeated-key PTT = BLOCKED
- PTT without F-15 authorization = BLOCKED
- Hardware interaction = NOT_VERIFIED
- NATIVE-7B = NOT_STARTED

The software fix does **not** prove any physical behaviour: no transceiver, serial port, dummy
load, real PTT or RF transmission was used. `HARDWARE_CONNECTED=false`,
`REAL_TRANSCEIVER_CONNECTED=false`, `REAL_PTT_EXECUTED=false`,
`RF_TRANSMISSION_EXECUTED=false`, `HIL_EXECUTED=false`. The ten hardware tests remain
`#[ignore = "hardware-in-the-loop"]`.

*Historical note (`1.4.0`):* Interactive desktop GUI PTT ON (`Ctrl+Shift+F7` and VFO panel) was
subsequently enabled through `evaluate_gui_ptt_authorization()` while preserving all F-17 input
gates and `TxArbiter` interlocks; Rhai plugin automation (`PluginAutomation`) remains fail-closed
(`NotEvaluated`). See *Transmit policy and current limitations (`1.4.0`)* below.

Files: `src/gui/ptt_input.rs`, `src/gui/shortcuts.rs`, `src/gui/app_input.rs`,
`src/gui/app_cat.rs`, `src/gui/vfo_panel.rs`, `src/gui/command_palette.rs`,
`src/cat/hil/authorization.rs`, `tests/p1_f17_ptt_gating.rs`, `tests/security_guard.rs`.

This defect must not be reopened without a reproducible regression.

### F-19 (P1) — SOTA/POTA reference fields inverted — F-19 = CLOSED

Exported spot/activation records could place the operator's own reference in the correspondent
field and the correspondent's reference in the local field. Impact: invalid uploads to SOTA/POTA,
wrong activator/hunter attribution and lost references on round-trip.

Root cause: the reference model had no notion of a **side**. The station profile's own reference
was used to prefill the QSO entry field, a cluster spot of another activator wrote its reference
into the same single field per program, and the persistence step mapped that one field to the
**correspondent** column only (`src/gui/state/entry.rs`, `src/gui/app_config.rs`,
`src/gui/app_qso.rs`). `MY_SOTA_REF`/`MY_POTA_REF` were therefore never written by any UI path, and
the official POTA `MY_SIG`/`SIG` representation was neither read nor emitted
(`src/core/adif.rs`). `MY_*` had effectively been read as "my contact" instead of "my station".

Resolution (2026-11-16, `ADR-103`–`ADR-112`, software-only verification):

- the entry state has an explicit local pair (`my_sota`, `my_pota` — the activation context,
  prefilled from the station profile and surviving the per-QSO reset) and an explicit correspondent
  pair (`sota`, `pota` — filled by a spot or typed); `SpLogApp::draft_qso_from_entry` is the single
  pure mapping from the form to the record and writes each pair to its own column;
- one central module `src/core/award_refs.rs` (`StationSide`, `AwardProgram`, `AwardRefPair`,
  `AwardReferences`, `PotaRepresentation`) is the only place that turns references into ADIF
  fields; the ADIF engine delegates both import and export to it;
- SOTA: `MY_SOTA_REF` ← own summit, `SOTA_REF` ← correspondent summit; activator, chaser and
  summit-to-summit all keep their perspective, and a missing side stays missing;
- POTA production contract: `MY_SIG=POTA` + `MY_SIG_INFO` for the activator's own park and
  `SIG=POTA` + `SIG_INFO` for the other activator's park, per the official POTA documentation;
  the program never writes its own `MY_SIG` without `MY_SIG_INFO` nor `SIG` without `SIG_INFO` (half of a
  pair from an imported file is kept and exported as it was);
- the ADIF 3.1.8 `MY_POTA_REF`/`POTA_REF` (`POTARefList`) fields are imported and are used for
  multi-park values, which the POTA SIG contract cannot express; exactly **one** POTA representation
  is emitted per record, so two contradictory representations can never be produced;
- consistent POTA representations are merged without loss; contradictory ones are a controlled,
  explicit per-record rejection (`AdifRecordError::ConflictingPotaRepresentation`) that names both
  values — never an arbitrary choice and never a side swap; uninterpretable SIG data is reported as
  an import notice instead of being silently dropped;
- SOTA CSV V2 uses each record's own `MY_SOTA_REF` for column 3 instead of one dialog value for the
  whole file, and leaves column 3 empty for a chaser;
- no database migration and no historical record rewrite: each role already had its own column.

Verification boundaries:

```
F-19 = CLOSED
F-19 = Resolved (Verified)
SOTA local/remote mapping = VERIFIED
POTA local/remote mapping = VERIFIED
S2S mapping = VERIFIED
P2P mapping = VERIFIED
Import role preservation = VERIFIED
Export role preservation = VERIFIED
ADIF round-trip = SOFTWARE_VERIFIED
Conflicting POTA representations = REJECTED
External SOTA/POTA upload = NOT_EXECUTED
Real user data = NOT_USED
SOFTWARE_ONLY_VERIFICATION=true
F-14 / CAT-018 / CAT-019 / F-15 / F-16 / F-17 = remain CLOSED
NATIVE-7B = NOT_STARTED
```

The verification is software-only and uses synthetic records only. It does **not** claim that any
public system accepted a file: no upload to SOTA or POTA was performed, no account was used and no
real log, callsign or database was read. It also does not claim that every historical user record is
correct — rows written before this change keep the values they were stored with, and no automatic
repair or irreversible migration was performed. Hardware readiness and hardware PTT remain
NOT_VERIFIED, the ten hardware-in-the-loop tests remain `#[ignore = "hardware-in-the-loop"]` and
NATIVE-7B remains NOT_STARTED.

Files: `src/core/award_refs.rs`, `src/core/adif.rs`, `src/core/qso.rs`, `src/core/sota_export.rs`,
`src/gui/state/entry.rs`, `src/gui/app_qso.rs`, `src/gui/app_config.rs`, `src/gui/qso_entry.rs`,
`src/gui/cluster_panel.rs`, `src/gui/app_lookup.rs`, `src/gui/app_plugins.rs`,
`src/plugins/bridge.rs`, `tests/p1_f19_award_references.rs`, `tests/security_guard.rs`,
`docs/ADIF_AWARD_REFERENCES.md`.

This defect must not be reopened without a reproducible regression.

### F-20 (P1) — LoTW/eQSL upload selection was global and truncated — F-20 = CLOSED

Original defect: the LoTW upload button selected the most recent 1000 QSOs with **no journal
scope** (`db.get_recent_qsos(1000)`), so one submission could mix every journal in the database,
omit older QSOs of the active journal, and never record which QSOs were actually uploaded. The
eQSL button was journal-scoped but still applied `LIMIT 1000` as a silent truncation, posted to
`.../ImportADIF.txt` (the documentation page, not the processor) and classified success from loose
body substrings without ever looking at the HTTP status. Files: `src/gui/online_sync.rs`,
`src/cloud/lotw.rs`, `src/cloud/eqsl.rs`.

Root causes (four independent defects):

1. a **global** selector (`get_recent_qsos`) used as an upload selection;
2. `LIMIT N` used as the selection instead of as a batch size, in all seven services;
3. TQSL's documented twelve-value exit-code contract collapsed to a boolean, so the documented
   partial outcome (code `9`) and the "no QSOs processed" outcome (code `8`) were reported as a
   generic error;
4. no write-back of the upload result, so nothing prevented resubmitting accepted QSOs and nothing
   distinguished a completed batch from an unstarted one after a restart.

Resolution (2026-11-17, `ADR-113`–`ADR-121`, software-only verification):

- one central, pure model `src/cloud/upload_plan.rs` owns the upload **scope**: a validated
  `JournalId` taken from `journals.id` (never a journal name, never a GUI index), a materialised
  and canonically ordered QSO identity set, a deterministic `plan_id` (SHA-256 over service,
  journal, policy and ordered ids), and a lossless, disjoint batch partition — every record in
  exactly one batch, the sum of batch lengths equal to the plan size, no empty batch, and
  `batch_size == 0` as a controlled error;
- `src/core/database/upload_selection.rs` selects **all** eligible records of exactly one journal
  with no `LIMIT` and no pagination, using the officially documented ADIF `QSL Sent` semantics
  (`Y` = "uploaded to, and accepted by, the online service" and `I` = "ignore or invalid" are
  excluded; `N`/`R`/`Q` stay eligible);
- status is written only by `commit_batch_acceptance`, which sets `<service>_qsl_sent = 'Y'` in one
  transaction **after** the service returned batch-level proof of acceptance, asserts that the
  number of updated rows equals the batch size, and rolls back on any mismatch;
- LoTW uses the documented TQSL exit-code table (`classify_tqsl_exit`): only code `0` is
  acceptance, code `9` is partial, code `8` means nothing was processed, code `1` is cancellation
  and code `11` a connection error; the `Final Status:` stderr line is parsed as a secondary
  signal only;
- eQSL posts to the documented processor `https://www.eqsl.cc/qslcard/ImportADIF.cfm` (FORM POST
  carrying `EQSL_USER`, `EQSL_PSWD` and the ADIF file in `Filename`), never retries an upload automatically, checks the
  HTTP status, and requires the documented `Result: x out of y records added` line with
  `x == y == records sent` before any acceptance is recorded; the response is redacted of the
  password before it leaves the client;
- every online upload (LoTW, eQSL, Club Log, QRZ.com, HamQTH, Cloudlog, HRDLog) now goes through
  the same plan, so no service can silently truncate;
  (since `v1.6.0` through one queue; the rule "never retries automatically" above has the exception from
  [`UPLOAD_SELECTION.md`](UPLOAD_SELECTION.md) §14 for services that recognise duplicates);
- cancellation is explicit: it stops subsequent batches, keeps already accepted batches and can
  never produce a success status.

Verification boundaries:

```
F-20 = CLOSED
F-20 = Resolved (Verified)
LoTW selection = JOURNAL_SCOPED
eQSL selection = JOURNAL_SCOPED
Silent truncation = REMOVED
Batching = LOSSLESS_SOFTWARE_VERIFIED
Partial success = MODELED
Real LoTW upload = NOT_EXECUTED
Real eQSL upload = NOT_EXECUTED
Real credentials = NOT_USED
SOFTWARE_ONLY_VERIFICATION=true
F-14 / CAT-018 / CAT-019 / F-15 / F-16 / F-17 / F-19 = remain CLOSED
F-21 = CLOSED (see §1 F-21)
NATIVE-7B = NOT_STARTED
```

This is a software-only verification. It does **not** claim that LoTW or eQSL accepted a real
submission: no real upload was performed, no account was used, no real credentials or TQSL
certificate were handled, and every fixture is synthetic. It also does not claim empirical
verification of every service response — the classifiers are pinned to the official documented
contract and exercised with test doubles. Hardware readiness and hardware PTT remain NOT_VERIFIED,
the ten hardware-in-the-loop tests remain `#[ignore = "hardware-in-the-loop"]`, and NATIVE-7B
remains NOT_STARTED. No database migration was required: the existing `*_qsl_sent` columns make the
selection idempotent, and `LOTW_QSLSDATE` / `EQSL_QSLSDATE` are still not persisted (documented
residual gap).

Files: `src/cloud/upload_plan.rs`, `src/cloud/eqsl.rs`, `src/cloud/lotw.rs`,
`src/cloud/scheduler.rs`, `src/core/database/upload_selection.rs`, `src/core/database/mod.rs`,
`src/gui/online_sync.rs`, `src/gui/online_sync_upload.rs`, `src/gui/state/online_sync.rs`,
`src/gui/mod.rs`, `locales/*.json`, `tests/p1_f20_upload_selection.rs`, `tests/security_guard.rs`,
`docs/UPLOAD_SELECTION.md`.

This defect must not be reopened without a reproducible regression.

### F-21 (P1) — Cabrillo export caps at 10 000 QSOs — F-21 = CLOSED

Original defect: `SpLogApp::export_cabrillo` fetched QSOs through
`db.get_recent_qsos_for_journal(&self.active_journal.id, 10000)` (`ORDER BY ... DESC LIMIT 10000`),
silently dropping the oldest contacts of any contest log above 10 000 QSOs, and passed that
descending, truncated slice to `compute_scoreboard` to compute `CLAIMED-SCORE`. In addition,
`cabrillo::build` sorted raw date/time strings without separator normalization or 6-digit time
padding and fell back to the wall clock (`jiff::Timestamp::now()`) when a record had a missing or
hyphenated date or a malformed time.

Resolution (2026-11-18, software-only verification):

- `export_cabrillo`, `export_pdf_log` and `export_gpx_log` in `src/gui/app_export.rs` now query the
  full journal via `db.get_all_qsos_for_journal(&self.active_journal.id)` (`WHERE journal_id = ?1
  ORDER BY ORDER_CHRONO_ASC`, no `LIMIT`);
- `render_contest_window` in `src/gui/contest.rs` refreshes `ContestCache` from
  `db.get_all_qsos_for_journal(&app.active_journal.id)` keyed by `ContestCacheKey` (including
  `journal_qso_count`), so the live Contest window scoreboard and multiplier matrix use the same
  complete journal set as Cabrillo export rather than the paginated/filtered table view buffer;
- `canonical_qso_sort_key` in `src/core/cabrillo.rs` normalizes date (`YYYYMMDD`), 6-digit padded
  time (`HHMMSS`) and `id`, matching SQLite `ORDER_CHRONO_ASC`, and is used by both
  `cabrillo::build` and `compute_scoreboard` (`src/core/contest_stats.rs`) so duplicate detection
  always credits the earliest chronological contact regardless of input slice order;
- `jiff::Timestamp::now()` is removed from `src/core/cabrillo.rs`:
  `format_and_validate_cabrillo_date` (`YYYYMMDD` / `YYYY-MM-DD` validated via `jiff::civil::Date`
  → `"YYYY-MM-DD"`) and `format_and_validate_cabrillo_time` (`HHMM` / `HHMMSS` / `HH:MM` /
  `HH:MM:SS` with range checks → `"HHMM"`) fail closed with `ContestError::InvalidQsoTimestamp`.

Verification boundaries:

```
F-21 = CLOSED
F-21 = Resolved (Verified)
Cabrillo selection = JOURNAL_SCOPED_UNTRUNCATED
Claimed score = FULL_CANONICAL_SET_VERIFIED
Timestamp fallback to wall clock = REMOVED_FAIL_CLOSED
Same-minute ordering = CANONICAL_DETERMINISTIC_VERIFIED
Real user data = NOT_USED
SOFTWARE_ONLY_VERIFICATION=true
F-14 / CAT-018 / CAT-019 / F-15 / F-16 / F-17 / F-19 / F-20 = remain CLOSED
NATIVE-7B = NOT_STARTED
```

Files: `src/core/cabrillo.rs`, `src/core/contest_rules.rs`, `src/core/contest_stats.rs`,
`src/gui/app_export.rs`, `src/gui/contest.rs`, `src/gui/state/contest.rs`,
`tests/p1_f21_cabrillo_export.rs`, `tests/security_guard.rs`, `docs/KNOWN_ISSUES.md`.

This defect must not be reopened without a reproducible regression.

### F-05 (P2) — MSI and Inno Setup installers are not published by CI — F-05 = CLOSED

Original defect: both installers were implemented and locally verified, while CI built and published
only the portable Windows ZIP (`SPLogbook-Windows-x64.zip`).

Remediation (2026-11-19):
- `scripts/build_windows_msi.ps1` discovers `MSBuild.exe` dynamically via `vswhere.exe` (with
  Visual Studio 2022 `Enterprise`/`Professional`/`Community`/`BuildTools` fallbacks) and handles
  WiX 7 EULA acceptance via `-p:AcceptEula=true` on fresh CI runners;
- `.github/workflows/build-and-release.yml` (`build-windows`) installs and verifies the pinned
  Inno Setup 7.1.1 toolchain (`ISCC.exe` SHA-256
  `E0F9F1DC32032650C6629F6DEE41EB6D20BA140E4E3C07C25D8A24F9BA781644`), builds
  `SPLogbook-Windows-x64-Setup-<version>.exe` and `SPLogbook-Windows-x64-MSI-<version>.msi` with
  `.sha256` sidecars, runs the opt-in E2E verification tests (`SPLOG_RUN_INNO_E2E=1`,
  `SPLOG_RUN_MSI_E2E=1`; the MSI one checks the file only, see `V160-L56`), and uploads them in the `SPLogbook-Windows-x64` artifact;
- `publish-release` stages all 4 release artifacts (`SPLogbook-Linux-x86_64.tar.gz`,
  `SPLogbook-Windows-x64.zip`, `SPLogbook-Windows-x64-Setup-<version>.exe`,
  `SPLogbook-Windows-x64-MSI-<version>.msi`), records all 4 in `SHA256SUMS.txt` and the signed
  `release-manifest.json` (`tar.gz`, `zip`, `inno-exe`, `msi`), and attaches them to the GitHub
  Release;
- `VerifiedReleaseManifest` (`src/cloud/updater.rs`) selects the Windows asset matching the
  detected `InstallationType` (`zip`, `inno-exe`, `msi`) without returning `AmbiguousArtifact`
  when distinct `package_type`s coexist.

Update 2026-11-27 (`ADR-72`): the four artifacts above describe the state at closure. From v1.4.0
`publish-release` stages eight: the AppImage, DEB, RPM and Flatpak bundle are published as well.

### F-06 (P2) — reference-data downloads are unsigned (atomic write and payload validation implemented)

Third-party reference feeds (`cty.dat`, `MASTER.SCP`, `lotw-user-activity.csv`, the eQSL AG member
list, country-file archives) do not publish cryptographic signatures upstream. All reference
download paths now enforce a streaming `BoundedBuffer` size limit
(`MAX_REFERENCE_FILE_SIZE = 32 MiB`), reject empty/whitespace and HTML error payloads (`<!DOCTYPE html` / `<html`), and install via same-directory atomic
temp-file-plus-rename (`write_file_atomic_sync` in `src/cloud/updater.rs` and `install_set` in
`src/core/reference/country_files.rs`), while `trigger_database_update` in
`src/gui/app_services.rs` reloads `MASTER.SCP` only when the update succeeded and the file is
non-empty.

### F-07 (P2) — XDG precedence can be shadowed by a portable database — F-07 = CLOSED

Original defect: a `databases/` directory next to the binary or in CWD could silently take
precedence over the canonical XDG (`$XDG_DATA_HOME/splogbook`) / `%APPDATA%\SPLogbook` data
directory.

Resolution (2026-11-18, legacy data removal and clean first run): `src/main.rs`
and `src/gui/app_services.rs` resolve the canonical user data/config directories first and no
longer shadow them via `exe_dir.join("databases")`, `../databases/`, `../../databases/`, or
`Path::new("databases").is_dir()`.

### F-22 (P2) — system-managed updates lack a lock, journal and health proof — F-22 = CLOSED

Original defect: the Inno/MSI delegation path relied on the installer for transactionality and did
not create `.update.lock`, `.update_transaction.json`, or a `HealthProof`.

Remediation (2026-11-19):
- `src/cloud/updater.rs` covers delegated `InstallationType::WindowsInnoSetup` and
  `InstallationType::WindowsMsi` updates with `resolve_delegated_state_dir` (writable installation
  root, or `%LOCALAPPDATA%\SPLogbook\updater_state` / `%APPDATA%\SPLogbook\updater_state` fallback on
  `PermissionDenied`), `UpdateLockGuard::acquire`, persistent `UpdateTransaction` journal
  transitions (`CheckingRelease -> ... -> Applying` and `FailedPreApply` / `FailedPostApply`), and
  post-install `HealthProof` validation via `--check-health-startup` -> `Committed`;
- `consume_update_result_on_startup` reconciles delegated `WindowsInnoSetup` and `WindowsMsi`
  transactions left in `Applying` / `LaunchingCandidate` / `AwaitingHealth` after an installer-driven
  restart, verifying `BuildIdentity::current()` and the installation marker, validating `HealthProof`,
  transitioning to `Committed` (or `FailedPostApply` on mismatch), and removing the orphaned
  `.update.lock` belonging to that attempt.

Update 2026-11-28 (`STAGE-V140-S17D`, H-01): the installer is started detached and the program
closes; the identity and `HealthProof` check runs at the first start of the new version
(`consume_update_result_on_startup`), which also releases the handed-over lock.

### F-18 (P2) — redaction can panic on non-ASCII input — F-18 = CLOSED

Original defect: `redact_sensitive_info` in `src/cat/tx_arbiter.rs` searched a lowercased copy
(`out.to_lowercase()`) and sliced `out` at byte offsets computed from that copy, which could land
inside a multibyte UTF-8 scalar or panic when a character changed byte length on lowercase
conversion (e.g. `İ` U+0130 or `Ⱥ` U+023A).

Remediation (2026-11-18): `redact_sensitive_info` matches ASCII secret prefixes (`password=`,
`token:`, `bearer `, `api_key=`) directly on `out.as_bytes()` windows with `eq_ignore_ascii_case`
(without calling `.to_lowercase()`), scans the token extent on bytes, and clamps replacement offsets
with `ceil_char_boundary` / `floor_char_boundary`. Files: `src/cat/tx_arbiter.rs`,
`tests/security_guard.rs`.

### F-11 (P3) — hard-coded seed callsigns in the SCP seed — F-11 = CLOSED

Original defect: literal callsigns were injected via `scp.insert(...)` at startup in
`src/main.rs`.

Resolution (2026-11-18, legacy data removal and clean first run): removed all
hardcoded `scp.insert(` calls from `src/main.rs`; SCP loads `MASTER.SCP` from the canonical data
directory (`log_db_path.parent()`) and active logbook QSOs.

### F-12 (P3) — Inno Setup version comparison is lexicographic — F-12 = CLOSED

Original defect: `CompareSemVer` in `installer/windows/inno/SPLogbook.iss` compared versions as
strings, causing `1.10.0` to sort below `1.3.0`.

Remediation (2026-11-19): replaced `CompareSemVer` in `installer/windows/inno/SPLogbook.iss` with
a numeric SemVer 2.0.0 §11 parser (`ExtractNextToken`, `IsAllDigits`, `CompareNumericStrings`,
`ComparePreRelease`, `CompareSemVer`) that strips optional `v`/`V` and `+...` build metadata,
compares `Major.Minor.Patch` numerically, ranks stable above pre-release, and compares pre-release
identifiers numerically or in ASCII order (`CompareStr`).

### F-13 (P3) — AppMutex mixes Inno escaping with a literal GUID — F-13 = CLOSED

Original defect: `AppMutex` in `installer/windows/inno/SPLogbook.iss` mixed inline `{{` escaping
with a literal GUID, and the running application did not create the corresponding Win32 named
mutexes.

Remediation (2026-11-19):
- `installer/windows/inno/SPLogbook.iss` defines
  `#define AppMutexName "SPLogbook_Instance_Mutex_{{C8E28541-7B21-4A9B-8F5C-4EF298F613C1}"` and sets
  `AppMutex={#AppMutexName},SPLogbook`;
- `src/main.rs` adds `#[cfg(windows)] mod win32_instance_mutex` using direct `kernel32` FFI
  (`CreateMutexW`, `CloseHandle`, `GetLastError`) to hold handles to both
  `"SPLogbook_Instance_Mutex_{C8E28541-7B21-4A9B-8F5C-4EF298F613C1}"` and `"SPLogbook"` after
  early-exit CLI flags (`--version`, `--build-info`, `--check-health-startup`) and before opening
  databases or starting `eframe`.

### F-09 (P3) — reference databases are committed as binaries — F-09 = CLOSED

Original defect: `databases/callbook.db`, `databases/serviceLOG.db`, and `databases/clubs.csv`
were tracked in Git, bloated the repository, and were bundled as installer/updater first-install
seeds.

Resolution (2026-11-18, legacy data removal and clean first run): removed
`databases/serviceLOG.db`, `databases/callbook.db`, `databases/clubs.csv`, `src/core/service_db.rs`,
and `UpdateFileClass::FirstInstallSeed`; removed seed bundling from Windows installers
(`SPLogbook.iss`, `Components.wxs`), build scripts, and CI packaging.

## 2. Open decisions

| Decision | State | Effect |
|---|---|---|
| `ADR-03` | **Open** (non-blocking) | `.rollback` retention stays on the temporary conservative policy: never auto-deleted, never contains user data |
| `ADR-04` | **Closed** (superseded) | `databases/serviceLOG.db` and `FirstInstallSeed` were removed; every `.db`/`.sqlite` in `databases/` is unconditionally `UpdateFileClass::UserData` |
| `ADR-06` | **Open** | audit-log retention policy undefined |
| `ADR-12` | **Open** | blocks MSI for `1.3.0-alpha.2` and later (Windows Installer error 1638) |

Recorded decision identifiers and where each one is implemented are listed in
[`architecture/DECISIONS.md`](architecture/DECISIONS.md).

## 3. Not implemented

| Area | State |
|---|---|
| Flathub submission of the Flatpak | not submitted; the bundle is attached to the GitHub release (`ADR-72`) and installed from that file |
| Hardware-in-the-loop validation (NATIVE-7B) | not executed; 10 `#[ignore]` tests; F-14 software remediation is closed but hardware validation remains NOT_EXECUTED and requires a separate owner authorisation |
| Package signing for DEB/RPM | not implemented; integrity comes from the release manifest and SHA-256 |
| Package signing for the Flatpak | not applicable to a local bundle; integrity comes from the bundle SHA-256 sidecar and the per-file payload manifest |
| Signed installers for Windows | not implemented; installer artifacts are unsigned test artifacts |

## 3.1 Flatpak sandbox limitations (by design)

`ADR-57` fixed the default sandbox of the Flatpak package at the
minimal set `--share=network`, `--share=ipc`, `--socket=wayland`,
`--socket=fallback-x11`, `--socket=pulseaudio`, `--device=dri`,
`--talk-name=org.freedesktop.secrets`. Consequences:

| Limit | Impact | Workaround |
|---|---|---|
| Native serial CAT (`/dev/ttyUSB*`, `/dev/ttyACM*`, `/dev/ttyS*`) | Icom CI-V, Kenwood, Yaesu and Elecraft serial backends cannot open the port inside the sandbox; the failure is fail-closed with a diagnostic | documented opt-in `flatpak override --user --device=all io.github.sp6ina.SPLogbook`; the override grants **all** devices visible to Flatpak, not only the serial port |
| Direct USB device access (SDR, `libusb`) | not available | run the host-side daemon and connect over TCP |
| Local `rigctld` auto-start | the bundle contains no Hamlib binary | run `rigctld` on the host and connect to `127.0.0.1` over the shared network namespace |
| Selective USB portal (`org.freedesktop.portal.Usb`) | not implemented | recorded as a separate future improvement; it needs new device-access architecture in the serial backends |
| SemVer downgrade of the Flatpak | not exercised: only one Flatpak build exists | a real version downgrade requires a second published build; the deployment-level downgrade path is verified with `flatpak update --commit=<commit>` |

Network CAT backends (`rigctld`, `rotctld`, TCI, FlexRadio, Kenwood LAN,
Elecraft K4 TCP, `flrig`, WinKeyer) and all logging, export, portal and audio
features work in the default sandbox.

## 4. Environment limitations (not product defects)

- OCI containers share the host kernel, so native Linux verification is userspace and CI
  evidence — not proof of a distribution kernel.
- A low-integrity Windows sandbox cannot write `HKCU` or the Start Menu
  (`0x80070005`), so native Windows installer E2E cannot run there; it is explicit opt-in.
- The owner's build host requires `-j 1`; `-j 2` exhausts the page file (`os error 1455`).
- There is no local Linux or Docker environment for native distribution testing; those
  proofs come from CI. The same applies to the Flatpak: `flatpak-builder` and `flatpak run`
  require Linux with bubblewrap, so the build and every sandbox proof come from hosted CI
  runners with a pinned `ubuntu:26.04` container.

## 5. Resolved test-infrastructure issues (history)

Kept so that a recurrence is recognised instead of being rediscovered. These are not
product defects and no user-facing behaviour is affected.

### QA-XDG-01 — parallel process-environment mutation in XDG tests (resolved 2026-11-14)

CI run `43571747469` attempt 1 failed on `tests/linux_xdg_data_preservation_test.rs:47`
(`test_xdg_base_directory_resolution_enforces_absolute_paths`):

```
assertion `left == right` failed
  left: "/tmp/.tmpTUCjtX/home_user/.config/splogbook"
 right: "/tmp/.tmpTUCjtX/custom_config/splogbook"
```

Three tests in the same test binary mutated process-global `HOME`/`XDG_*` without mutual
exclusion, and `XdgPaths::resolve()` reads `HOME` first and `XDG_CONFIG_HOME` later, so a
concurrent test could replace the values between those reads. Attempt 2 of the same run
passed with no code change, which confirmed a race rather than a logic error.

Resolution: every `HOME`/`XDG_*` mutation in tests goes through one shared RAII guard
(`tests/support/process_env.rs`) — a single per-process mutex, snapshot/restore that
distinguishes an absent variable from an empty one, restoration during unwinding, poisoned
mutex recovery, and explicit rejection of nested guards. The two env-mutating unit tests
moved from `src/core/xdg.rs` to the integration suite, so the library test binary no longer
mutates the environment. The HIL test binary keeps its own lock for the disjoint
`SPLOG_HIL_*` namespace and no longer writes an unsynchronised reference-time seed (the
deterministic time is passed explicitly). `security_guard` enforces all of these rules.
Measured evidence: `security_guard` 127/127, `linux_xdg_data_preservation_test` 7/7,
`process_environment_isolation_test` 12/12 and 670 deterministic stress iterations with
0 failures — see [`VERIFICATION_BASELINE.md`](VERIFICATION_BASELINE.md) §6. No retry,
`#[ignore]`, test filtering or global `--test-threads=1` was used.

### QA-RANDOM-01 — random temp-directory name could trip the `iex` denial assertion (resolved 2026-11-14)

`m3_b_stability_20_iterations_helper_parity_and_e2e_cycle` generates a PowerShell fallback
script from a request whose paths point into a `tempfile::tempdir()`. The assertion that the
script contains no `iex` alias was applied to the whole rendered script, so a random temp
directory name that happened to contain the letters `iex` made the test fail with no product
defect. The assertion now strips the random installation-root prefix before checking the
forbidden tokens; every security assertion is unchanged. Found during the final verification
of the environment-determinism gate.

---

## 6. F-20 residual risks after upload checkpoint hardening (2026-11-17)

### F20-R1 — no durable checkpoint of plans and batches (CLOSED, software verified)

Up to F-20 the only durable trace of an upload was `{service}_qsl_sent = 'Y'`. Plan, batch split,
attempt id, per-batch outcome and the acceptance instant were in memory, so 8 of 10 crash windows
were structurally unrecoverable. Schema version 8 adds `upload_plans`, `upload_batches` and
`upload_batch_members`; recovery at startup is unambiguous and never executes a transport. See
[`UPLOAD_SELECTION.md`](UPLOAD_SELECTION.md) §10. Closed as
`IMPLEMENTED_AND_SOFTWARE_VERIFIED`.

### F20-R2 — no `LOTW_QSLSDATE` / `EQSL_QSLSDATE` (CLOSED, software verified)

Schema version 9 adds both ADIF `Date` columns, written only in the same transaction as the
`Y` status and only from a confirmed `Accepted` batch. Historical `Y` rows keep `Y + NULL`; nothing
is backfilled. See [`UPLOAD_SELECTION.md`](UPLOAD_SELECTION.md) §11.

### F20-R3 — credentials in the query string of download paths (CONFINED, residual official limitation)

**Status: `OFFICIAL_ENDPOINT_REQUIRES_QUERY_CREDENTIALS=true`.** This is **not** a closed risk in the
sense "credentials are no longer in the query"; it cannot be, without inventing a protocol.

The current official documentation documents **only** query credentials for both download endpoints:

* LoTW `https://lotw.arrl.org/lotwuser/lotwreport.adi` — *"Each query is an HTTP \"GET\" string"*,
  parameters `login`, `password`; POST, HTTP Basic, session cookies, API keys and OAuth are
  **undocumented**; no safer variant is documented and there is no warning about credentials in
  URLs.
* eQSL `https://www.eqsl.cc/qslcard/DownloadInBox.cfm` — *"You can call the program with the
  following parameters in the URL"*, parameters `UserName`, `Password`; POST is **undocumented**; a
  session/login flow is mentioned (`"mandatory if not logged in"`) but no mechanism, cookie name or
  token lifetime is documented. There is **no** `DownloadArchive.cfm` (HTTP 404); `Archive` is a
  parameter of `DownloadInBox.cfm`.

What the current implementation guarantees instead:

```text
QUERY_CREDENTIALS_NOT_LOGGED=true
QUERY_CREDENTIALS_NOT_PERSISTED=true
QUERY_CREDENTIALS_NOT_EXPOSED_IN_ERRORS=true
```

`CREDENTIALS_NOT_IN_QUERY` is **false** and is never claimed anywhere.

Residual exposure that remains, by design of the remote service:

1. the credential is present in the outbound request line and therefore visible to anything that can
   observe the TLS-terminated request at the service, to the local network stack, and to any
   intermediary that terminates TLS;
2. changing the method to POST, or introducing a session, would be an **undocumented protocol
   invention** and is forbidden by the gate; it must not be attempted without a new official
   contract;
3. URL-based credentials are incompatible with HTTP Basic-style per-request scoping, so there is no
   application-level way to reduce the exposure further.

Mitigations that **are** implemented: `SecretUrl` with redacted `Debug`/`Display`, redirects
disabled, all transport errors sanitised, no helper that returns a credential-bearing `String`, and
no URL persisted in the checkpoint tables
(`f20r_checkpoint_tables_contain_no_secret_or_url`).

### F20-R4 — invented received date on the LoTW download path (CLOSED 2026-11-18, software verified)

`parse_lotw_confirmations` used to fall back to the wall clock when a confirmation had no
`LOTW_QSLRDATE`. The official LoTW report (`lotwreport.adi`, developer page re-read 2026-11-18)
sends `QSL_RCVD`, `QSLRDATE` and `APP_LoTW_RXQSL` (`YYYY-MM-DD HH:MM:SS`) but never
`LOTW_QSLRDATE`. The ADIF import also mapped `QSLRDATE` only to the paper-QSL field. So a
fabricated *received* date was written for practically every confirmation.

Fixed during the `chrono` → `jiff` migration (2026-11-18). The received date is, in order:

1. `LOTW_QSLRDATE`,
2. the date part of `APP_LoTW_RXQSL`,
3. `QSLRDATE`, only when the LoTW report says `QSL_RCVD=Y`.

Each candidate must be a valid ADIF 3.1.8 `Date` (`adif::adif_date_part`). Without one the date
stays `None` (`LotwConfirmation::qsl_rdate: Option<String>`). The confirmation `UPDATE` uses
`COALESCE`, so a report without a date never erases a stored date.

Evidence:
* `cloud::lotw` tests `f20r4_received_date_*` (4 cases);
* `core::database` test `f20r4_lotw_confirmation_without_date_keeps_the_stored_date`;
* guard `f20r4_lotw_received_date_is_never_invented_guard`.

Software-only: no real LoTW or eQSL report was downloaded. The eQSL confirmation path
(`src/core/adif.rs`, `src/core/database/qsl.rs` `mark_eqsl_confirmed_batch_for_journal`) applies the
same discipline: `eqsl_qslrdate` is resolved from `EQSL_QSLRDATE` (validated by `adif_date_part`) or
`QSLRDATE` (validated by `adif_date_part` only when `EQSL_QSL_RCVD=Y` or `QSL_RCVD=Y`), otherwise
`None` with SQLite `COALESCE(?1, eqsl_qslrdate)` preserving any previously stored date and never
falling back to `QSO_DATE`.
---

## 7. `RUSTSEC-2026-0543` — new advisory blocking CI (2026-11-17) — RESOLVED 2026-11-18

**Resolution (2026-11-18, `chrono` replaced by `jiff 1.0.1`):**
* `chrono` is removed from `Cargo.toml`, `Cargo.lock` and every source file. Time handling uses
  `jiff 1.0.1` (feature `serde`), the only jiff in the graph.
* `env_logger` runs with `default-features = false` (`auto-color`, `regex`): its `humantime`
  feature would pull a second jiff line (0.2). Log timestamps are formatted by jiff in
  `src/main.rs`.
* `cargo audit --deny warnings --no-yanked` with the unchanged seven-entry ignore list exits 0.
  `RUSTSEC-2026-0543` was never added to the ignore list.
* Guards `chrono_replacement_*` block a return of `chrono`, any ignore of `RUSTSEC-2026-0543`,
  and a second or 0.x jiff line.

The record below is kept as history.

`cargo audit --deny warnings` in CI now fails on **`RUSTSEC-2026-0543`**: "chrono is unmaintained",
type INFO / Unmaintained, with **no patched versions**. Source read 2026-11-17T15:4xZ at
`https://rustsec.org/advisories/RUSTSEC-2026-0543` (HTTP 200).

Facts:

* `chrono 0.4.45` is an existing direct dependency; `Cargo.lock` is byte-identical to the F-20
  baseline (`git diff 70b91d2 HEAD -- Cargo.lock` is empty).
* The advisory is **not** in the approved `--ignore` list in `.github/workflows/ci.yml`, and adding it
  requires an explicit ADR (`.github/workflows/ci.yml` §audit, `ADR-65`).
* The CI advisory database contained 1527 entries at 2026-11-17T14:36Z; the local cache has 1509, so
  a local `cargo audit --no-fetch` still passes. The CI run is authoritative.
* The previous CI run on the F-20 baseline (`44050036049`, 2026-11-17T08:49Z) was `success`, so the
  advisory entered the database during 2026-11-17.
* There is no patched version, so the only code-level remedy was to stop depending on `chrono`
  entirely — a dedicated dependency migration performed in a separate change.

Consequences (historical):

| Effect | Status |
|---|---|
| F-20 residual hardening CI status | **Blocked by RustSec advisory** (until `chrono` migration) |
| Software work (checkpoints, sent dates, credential confinement) | complete and verified locally — 3457/3457 tests, clippy clean, fmt clean |
| CI | red on the audit step only; every other CI step is green |
| Unblocking options evaluated | either accept `RUSTSEC-2026-0543` via an explicit ADR, or remove `chrono` in a dedicated dependency update (chosen: migrated to `jiff 1.0.1`) |

Adding `--ignore` without an explicit ADR is prohibited (`ADR-65`).

---

## 8. CI: AppImage toolchain blocked by HTTP 403 (2026-11-17) — RESOLVED 2026-11-18

**Symptom:** Build and Release runs `44102699069` and `44108875925` failed at the AppImage
toolchain step. The very first request, `api.github.com/repos/AppImage/appimagetool/releases/tags/continuous`,
returned `curl: (22) … 403`.

**Cause:** the resolver made four unauthenticated GitHub REST API calls per run. The official
limit for unauthenticated requests is 60 per hour per originating IP, and exceeding it returns
403 or 429. Rate limiting is the most likely cause; the response body was not logged.

**Fix (static toolchain pinning, `ADR-44`):**
* The toolchain is pinned statically in `installer/linux/appimage/toolchain-pins`, with the same
  builds as `ADR-40` / `ADR-41`.
* `scripts/install_appimage_toolchain.sh` makes no REST API call and uses no cache. It downloads
  both assets straight from their official release URLs, logs the HTTP status, and fails closed
  on size or SHA-256 mismatch before the file is moved into place or made executable.

**Residual risk:** the `continuous` assets are replaced upstream on every new build. The job then
stops with `PIN_STALE` (size or SHA-256 mismatch, or HTTP 404), and the pinned file can no longer
be downloaded. Updating the pin requires an explicit ADR revision.

---

## 9. STAGE-V140-S1 — data layer foundation (2026-11-20)

Measured on a synthetic 200 000-QSO journal (scale benchmark and the opt-in test
`tests/scale_v140_data_layer.rs`, `SPLOG_RUN_SCALE_E2E=1`). The standard baseline does not run
the measurement; without the opt-in the test prints `SCALE BENCHMARK NOT REQUESTED`.

### V140-S1-01 — chronological queries sorted the whole journal in memory — CLOSED (software verified)

`ORDER_CHRONO_*` uses expressions (`REPLACE(qso_date, '-', '')`, `SUBSTR(...)`), so no index
applied and every "recent N" or page query built a temporary B-tree over the journal
(`get_recent_qsos_for_journal(1000)` ≈ 121 ms, page at offset 150 000 ≈ 621 ms). **Fix:**
migration 10 adds expression indexes textually identical to `ORDER_CHRONO_*`
(`idx_qso_journal_chrono`, `idx_qso_journal_call_chrono`); the sort order and all write paths are
unchanged. Query-plan tests forbid `USE TEMP B-TREE FOR ORDER BY`, and a differential test
proves the order is identical to the unindexed order.

### V140-S1-02 — LoTW/eQSL matching scanned the journal per confirmation — CLOSED (software verified)

`UPPER(callsign) = UPPER(?)` disabled the index (≈ 188 ms per confirmation, ≈ 63 min for 20 000),
the database lock was held for the whole batch, and a confirmation updated every same-day QSO
with the same call, band and mode. **Fix:** `idx_qso_qsl_match`, input normalised in Rust,
a ±30 min UTC window when the report carries `TIME_ON` (across midnight UTC), "ambiguous"
(nothing marked) for several same-day candidates without a time, and chunks of 100 in separate
transactions with the lock released in between. Contract: `docs/LOTW_EQSL_CONTRACT.md` §6.

### V140-S1-03 — SCP knew only the alphabetically first 10 000 calls — CLOSED (software verified)

`rebuild_scp` read `ORDER BY callsign LIMIT 10000`, so a large journal lost every later call
(0 of 5 710 SP calls in the benchmark). **Fix:** `get_all_distinct_callsigns_for_journal`
without a limit or ordering.

### V140-S1-04 — schema version written in three places; no pre-migration backup — CLOSED (software verified)

`KNOWN_MAX_VERSION`, `BackupManager::SUPPORTED_SCHEMA_VERSION` and the migration list each held
the number 9. **Fix:** one `MIGRATIONS` table and `LATEST_SCHEMA_VERSION` derived from it. A file
database with pending migrations and at least one QSO is first copied to
`backups/pre-migration/` (validated, atomic, outside the 10-copy retention); a failed copy stops
the migration with the cause and leaves the file untouched (`docs/DATABASE_BACKUP_RECOVERY.md`
§1.4).

### V140-S1 residual risks

* The log view still loads the whole journal into memory after every save (`reload_qsos`,
  ≈ 1.6 s and ≈ 322 MB at 200 000 QSOs). This is Slice 2 (`STAGE-V140-S2-LOG-WINDOW`).
  **Resolved in `1.5.0`:** the log view runs on the in-memory `LogIndex` with an LRU page cache
  and applies QSO deltas; `reload_qsos` and the old in-memory log view are removed.
* At start-up `main.rs` seeds the SCP from `get_distinct_callsigns(50_000)`, a global and
  alphabetically capped query. `rebuild_scp` (journal switch) is complete; the start-up seed is
  left for a later slice. **Resolved in `1.5.0`:** `get_distinct_callsigns` has no limit.
* Band matching of confirmations compares the reported band in lower and upper case; a stored
  band with mixed case (e.g. `70Cm`) is not matched.
* Budgets are measured on the reference host only; other hardware may differ.

## 10. STAGE-V140-S17D — self-update of the portable archives and Windows installers (2026-11-28)

Fixed (software verified, archive layouts of the release jobs):

* **B-01** — the Linux portable `tar.gz` update walks the full state machine
  (`InspectingPackage → Staging → BuildingUpdatePlan → AwaitingApply → Applying`), knows the
  official files (`lib/*.so.*`, `rigctld`, `rotctld`, `README.txt`, `THIRD_PARTY_LICENSES/*`),
  flattens the `SPLogbook/` root that contains the `SPLogbook` binary, rolls back a failed
  replacement, releases the update lock, removes the archive and starts the new version, which
  waits (`--wait-for-pid`) until the old one has closed normally.
* **B-02** — the Windows portable ZIP carries `.splogbook-portable`, `splogbook-updater.exe`
  and Hamlib in `hamlib/bin/` (decision D3); the helper request is written outside `.staging`,
  the lock passes to the helper, the helper runs from a copy in `.update_helper/`, reads the
  parent process through Win32 (`OpenProcess`, `GetExitCodeProcess`,
  `QueryFullProcessImageNameW`) instead of `tasklist.exe` text, and starts the program again
  after a verified update or rollback. The PowerShell fallback checks `<root>\SPLogbook.exe`.
* **B-03** — `--check-health-startup` builds the health proof only from the identity of the
  running binary and exits with code 3 when `--expected-version`/`--expected-commit` differ.
* **H-01** — Inno Setup (`/CLOSEAPPLICATIONS /SUPPRESSMSGBOXES`) and MSI (`/qb`) run detached
  from the closing program (decision D2); the first start of the new version closes the
  transaction. An equal version is reported as "up to date", not as an error.

Limitations:

* **V140-S17D-L1 (P2)** — a portable 1.3.0 archive cannot update itself to 1.4.0, because the
  1.3.0 updater contains B-01/B-02. Workaround (decision D5): extract the 1.4.0 archive into a
  new, empty folder; the log and settings live outside the program folder. Self-update works
  from 1.4.0 to later 1.4.x.
* **V140-S17D-L2 (P3)** — after an Inno Setup or MSI update SPLogbook is not started
  automatically; the operator starts it when the installer has finished.
* **V140-S17D-L3 (P3)** — Inno Setup and MSI installs of 1.3.0 still use their own blocking
  delegation; when SPLogbook is running the installer may ask to close it.

## 11. Audit item F-09 (pre-release audit 2026-11-27) — self-update CI matrix and session lock (2026-11-28)

Not to be confused with the earlier `F-09` in section 1 (reference databases committed as
binaries).

* **CI** — the job `verify-portable-self-update` of `build-and-release.yml` takes the built
  `SPLogbook-Windows-x64.zip` (Windows runner) and `SPLogbook-Linux-x86_64.tar.gz` (Ubuntu
  runner), unpacks each into an installation of itself and updates it with the same archive
  through the production plan, state machine, Windows helper engine and the real
  `--check-health-startup` of the packaged binary (`tests/portable_update_archive_e2e.rs`,
  opt-in `SPLOG_RUN_PORTABLE_ARCHIVE_E2E=1`). Any file without an update class, a missing
  file or a rejected health proof fails the job; `publish-release` depends on it.
* **Session lock** — `<log>.session` is held under an exclusive operating-system file lock
  (`std::fs::File::try_lock`). A marker left without a lock means the previous session did
  not close; a locked marker means a second running instance, which gets a warning instead
  of a false crash report and never touches the marker of the first.

Residual risk: the matrix updates each archive with itself (same version). An update between
two different published versions is first exercised by the 1.4.0 → 1.4.x release.

## 12. STAGE-V140-S17E / S17F — QSL downloads, contests and ADIF (2026-11-29)

Fixed (software verified; LoTW, eQSL and HamQTH only against local test servers):

* **B-11** — the LoTW report query carries `qso_query=1&qso_qsl=yes`, needs HTTP 200 and an
  ADIF header and reports the login error page as a login error; only `QSL_RCVD=Y` /
  `LOTW_QSL_RCVD=Y` records are confirmations. The eQSL inbox is downloaded in two steps
  (page with "Your ADIF log file has been built", then the linked `.adi` on `eqsl.cc` over
  HTTPS).
* **B-12** — IARU HF takes the zone or HQ abbreviation from the received exchange (the prefix
  zone only when there is none), counts 160–10 m without WARC and CW/phone only, sorts QSOs
  canonically and uses the ITU zone / HQ multiplier kind.
* **B-13** — SP DX (decision D4: SP receives the serial, DX the voivodeship; both accepted
  when the operator's country is unknown; 160 m added), ARRL DX (state/province or power) and
  ARRL Field Day (a one- or two-digit transmitter count in the class, e.g. `10A`, and a
  separate 2–3 letter ARRL/RAC section field).
* **H-15** — POTA goes to `POTA_REF`/`MY_POTA_REF` when the record has another `SIG`/`MY_SIG`;
  the general ADIF import no longer copies a paper `QSLRDATE` into the eQSL date (the eQSL
  inbox path still does); `<EOH>` counts only before the first `<EOR>` and never inside a field
  value.
* **H-16** — Cabrillo band designators from 50 MHz, signed dB reports for digital modes
  (decision D6), dupes through the contest dedup key, `journal_id` in the contest session.
* **H-17** — HamQTH solar data need HTTP 200 and the solar flux or K index (replaced by NOAA SWPC in
  `v1.6.0` gate `3A`); `rebuild_scp`
  reloads MASTER.SCP; the awards matrix and the world map read the whole journal while the
  advanced filter is on.
* **M-01 / M-03 / M-08** — filtered ADIF export reports write errors and keeps `qso_extra`,
  ADX export keeps `qso_extra`; an over-long WSJT-X string moves the cursor past itself;
  sub-squares outside `A–X` are rejected.

Limitations:

* **V140-S17F-L1 (P3)** — the contest serial (`stx`) is not saved after every QSO nor matched
  with the highest stored serial after a crash (H-16, not in this stage).
* **V140-S17F-L2 (P3)** — without country files the contest window assumes DXCC 269, while the
  Cabrillo export uses 0 (H-16, not in this stage).
* **V140-S17F-L3 (P3)** — changing the contest in the drop-down during a session scores the
  Cabrillo `CLAIMED-SCORE` by the newly selected rules (H-16, not in this stage).
* **V140-S17F-L4 (P3)** — there is one contest session slot: starting a session in another log
  replaces the session of the previous log (its QSOs keep their `CONTEST_ID`).
* **V140-S17F-L5 (P3)** — closed in `v1.6.0` gate `3A`: HamQTH is no longer the source of space
  weather, and a missing index is shown as missing.
* **V140-S17F-L6 (P3)** — the IARU multiplier matrix shows only worked zones and HQ stations,
  not all 90 ITU zones.

## 13. STAGE-V140-S17G — GUI dialogs, modal gate and shortcuts (2026-11-29)

Fixed (software verified):

* **H-08** — removing a custom contest adjusts the edit index (`remove_custom_contest`); Save
  writes through `get_mut` and appends when the edited entry is gone.
* **H-09** — the command palette and the "Add cluster" dialog close after a command, Add or
  Cancel; the PSK Reporter command opens the PSK Reporter tab of Online Sync
  (`OnlineSyncUiState::active_tab`); palette buttons take the available width instead of
  `f32::INFINITY` (a NaN rectangle in an auto-sized window).
* **H-10** — the Edit QSO window has the fixed id `edit_qso_dialog`.
* **H-11** — candidate shortcuts with the same priority are tried with more required modifiers
  first, so `Ctrl+Shift+S` (statistics) is no longer shadowed by `Ctrl+S`.
* **H-12** — the journal manager, advanced filter and QSL designer lock the log database only
  for a single query, never while drawing or while a file dialog is open; the font scale
  slider and the backup number fields save `station_config.json` after the drag ends or the
  field loses focus.
* **H-13** — `SpLogApp::any_modal_open()` covers every dialog and editor and feeds the F-17
  modal gate and Esc; `Ctrl+PgUp`/`Ctrl+PgDn` are blocked while a modal is open; the focus
  context ids are attached to real widgets (`log_filter_input` logbook search,
  `filter_text_edit` cluster search, `settings_text_edit` cluster host, `station_settings_input`
  station callsign, `cw_text_input` CW terminal, `logbook_table` logbook table,
  `modal_dialog_focus` command palette search).
* **H-14** — the selection text colour in `egui::Visuals` comes from the palette
  (`readable_on(accent)` for a custom accent).
* **M-05** — a plugin catalogue entry must name a `.rhai` script (install and uninstall).
* **M-07** — `Ctrl+K` opens and closes the CW terminal, `Ctrl+D`/`B`/`M` toggle their panels; the
  "new PGA" badge uses the PGA of the station being logged.

Limitations:

* **V140-S17G-L1 (P2)** — the F-17 modal gate blocks both PTT intents (guard
  `f17_each_gate_blocks_both_intents`). With the wider set of modal windows, TX OFF from the
  keyboard (`Ctrl+F7`) and from the VFO "TX OFF" button is refused while any dialog is open:
  close the dialog first. The release after the main window loses focus is not affected.
  Closed in `1.6.0` (gate 7A, owner decision): TX OFF from the keyboard and from the button works
  with any window open. The gate still blocks TX ON, and the command palette with another dialog open.
* **V140-S17G-L2 (P3)** — the operator assistant has no text field, so the id
  `operator_assistant_text_edit` was dropped instead of attached; the
  `OperatorAssistantTextEdit` context is reached from the CW terminal input.
* **V140-S17G-L3 (P3)** — the logbook table takes the focus context only through Tab; a click
  on a row does not focus it, so global shortcuts keep working after a click.
* **V140-S17G-L4 (P3)** — sliders and colour pickers outside the Settings menu (CW speed,
  theme colour, cluster filters) still save on every change.
* **V140-S17G-L5 (P3)** — not in this stage: the remaining M-05 points (plugin memory key
  length, `eval` time budget, `https` and size limit for downloads, the installed-plugin list
  read from disk every frame) and the remaining M-07 points (wrong i18n keys for bulk delete,
  batch undo and the forecast accuracy label; stale prefix and azimuth after an unknown call;
  band plan changes do not refresh cluster badges; band map wrapping; CW repaint while
  sending; Online Sync height on a low window).

## 14. Pre-release audit Quick-Wins F-01 … F-04 (2026-11-29)

Done (software verified):

* **F-01** — `ScpEngine` keeps the calls in length buckets with a character-class mask per
  call; `ScpEngine::suggest_corrections` scans only `len - max_distance ..= len +
  max_distance`, drops calls whose mask rules out a match and computes the distance of ASCII
  calls without allocation, bit-parallel (`LevenshteinQuery`, Myers/Hyyrö, one `u64` per
  character). `bounded_levenshtein` (two stack rows `[u8; 33]`, early stop) is the general
  bounded distance; calls outside ASCII, which MASTER.SCP does not contain, fall back to the
  classic distance. The result is identical to the full scan (100 random distortions,
  non-ASCII and over-long calls). 65 000 calls in the unoptimised test build: 0.07–0.9 ms per
  query (best of 20 runs, own test binary `tests/scp_correction_perf.rs`), against 105–240 ms
  for the previous full scan with a copied call list. Previous QSOs of the typed call come from
  `LogViewState::previous_qsos` (call → positions in the in-memory journal, rebuilt once per
  log revision) instead of an SQL query under the log lock on every key.
* **F-02** — the command palette search field (`modal_dialog_focus`) gets the focus in the
  first frame after opening (`ChromeState::open_command_palette`); arrows and Enter select and
  run a command without the mouse.
* **F-03** — the shapes of the map layers are kept in `WorldMapState` and are built again only when
  their key changes (projection, canvas, zoom, pan, map colours, locator grid, pixels per point);
  `DxSpot::coords` is filled once when a spot is accepted (cluster, own spot, plugin spot).
* **F-04** — `OnlineSyncUiState::uploads` allows one upload per service, each with its own
  cancel flag and batch counter; the service button is disabled during its upload and shows a
  progress bar and Cancel.

Limitations:

* **V140-QW-L1 (P3)** — the user brief asked for buckets `len - 1 ..= len + 1`; the program
  allows a distance of 2, so the buckets are `len ± max_distance` to keep the suggestions
  identical to the full scan.
* **V140-QW-L2 (P3)** — a spot that arrived before the country files were loaded has no
  position and stays off the map until it is spotted again.
* **V140-QW-L3 (P3)** — previous QSOs are read from the log in memory, so they are exactly as
  current as the logbook table (saving, editing, deleting and importing QSOs refresh it); a
  change made to the database file by another program shows up only after the next reload of
  the log.
* **V140-QW-L4 (P3)** — Cancel stops the batches that follow; the batch in flight finishes and
  is reported as before.
* **V140-QW-L5 (P3)** — the `[u8; 32]` stack Levenshtein of the brief alone kept the slowest
  query at 1.1–1.3 ms on one thread but above 2 ms next to the parallel library tests; ASCII
  calls therefore use the bit-parallel variant, and the timing test runs in its own binary.
  Short queries (3 characters) with a distance of 2 remain the slowest case (0.9 ms).

## 15. Release `1.5.0` — resolved items and known limitations (2026-12-23)

Resolved in `1.5.0` (software verified; details in [`CHANGELOG.md`](../CHANGELOG.md)):

* **Large logs** — the V140-S1 residual risks of §9 for the log view and the start-up SCP seed
  are closed: one SQLite writer with a read-only pool (`DbHandle`), migration 12, `LogIndex`
  with an LRU page cache, a window-first start and streamed exports; all 19 D-13 budgets are
  met on 200 000 and 500 000 QSO logs (reference host only).
* **Invented frequency** — a QSO without a known frequency is saved without one instead of
  with `14.025 MHz` (GitHub PR #15).
* **Return to the previous version after a migration (D-10)** — see
  [`DATABASE_BACKUP_RECOVERY.md`](DATABASE_BACKUP_RECOVERY.md) §1.4a.

Known limitations of `1.5.0` (each is tracked for a later release):

* **V150-L1 (P2) — radios without a PTT state read-back stay fail-closed. Resolved in the `1.6.0`
  line (gate 5A).** Hamlib answering `RPRT -11` to the PTT query, or a Kenwood TS-890S/TS-990S that
  does not answer `RX;`, cannot confirm RX after `PTT OFF`. The TX arbiter still enters `Unknown` and
  refuses a new `PTT ON`; no RX state is assumed. The "TX state" window now sends `PTT OFF` and reads
  the state, and when the radio does not answer, the operator can confirm receive. The confirmation is
  needed after every transmission started from the program (V160-L27).
* **V150-L2 (P2) — the schema migration 11 → 12 runs before the main window opens. Resolved in the
  `1.6.0` line (gate 5B).** On a log of about 500 000 QSOs the first start after upgrading took about 30
  seconds with no window. Now a window explains the change, starts only after "Update" and shows the
  current step, the place of the copy and the elapsed time (V160-L36).
* **V150-L3 (P3) — `PTT OFF` had no priority inside `RigHub`. Resolved in the `1.6.0` line (gate 5A).**
  `PTT OFF` no longer waits for the hub or for the command queue of the radio. It interrupts a running
  `poll()`, waiting for an answer and reconnecting, but never a frame that is being written, and it
  cancels every earlier `PTT ON` of that radio.
* **V150-L4 (P3) — the CAT diagnostics window did not record every PTT frame. Resolved in the `1.6.0`
  line (gate 5A).** The TCI frames received while waiting for the answer to a PTT command were missing;
  the sent ones were recorded. The Hamlib `T 0` sent when the connection closes was already recorded.
  A test compares the frames of all eight backends with the wire.
* **V150-L5 (P3) — no native window decorations on GNOME Wayland.** The main window does not
  draw client-side decorations (CSD) under GNOME on Wayland.
* **V150-L6 (P3) — FlexRadio without an active slice. Resolved in the `1.6.0` line (gate 1A).** The
  backend reported a placeholder 14.000 MHz, which could reach a QSO on 20 m. Now it reports no frequency.
* **V150-L7 (P3) — a configured radio that returns no readings. Resolved in the `1.6.0` line (gate 1A).**
  The VFO fell back to its start value every frame, so a frequency taken from a clicked spot or WSJT-X
  was lost and the QSO was saved without it. Now that frequency stays until the first real reading.
* **V150-L8 (P3) — QSOs saved before `1.5.0` with the invented `14.025 MHz`. Resolved in the `1.6.0` line
  (gate 5B).** "Log check" in the Log menu finds them and clears the frequency only in the QSOs that the
  operator ticks. They are never corrected by themselves (V160-L33).

## 16. `1.6.0` development line — confirmations, spot marks and contests (2026-12-24)

* **V160-L1 (P3) — older QSOs stored with a `V` or lowercase `y` confirmation are not counted.**
  Up to `1.5.0` an ADIF import stored `QSL_RCVD`, `LOTW_QSL_RCVD` and `EQSL_QSL_RCVD` exactly as
  written in the file, while the award counters, the log filters and the statistics accept only
  `Y`. New records (ADIF import, LAN Sync) are now stored with `Y` for `V`, `v` and `y`. Records
  that are already in the log are **not** changed: no start, read, import or edit of another field
  rewrites them, so they still do not count as confirmed. Workaround: open the QSO and set the
  field to `Y`, or export the journal to ADIF (the export writes `Y`) and import the file into a
  new journal. **Resolved in the `1.6.0` line (gate 5B):** "Log check" lists these QSOs, says how many award
  items they add and stores `Y` in the ticked ones.
* `DXCC = 0` (ADIF: no entity, for example a `/MM` station) no longer counts as a worked entity in
  the DXCC counters, the DXCC Challenge, 5BDXCC and Marathon views or the "new entity" marks. The
  value stays in the record.
* **V160-L3 (P3) — a contest multiplier that is only in the exchange stays "possible".** The mark
  `⚐` is not a promise. A US state, a Canadian or Spanish province, a Polish voivodeship, a DOK, a
  Swiss canton, a Ukrainian oblast, a licence year and every ITU zone of the IARU HF contest are
  known only after the exchange. A CQ zone is certain only when the country files give one zone for
  the whole country, so stations in the USA, Canada, Russia, China, Australia and other large
  countries have a possible zone multiplier until all zones of the country are worked on the band.
* **V160-L4 (P3) — IARU HF headquarters stations.** Only a callsign that ends with `HQ` is shown as a
  possible headquarters multiplier. Society stations with other calls and IARU officials (`AC`,
  `R1`, `R2`, `R3`) are shown like any other station; the score counts them from the exchange.
* `/MM` and `/AM` stations and callsigns of an unknown country have no country and no zone, so a spot
  shows no multiplier that depends on them, neither certain nor possible. A zone from the exchange and
  the WPX prefix stay.
* **V160-L6 (P3) — mobile stations in contests with unclear rules.** The score changes only where the
  rules of the organiser say so (CQ WW, ARRL DX for stations from the USA and Canada, All Asian DX,
  CQ 160). Left as before, because the text can be read in more than one way or does not mention such
  stations:
  * ARRL DX for a station outside the USA and Canada that works `/MM` with a US or Canadian call: the
    state still counts.
  * IARU HF: the general ARRL rule on "contact credit only" for `/MM` and `/AM` does not say whether
    the ITU zone counts; the program counts it.
  * CQ WW does not mention `/AM`, so the country counts. The other contests do not mention these
    stations; the rules of the Helvetia contest were not checked.
  A spot shows no multiplier in these cases, while the score may count one after the QSO.
* **V160-L5 (P3) — what a spot alert does not know.** An alert is as good as the spot:
  * It knows the callsign as it was spotted. A misspelled callsign alerts like a real one; the
    condition "independent reports" makes this less likely.
  * A cluster line has a time without a date and with one-minute accuracy. A spot without a readable
    time is judged only by the time at which the program received it.
  * Spots from before the connection to the node do not alert, also when they are really new to
    the operator. They are in the list with their marks.
  * The LoTW condition and filter use the public list of the last upload dates. A recent upload does
    not mean that the station uploads every callsign or will confirm the QSO. The exact callsign is
    checked; `SP6INA/P` is not `SP6INA` unless the rule says so. The list is as old as the last
    manual update of the online databases, and its date is shown.
  * The sound is silent during transmission only when the program knows about the transmission: its
    own PTT or the state read from the radio over CAT. VOX or a foot switch without CAT is unknown,
    and then the sound plays.
  * WSJT-X / JTDX decodes alert only on CQ calls and only for rules that choose this source.
  * The history is kept in memory (the latest 200 alerts) and is empty after a restart.
  * During a contest an alert waits until the QSOs of the session are loaded. If they cannot be read,
    alerts use the award status, and rules with a contest status stay silent until the next successful
    read (tried every 10 seconds).
  * Only the last deleted rule can be restored with undo, and only when the list has fewer than 50
    rules.
* **V160-L7 (P3) — no SOTA online data.** The SOTA service requires prior consent before a program
  connects to its API, and SPLogbook does not have it yet. Until then the program does not contain the
  address of the service: there are no SOTA spots, and the plugin function `sota_lookup` answers with
  an error that says why. References typed by hand, the ADIF import and export and the SOTA CSV
  export work as before.
* **V160-L8 (P3) — commands in the callsign field and what the radio can do.** `FT8`, `FT4` and
  `PSK…` set the data mode of the radio with rigctld, TCI and the native CAT drivers; with FLRig and
  in the two-radio setup the mode of the radio stays as it is and the preview says so. The `FT8` and
  `FT4` buttons of the VFO panel work in the same way.
* **V160-L9 (P3) — limits of Call History.**
  * A file has at most 64 MB and 1 000 000 lines; a larger one is refused with the reason, and a
    line longer than 4096 bytes is skipped and listed. `UserText` joined from many lines of one
    callsign is cut at 65 535 bytes. The history is kept in memory only while a
    contest session is running (about 16 MB for 100 000 callsigns).
  * The directive `!!ValidateArrlSection!!` is reported as unknown and has no effect.
  * A quotation mark is an ordinary character: N1MM files have no quoted values.
* **V160-L10 (P3) — cut numbers.** `4` and `6` have no cut form in the sources that were checked.
  Some old tables use `B` for `6`; here `B` is `7`, as in most of them. The preview always shows
  the digits before the QSO is saved.
* **V160-L11 (P3) — limits of undo.** An operation on more than 2048 QSOs at once does not store the
  versions of the QSOs in the history: such a deletion can be undone only until the program is
  closed, and the program warns about it before the deletion. Until then the copy of the QSOs survives a
  refused undo, a write error and a change of the log; only the last 20 such copies are kept. The copy
  belongs to its log: when that log was deleted, the QSOs cannot be restored from it. An import and
  changes from other stations are shown in the history, but `Ctrl+Z` does not undo them.
* **V160-L12 (P3) — profiles that switch the radio.** A set is a copy of the settings: a later change
  of the CAT or CW settings does not change it until it is saved again. A CAT set keeps the programs
  to start and the network addresses in the settings file on this computer, and they never go to a
  layout file. A profile does not switch the voice keyer, the rotator and the audio devices.
* **V160-L13 (P3) — limits of the online data.**
  * PSK Reporter does not confirm a report, so the program shows "sent", not "accepted". SNR values
    of PSK Reporter and RBN are measured differently and are not compared.
  * The program knows about a transmission from its own PTT or from the radio over CAT. After a
    transmission with VOX and no CAT it does not ask PSK Reporter by itself; **Check now** works.
  * The hourly limit for reporting the same station is kept in memory and is empty after a restart;
    the five-minute interval between packets is not.
  * The entry form and the contest window do not ask whether a contact went through a repeater or a
    satellite. Reports to PSK Reporter leave out the satellite segments (10 m to 13 cm) and the FM
    repeater segments of 10 m and 2 m in the IARU Region 1 band plans, in every region. Outside them
    the program does not know the path: a repeater on 6 m, 70 cm or 23 cm is kept out only by the FM
    switch, which is off by default. Good direct contacts inside these segments are not reported.
  * WWV lines were checked with the format of DXSpider. Other node software may write them
    differently; an unknown line is ignored.
* **V160-L14 (P3) — limits of the calendar.** The program reads only the files that the operator loads
  and does not refresh them; a file older than 30 days is marked. An event with a time without a zone
  or with an unknown zone is shown as uncertain and cannot have a reminder. A recurrence with rules
  that the program does not support shows only its first date, marked as uncertain. A contest is
  matched with the rules of the program only when the whole name is the same. A callsign is read from
  a title only when it is certain, so some DXpeditions have no "needed" information.
* **V160-L15 (P3) — approximate places on the maps.** RBN gives no locator of a skimmer, and a cluster
  spot gives none of the station or of the person who reported it. Such a place is the centre of the
  country from the country files, so in a large country it can be thousands of kilometres away. The
  program marks it with an open mark or the word "about" and never shows such a skimmer as the farthest
  receiver. The country on the card of a point is also a guess from the nearest centres. The distance,
  the azimuth, the model and the twilight in "Where to call now?" use the same centres.
* **V160-L16 (P3) — limits of the antenna and power comparison.** The two states are transmitted one
  after the other, so the difference also contains the change of propagation; the window says so. The
  program does not know what is connected: the result is as good as the switches entered by the
  operator. Reports are kept in memory only (24 hours, at most 10,000), and collecting is off after
  every start. Method, sources and margins: `docs/ANTENNA_COMPARISON.md`.
* **V160-L17 (P3) — limits of "Where to call now?".** The list is as good as the spots and the reports:
  * A station that nobody spotted in the chosen time is not in the list. A misspelled callsign can be.
  * The propagation model is simplified (one path, the solar flux and K of the moment, no antenna,
    power or noise). It is worth at most 10 points, less than any measurement, and it has no value for
    the bands above 6 m.
  * Without reports of the own signal (PSK Reporter reading off, no RBN spots) the program cannot say
    whether the station would hear the operator, and it says "no data".
  * The list is counted at most every 10 seconds and waits as long as the pointer or the keyboard focus
    is on it. The text of each position shows the age of its data.
* **V160-L18 (P2) — JS8Call QSOs stored by `1.5.0` and earlier have invented reports and times.** Those
  versions read field names that JS8Call does not send. Every QSO received from JS8Call was stored with
  the report `+0` in both directions (or the received SNR, when there was one), and with the moment of
  receipt as the start time; the end time, the operator and the station callsign from JS8Call are
  missing. New QSOs are stored correctly. Records that are already in the log are **not** changed: the
  program cannot tell an invented `+0` from a real one. "Log check" lists the JS8 QSOs with `+0` both ways,
  but proposes no value. JS8Call keeps its own log (`js8call_log.adi`) with the right values; correct the
  QSOs by hand or compare the two files.
* **V160-L19 (P3) — limits of the WSJT-X / JTDX window.** WSJT-X does not confirm a command: "accepted" is
  read from its next status, and "no reaction" may mean Accept UDP requests is off. A reply goes only to
  a decode of the last two periods. The list of stations to call is empty after a restart. In Fox mode
  the program does not call, because WSJT-X has its own queue. Checked with simulated programs built from
  the published message descriptions, not with recordings of real programs.
* **V160-L20 (P3) — limits of JS8Call.** Quick replies fill in the text and need a second click to send,
  because the exact text is shown first. An older version cannot be stopped from outside and has no
  heartbeat command; the program says so. After a broken connection the program does not know whether the
  message was sent. Messages are kept only until the program is closed.
* **V160-L21 (P3) — limits of FLDigi.** FLDigi sends a logged contact as a single UDP packet without a
  confirmation: when SPLogbook is not running, the contact stays only in the log of FLDigi and can be
  imported from its ADIF file. "Copy from FLDigi" gives the entry form only the main mode for variants that
  the form does not store (`QPSK63` becomes `PSK`, `MFSK16` becomes `MFSK`); a contact logged in FLDigi keeps the
  full variant.
* **V160-L22 (P2) — uploads and downloads were not checked with real services.** LoTW, eQSL, QRZ, Club Log,
  HamQTH, HRDLog, Wavelog and Cloudlog were replaced by programs on the same computer, written from the public
  descriptions and the source code of the servers. Points that are not established are listed in
  [`CLOUD_SERVICES_CONTRACT.md`](CLOUD_SERVICES_CONTRACT.md). An unexpected answer is reported as unknown, never as
  a success.
* **V160-L23 (P3) — QSOs that a service cannot replace.** LoTW and eQSL do not take corrections from the
  program, so a QSO changed after sending is only marked. In Club Log a corrected callsign leaves the old
  contact there. Changing a sent QSO and undoing the change leaves the mark "changed".
* **V160-L24 (P3) — full reads.** Confirmations from QRZ and Wavelog and the matches from Club Log are read whole
  every time, because the services do not show a later confirmation of an old QSO among the new ones. With
  200,000 QSOs, 30% of them confirmed, this is about 240 requests to QRZ and 200 to Wavelog; "Compare with
  QRZ" reads the whole log, about 800 requests. The reads can be stopped; nothing is
  stored from an interrupted read, except Club Log, which continues from the same page.
* **V160-L25 (P3) — Wavelog and duplicates.** Wavelog recognises a duplicate by the callsign, the minute, the band,
  the mode and the station, but not inside one request. Two identical QSOs in the log are therefore stored
  there twice when they go in one batch.
* **V160-L26 (P3) — what can still be confirmed.** The list is counted for DXCC only. "It is not known how the
  station confirms" means that the program has no information, not that the station does not confirm.
* **V160-L27 (P2) — a radio without a PTT reading.** After every transmission started from the program its
  state is "TX unknown", and the next `PTT ON` is refused until the operator confirms receive in the "TX
  state" window. The program cannot check whether the operator is right. There is no "do not ask again".
* **V160-L28 (P2) — transmit safety was checked only with simulated radios.** The software cannot stop a
  radio that does not receive the command: a broken cable, a computer that hangs or a radio that ignores
  CAT leave it transmitting. The program does not replace a hardware transmit interlock or the time-out
  timer of the radio. What to check on a real radio: [`HARDWARE_VALIDATION_MATRIX.md`](HARDWARE_VALIDATION_MATRIX.md) §5.
* **V160-L29 (P3) — limits of stopping a transmission.** The time limit and the countdown apply only to a
  transmission that the program started. "STOP TX" sends `PTT OFF` also to a radio that reports a
  transmission from its microphone or foot switch, but the radio may keep transmitting while the switch is
  held; the program then names the radio. It reaches WSJT-X / JTDX only when they are connected over UDP.
* **V160-L30 (P3) — a frame that is being written is finished first.** `PTT OFF` waits for the end of that
  frame, because half of a command could make the next one unreadable. A Hamlib voice or CW command that
  `rigctld` is executing is not interrupted.
* **V160-L31 (P3) — Icom CI-V without echo.** The answers `FB` and `FA` carry no command number. Without an
  echo on the bus the program can only count the answers in order, and a lost answer is given up after a
  time limit. `PTT` is therefore always confirmed by reading `1C 00`, never by `FB` alone.
* **V160-L32 (P3) — FlexRadio confirms receive only with a new state.** The SmartSDR API has no question
  about the current transmitter state; the radio reports every change. After `xmit 1` the program therefore
  accepts `READY` or `RECEIVE` only when the radio sent it after answering that command. When the radio
  reports nothing, also after refusing `PTT ON`, `PTT OFF` is sent, but the state is "TX unknown" until the
  radio reports receive or the operator confirms it. The order of the messages was not checked on a real radio.
  The state `NOT_READY` (the radio says that it cannot transmit now) is not taken for receive either: the
  state then stays "TX unknown" until the operator confirms receive.
* **V160-L33 (P3) — limits of "Log check".** The program cannot tell an invented `14.025 MHz` from a real CW
  contact on that frequency, so it only shows such QSOs. An unknown value is cleared or left empty, never
  guessed. A QSO changed since the preview is skipped. A repair larger than the change history can be
  undone only until the program closes, and later from the copy of the database made before it. A repair
  sends nothing: a QSO that a service already has is marked "changed after sending", and a QSO that a
  service refused does not return to the queue by itself.
* **V160-L34 (P3) — "Safe for spreadsheets" does not protect every program.** The apostrophe at the start of a
  text is understood by the common spreadsheets, but some programs show it as a character or drop it when
  the file is saved again. Other programs that read the CSV file get the apostrophe too: switch the option
  off for them.
* **V160-L35 (P2) — the network login of Kenwood radios was checked only with simulated radios.** The login
  follows the published command reference of the TS-890S and TS-990S. The protocol sends the account and the
  password without encryption, so use it only in your own network or through a VPN.
* **V160-L36 (P3) — limits of the migration window.** It appears only for a log with QSOs that needs a new
  form; an empty log is rebuilt without it. There is no percentage for the steps of the migration, because
  the program does not know it; a bar is shown only while the database is copied. A step cannot be paused:
  closing the window rolls it back, and the next start continues from it. The window was checked without a
  real screen.
* **V160-L37 (P3) — QSOs from before `1.6.0` without an own callsign.** The program does not fill them in by
  itself at the start. They get the callsign of their logbook when that callsign changes or the logbook is
  deleted, or in "Log check" when the operator ticks them. For a logbook without a callsign they stay empty.
  When the settings and the logbook have different callsigns already at the start, the program asks which one
  these QSOs were made with (gate 5B.1). It cannot see a difference that is gone: when `1.5.0` had already
  written a wrong callsign to the logbook, or the settings were changed back before the update. A QSO without
  an own callsign that was deleted earlier and is brought back after the question is closed gets the callsign
  of its logbook in files and uploads.
* **V160-L38 (P3) — a second running program on Windows.** The detection of another SPLogbook with the same log
  was corrected for the file locks of Windows, but checked only on Linux.
* **V160-L39 (P3) — another program can cut off D-Bus on Linux — FIXED in `1.6.0`** (`RUSTSEC-2026-0724`,
  `RUSTSEC-2026-0740`, `RUSTSEC-2026-0741`, `RUSTSEC-2026-0752`). One message from a program on the same computer could stop the support
  for screen readers or the access to the system password store, or use up memory. The advisories name no loss of
  data and no code execution. `1.6.0` has `zbus 5.19.3` and `zvariant 5.15.2` with the fixes. Version `1.5.0` is
  affected; Windows is not ([`SECURITY_PROCESS.md`](SECURITY_PROCESS.md) §2).
* **V160-L40 (P2) — Czech, Slovak and Ukrainian are marked `beta`.** No speaker of these languages has checked the
  interface and the manual yet. Amateur radio terms without a source in the language are listed in
  [`TRANSLATION_GLOSSARY.md`](TRANSLATION_GLOSSARY.md). Report a mistake with "Report a translation error…" in the
  language menu.
* **V160-L41 (P3) — the new languages and older versions.** `1.5.0` does not know `cs`, `sk` and `uk`: after a return to
  it the interface is in Polish. The other settings are kept, and the language can be chosen again.
* **V160-L42 (P3) — the first start on Windows is in Polish.** Without a settings file the program takes the language of
  the system only on Linux (`LC_ALL`, `LC_MESSAGES`, `LANG`). On Windows the language is chosen in the first step of
  the wizard, as before.
* **V160-L43 (P3) — errors of the REST API stay in Polish** in every language of the interface, as before.

* **V160-L44 (P1) — nothing of the radio control of `1.6.0` was checked on a real radio.** Reading and setting
  VFO A, VFO B and split, the confirmation of PTT and the refusals were checked only with simulated radios
  written after the manuals and after Hamlib. The list of trials for the owner is in
  [`HARDWARE_VALIDATION_MATRIX.md`](HARDWARE_VALIDATION_MATRIX.md) §6. What each radio can do is in `Native CAT.md` §16.1.
* **V160-L45 (P1) — an interrupted hardware test (HIL) can leave the transmitter on.** When the HIL mode is
  interrupted while the radio transmits (closed program, `Ctrl+C`, lost connection), nothing guarantees PTT OFF. The
  code was not changed, because the HIL mode has never been started and is not available in the program. **It must be
  corrected before the first HIL run.**
* **V160-L46 (P2) — sources of the commands.** The CAT manuals of the Kenwood radios, the FT-710 and the FT-450D could
  not be downloaded, so their commands follow the source code of Hamlib. For the FT-710 and FTX-1 it was not
  confirmed that the mode can be read separately for VFO B.
* **V160-L47 (P2) — radios without a command for the other VFO.** Elecraft K3, K3S, KX3 and K4, the FT-991A, the FT-891 and
  TCI programs always receive on VFO A, so "⇄ A/B" exchanges the frequencies. The KX2 and FlexRadio have no such command and
  the button is disabled. An Icom does not tell the letter of the VFO: after a change on the radio the program shows
  the right frequency and mode, but not always the right letter. Radios that do not answer which VFO is in use show no
  frequency until they do, and "Test the connection" shows the frequency of VFO A only.
* **V160-L48 (P2) — split in Hamlib and FLRig.** Hamlib switches split on by itself while the transmit frequency is set.
  The program switches it off again at once, but the radio can stand in split for a moment. FLRig carries out commands
  from a queue, so the result is known only from the next reading.
* **V160-L49 (P2) — split in FlexRadio needs two slices of the same client.** When SmartSDR runs as a separate client, its
  slices belong to it, and SPLogbook refuses split with an explanation instead of changing them. Tuning a slice whose
  number was typed in the settings does not check the owner, as before.
* **V160-L50 (P3) — unknown values.** A radio that does not report its mode leaves the mode of the form as the operator
  set it. A program connected through the CAT sharing port gets `RPRT -11` for a value that the radio has not reported. The
  digits in the VFO panel then show the start value with "MHz ?". QSOs written by older versions with names such as
  `DATA-U` are not changed.
* **V160-L51 (P3) — limits of CAT sharing.** At most 16 programs at a time; a connection without any command for
  30 minutes, or one that does not read its answers for 2 seconds, is closed, and its PTT is released.
* **V160-L52 (P3) — a PDF or GPX file is built in memory.** For a log with hundreds of thousands of QSOs the export
  needs a lot of memory for a moment. Only one such export runs at a time. Writing the file in parts is planned
  for `1.7`.
* **V160-L53 (P2) — sound and the second start on Windows were checked only by tests and by reading the code.** To
  see on Windows in gate `#8`: playing a voice message and a QSO recording to the end and stopping it, playing the
  same file again and deleting it afterwards, the message of a device that is in use, and the window that says
  that SPLogbook is already running. A recording made on Windows is kept in the memory of the system, so after a
  crash of the program nothing of it is left; on Linux the recorded part comes back at the next start. `rigctld` started
  by the program ends with it after a crash only on Linux; on Windows it has to be ended by hand, which is planned for `1.7`.
* **V160-L54 (P3) — photos of stations.** The photo is downloaded only after "Show the photo", only over `https://`
  from a public address, without redirections, as JPEG or PNG up to 8 MB. When the computer reaches the Internet
  only through a proxy, the photo opens only in the browser.
* **V160-L55 (P2) — a weak password of the LAN connection can be guessed.** Somebody who records the traffic in the same
  network can try words against the recorded start of a connection, without asking the stations. Use a long random
  password and only your own network. A key exchange that prevents this changes the protocol and is planned for `1.7`.
* **V160-L56 (P2) — gates of the packages in CI check less than their names say.** The AppImage job passes when the
  runner has no `/dev/fuse`; the job "MSI E2E" checks only the checksum and the size of the file and never installs it;
  29 of the 34 negative RPM trials stop on the vendor name before the error that they should show; two negative trials
  of Flatpak always pass. Installing and removing the packages is therefore checked by hand before a release. The
  workflows are to be corrected in `1.7`.
* **V160-L57 (P2) — the plugin catalogue has no signature.** It comes over HTTPS from the repository of the program, and
  every script is checked against the sum in it, but there is no separate key. A signed catalogue is planned for `1.7`.
  The two permissions of plugins (antenna, entry form) are common to all plugins; permissions for each plugin are
  planned for `1.7` too.
* **V160-L58 (P3) — commands to the radio wait without a limit.** When a radio answers slowly, every change of the
  frequency or the mode from the window waits in its own task, and their number has no limit. Switching the transmitter
  on and off does not use this path. A limited queue is planned for `1.7`.
* **V160-L59 (P3) — an update interrupted on Windows.** When the helper itself is killed half-way, the next start
  of the program says so and names the folder with the copy, but does not repair the files. Repairing them at the start is
  planned for `1.7`. While the helper still works, the start of the program leaves its files alone.
* **V160-L62 (P2) — two programs with one log, one of them older.** Only `1.6.0` and later announce that they have the log
  open. An older version can still replace the file; the newer one then notices it and asks. Use one version on one log.
* **V160-L63 (P3) — the PowerShell way of the Windows update was checked only by reading and by the format of its journal.**
  A real run belongs to gate `#8`.
* **V160-L60 (P3) — small remarks of the last review.** About 250 small remarks are postponed to `1.7`: names for
  screen readers in some windows, messages in rare errors, limits of rare data and comfort of windows. None of them
  touches the transmitter.
* **V160-L61 (P3) — the quick filter in a very large log.** Since `v1.6.0` it also looks for RDA, DOK and other
  programmes, which have no index. With 500,000 QSOs the result comes after about 0.35 s instead of 5 ms, and the time
  grows with the log. The search runs in the background, so the window does not wait. An index needs a new version of
  the database: `1.7`.

## Transmit policy and current limitations (`1.4.0`)

* **GUI PTT ON is active and explicitly gated; plugin automation stays fail-closed.** Desktop
  sessions can request TX ON via `Ctrl+Shift+F7` or the VFO panel button, guarded by the
  single-TX `TxArbiter`, exact-modifier matching (bare `F7` does nothing), all input gates (text
  focus, IME, modal dialogs, window focus), and a service-level TX watchdog (30 to 600 seconds, set in
  the CAT settings for each radio, 180 by default). Rhai plugin
  automation (`PluginAutomation`) stays fail-closed (`NotEvaluated`) independently of interactive
  GUI PTT ON. Receive-only profiles (`capabilities.ptt == false`, e.g., `IC-R8600`, `FLEX-6700R`,
  `IC-706MKIIG`) disable the VFO PTT buttons and are rejected in `RigHub` before entering
  `TxArbiter`. Hardware bench validation (HIL / NATIVE-7B) remains unexecuted
  (`HARDWARE_BEHAVIOUR_NOT_VERIFIED`).
* **PTT OFF is a safety action.** `Ctrl+F7` works while a text field has focus and with a dialog open; it
  needs the focus of the program window and no IME composition. STOP TX works always. `Ctrl+F7` cancels pending
  `requesting` claims, clears the TX watchdog, and is delivered in `requesting`, `releasing` and
  `unknown` states as one bounded command. It is refused only when another radio owns the
  transmitter.
* **CW and the voice keyer are operator paths.** They use the TX arbiter (CW takes a
  time-bounded lease) and the F-17 input gates. Local WinKeyer and DTR keying, contest macros,
  the CW terminal and CAT CW text all take the same lease before keying; a refused lease sends
  nothing and shows a warning. Stop and abort are always allowed and release the lease.
* **WSJT-X, JTDX and JS8Call transmit only after a click or a key of the operator.** One action is one
  command; a held key counts once, and nothing is repeated later. Alerts, rules, plugins, the REST
  API, the list of stations to call and a reconnection never send a command. The command does not go
  out when SPLogbook transmits or does not know the state of the transmitter. JS8Call needs a separate consent and works
  only on the same computer. FLDigi never transmits from this program. Stopping is always allowed.
* **QSOs from other computers.** WSJT-X, JTDX and JS8Call have no password. Without a question the
  program saves only QSOs from this computer and from the addresses that the operator added in the
  WSJT-X settings. The sender address of a UDP packet can be forged, so the list does not replace a
  firewall. A refused address is remembered until the program is closed. After an update from `1.5.0`
  the list is empty, so a program on another computer asks once.
* **DX cluster.** At most 10,000 lines and spots wait for the window; later ones are lost and the
  cluster panel shows how many spots. The callsign is sent once for each connection, so a node that
  asks for it again later, or asks for a password, gets no automatic answer. An own spot is reported
  as sent after it was written to the connection; the node does not confirm it.
* **Damaged settings.** A value that cannot be read goes back to its default, the previous file is kept
  next to it as `station_config.damaged-<time>.json`, and the program names the values. A radio whose
  connection cannot be read is left out. A file that is not JSON, or one from a newer program, is still
  refused as a whole.
* **Watchdog.** A transmission started from the program that lasts longer than the time limit (30 to
  600 seconds, 180 by default) is ended by the rig service with `PTT OFF`, up to three times. When the
  radio does not confirm receive, the transmitter state stays unknown.
* **Contest rule coverage (31 presets in `RULES`: 21 verified across 15 families, 10 fail-closed).**
  Twenty-one presets covering fifteen contest families (`SP DX`, `CQ WW CW/SSB`, `CQ WW RTTY`,
  `CQ WPX CW/SSB`, `CQ WPX RTTY`, `CQ 160m CW/SSB`, `IARU HF`, `ARRL DX CW/SSB`, `WAG`,
  `Ukrainian DX`, `King of Spain CW/SSB`, `Helvetia`, `EU HF Championship`, `Marconi Memorial
  HF CW`, `All Asian DX CW/SSB`) have verified scoring, WAE/regional multipliers, and
  `CLAIMED-SCORE` export. Ten remaining presets without complete verified tables or dedicated UI
  (`VHFUHF (SP)`, `WAE DX Contest`, `RSGB IOTA Contest`, `ARRL Field Day`, `Scandinavian Activity
  Contest`, `OK/OM DX Contest`, `JIDX Contest`, `RDA Contest`, `BARTG HF RTTY`, `NA RTTY Sprint`)
  remain explicitly fail-closed with an in-app warning banner and omit `CLAIMED-SCORE`.
* **WAE and the Italian islands off Africa.** QSOs with Lampedusa (`IG9`) and Pantelleria (`IH9`)
  do not count for the WAE award, neither as their own entity nor as Italy. The DARC country list
  does not name them and they lie in Africa, so this is the cautious choice: the program never
  shows a WAE entity that DARC may refuse.
* **External feed boundaries.** The program does not contact the SOTA service (V160-L7);
  POTA and WWFF spots are available and off by default. Space weather from NOAA SWPC is shown with
  its age, and a missing, outdated or invalid value is marked and never invented. The services
  contacted in the background are listed in the **Data sources** window.
  LoTW and eQSL download endpoints require credentials in query parameters per upstream
  contracts (confined via `SecretUrl`, disabled redirects, and redacted errors).
* **Hardware, packaging and updater boundaries.** `Icom IC-706MKIIG` keeps TX, RIT, split
  frequency and power disabled fail-closed. If a delegated Windows installer rollback cannot
  complete, the updater reports `ManualInterventionRequired` instead of claiming success.
  Unix updater preflight reports `DiskSpaceReading::Unknown` rather than fabricating free disk
  space.
* **Interrupted updates.** A Linux portable update that was interrupted (crash, power cut) is finished at the next
  start, before the window opens: the old version comes back, or the new one is kept when all its files
  are in place. Checksums decide, not the progress record. On Windows portable the helper restores the old
  files by itself; when the helper is killed half-way, the next start only says so and names the backup
  folder `.rollback`, because an automatic repair at that point is not implemented yet. The result of the
  last update is shown in the window. Replacing many files is not atomic when the power fails.
* **The update from `1.5.0` to `1.6.0` is carried out by `1.5.0`.** These changes therefore protect only
  the updates that start from `1.6.0`: the plan written before the first file changes, a rollback that
  covers a file copied only in part, the second check of the staged files after the wait, the rewritten
  PowerShell fallback, and the second checksum of the archive or installer right before it is used.
  Active from the first start of `1.6.0`: finishing an interrupted Linux update (also one led by `1.5.0`,
  provided that the program file was already replaced) and showing the result.
* **Installer check.** The installer is checked on the opened file right before it starts. On Windows
  nobody can change the file while it is open; other systems have no such lock.
* **Plugins.** A relative plugin folder is counted from the data folder of the program, not from the folder
  in which the program was started. Scripts left in the old place are not run; the plugin manager says
  where they are. Turning the antenna and changing the fields of a contact need the permission of the
  operator, off by default and common to all plugins. The plugin catalogue has no signature: it comes over
  HTTPS from the repository of the program, and every script is checked against the sum in that catalogue.
* **Multi-Op LAN sync.** New QSOs are replicated. A deletion or a correction is a proposal: it changes
  the other log only after its operator accepts it. A QSO that was deleted or changed here does not come
  back from another station without a decision; “Leave” is remembered until the program is closed, so
  the difference is shown again after a restart. Changes that keep the call, band, mode, time and
  frequency (for example a comment) are proposed only while the stations are connected. Changes made
  through the REST API or by the log check, and deletions of more than 2048 QSOs at once, are not
  proposed. A station with `1.5.0` does not understand proposals: it receives a corrected QSO as a new
  one and keeps the old version.
