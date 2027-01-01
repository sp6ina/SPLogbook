# SPLogbook

<p align="center">
  <strong>Cross-platform amateur radio logbook and station operating console</strong><br>
  <em>Offline-first desktop application written in Rust with <code>egui</code> and bundled SQLite</em>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Version-1.5.0-brightgreen.svg" alt="Version 1.5.0">
  <img src="https://img.shields.io/badge/Language-Rust_2024-orange.svg" alt="Rust 2024">
  <img src="https://img.shields.io/badge/GUI-egui_%2F_eframe-blueviolet.svg" alt="egui / eframe">
  <img src="https://img.shields.io/badge/License-GPLv3-blue.svg" alt="License GPLv3">
  <img src="https://img.shields.io/badge/Platform-Windows_%7C_GNU%2FLinux-blue.svg" alt="Platform">
  <a href="https://github.com/sp6ina/SPLogbook/actions"><img src="https://github.com/sp6ina/SPLogbook/actions/workflows/build-and-release.yml/badge.svg" alt="Build and Release"></a>
  <img src="https://img.shields.io/badge/Tests-6550%2F6550_Passed-brightgreen.svg" alt="Tests">
  <img src="https://img.shields.io/badge/i18n-10_Languages-cyan.svg" alt="10 languages">
</p>

<img width="1917" height="991" alt="SPLogbook main window" src="https://github.com/user-attachments/assets/465c5eda-739d-489e-ad17-c6cc89a39347" />

SPLogbook is a free, open-source (**GPL-3.0-or-later**) amateur radio logbook and station
operating console for Windows and GNU/Linux (and buildable from source on macOS). It is
designed around an **offline-first** single-crate Rust architecture using an immediate-mode
`egui`/`eframe` interface and a bundled SQLite database in WAL mode. QSO logging, transceiver
and rotator control, digital-mode bridges, DX cluster, band plans, propagation, satellites,
contests, award tracking, and optional online QSL services live in one dockable workspace.

- **License:** GNU General Public License v3.0 or later ([`LICENSE`](LICENSE))
- **Website:** [splogbook.org](https://splogbook.org)
- **Languages:** English, Polish, German, Spanish, French, Italian, Russian; from `1.6.0` also Czech, Slovak and
  Ukrainian (`beta`: not yet checked by a speaker of the language)
- **Current release:** `1.5.0` — see [`CHANGELOG.md`](CHANGELOG.md)
- **Branches:** `main` is the development branch (trunk) and may contain unreleased work; the
  source and packages of each stable release are under its `vX.Y.Z` tag and on the
  [Releases](https://github.com/sp6ina/SPLogbook/releases) page

---

## Contents

1. [Key Capabilities](#key-capabilities)
2. [Strengths](#strengths)
3. [Limitations and Trade-offs](#limitations-and-trade-offs)
4. [Keyboard Shortcuts](#keyboard-shortcuts)
5. [Download and Install](#download-and-install)
6. [Data, Configuration and Credentials](#data-configuration-and-credentials)
7. [Local REST API](#local-rest-api)
8. [Building from Source and Testing](#building-from-source-and-testing)
9. [Documentation](#documentation)
10. [Contributing](#contributing)
11. [License, Attribution and Support](#license-attribution-and-support)

---

## Key Capabilities

### Logbook, Awards and Data Integrity

- **SQLite WAL storage** (bundled SQLite via `rusqlite`, never the system library) with
  multiple independent journals, expression-indexed chronological sorting, virtualized and
  panic-free pagination, undo/redo of edits and deletions that survives a restart, and
  duplicate detection.
- **Built for 500,000 QSOs:** one SQLite writer thread with a read-only connection pool, an FTS5
  trigram full-text index, an in-memory log index with an LRU page cache, a main window that
  opens before the log is loaded, and streamed ADIF/ADX/CSV exports; all 19 D-13 performance
  budgets are met on 200,000 and 500,000 QSO logs.
- **Automated and manual backups** using the SQLite Online Backup API: periodic background
  backups, on-exit backups, pre-migration fail-closed backups, unclean-shutdown recovery
  backups, and in-app restore with staging and automatic rollback.
- **Standards-compliant import/export:** ADIF 3.1.8 (lossless `qso_extra` preservation,
  canonical `MODE`/`SUBMODE`, role-aware SOTA/POTA references, `QSL_RCVD=V` normalization,
  `USERDEF` support), ADX, CSV, SOTA CSV V2, GPX, and Unicode vector PDF logbooks and A4 QSL
  label sheets (with embedded TrueType font support).
- **Award tracking:** DXCC, WAZ, WAS, WAE, IOTA, SOTA, POTA, WWFF, RDA, PGA, and SP awards
  in a unified awards matrix, backed by user-managed reference data (`cty.dat`/`cty.csv`,
  `MASTER.SCP`, regional rules, and user tables), plus DXCC Challenge, 5BDXCC, 5BWAZ, CQ DX
  Marathon and an entity × band × mode matrix with confirmations per sponsor (paper, LoTW,
  eQSL, ARRL/CQ), computed from per-journal counters.

### Radio Control (CAT), CW, Rotators and TX Safety

- **Native CAT backends:** Icom CI-V (per-model power scaling, 5-byte and 6-byte BCD up to
  10 GHz for IC-905, `IC-705`, `IC-7300`, `IC-7300MK2`, `IC-7610`, `IC-7760`, `IC-9700`,
  `IC-2730E`, `IC-R8600`, `IC-706MKIIG`, with manual CI-V address support), Yaesu ASCII
  (`FT-891`, `FT-991A`, `FT-710`, `FTDX10`, `FTDX101D/MP` with 200 W `SetPower` on `FTDX101MP`,
  `FTDX3000`, `FT-450D`, `FTX-1`), Kenwood PC Control and KNS LAN (`TS-590S/SG`, `TS-890S`,
  `TS-990S`), Elecraft (`K3/K3S/KX2/KX3`, `K4/K4D/K4HD` TCP), and FlexRadio SmartSDR
  TCP/AutoDiscovery, all selectable directly from the CAT Settings profile picker.
- **External protocols and sharing:** Hamlib `rigctld` client, built-in Hamlib-compatible TCP
  proxy server for sharing CAT with other applications, FLRig 2.0 XML-RPC, TCI 2.1 WebSocket,
  and Hamlib `rotctld` rotator control.
- **CW and audio:** K1EL WinKeyer (WK1–WK3), DTR/RTS serial keying, `rigctld` `send_morse`,
  TCI `cw_macros`, FlexRadio SmartSDR CWX, F1–F8 macros (`F7` only by button, because the key belongs to PTT), Enter Sends Message (ESM), audio
  spectrum/waterfall with click-to-QSY, and a WAV voice keyer.
- **RF/TX safety architecture:** Multi-radio `RigHub` with single-TX `TxArbiter` interlock, a
  service-level transmit watchdog (30–600 s, 180 s by default), non-toggle PTT (`Ctrl+Shift+F7` for PTT ON,
  `Ctrl+F7` for PTT OFF) with exact modifiers; PTT ON is blocked by input gates (text focus, IME,
  dialogs, no window focus), PTT OFF works in text fields and dialogs too, STOP TX stops the whole
  station, and emergency PTT OFF is available in `Requesting`, `Releasing`,
  and `Unknown` states. A radio that cannot report its PTT state stays fail-closed in `Unknown`
  after PTT OFF until the operator confirms receive; no RX state is ever assumed.
- **CAT diagnostics:** a non-modal window records CAT frames per radio on demand (off by
  default, not saved) with secrets, locators and public addresses redacted (D-17/D-18).

### Digital Bridges, DX Cluster, Band Plans, Propagation and Satellites

- **Digital mode bridges:** Bidirectional WSJT-X / JTDX UDP (unicast or multicast, worked-before
  decodes, CQ reply, callsign highlighting) and N1MM Logger+ UDP broadcast are fully wired in
  the GUI and runtime, with a rated station list, a list of stations to call and locator squares on
  the maps. JS8Call has its own window (heard stations, messages, sending only with consent), and
  FLDigi gives its state, the entry fields and the contacts it logs (receive only).
- **DX cluster and band plans:** Telnet DX cluster with de-duplication, ATNO / new-band /
  new-mode / new-slot / unconfirmed badges, split parsing, SDR panorama spots (TCI, SmartSDR),
  optional POTA activator spots, and a multi-band IARU Region 1/2/3 band plan editor driving the
  band map and spot modes.
  The band map shows up to 4 strips at once (following the radio or pinned to a band, each
  detachable into its own window), marks every spot with its status and tunes to the next needed
  station with one key.
- **Propagation and satellites:** Built-in VOACAP-lite HF path model (MUF/LUF/FOT, band-opening
  matrix, grayline world map with embedded Natural Earth 110m vectors) and satellite pass
  planning with a simplified circular-orbit model (no SGP4/TLE): upcoming passes,
  azimuth/elevation/range, RX/TX Doppler readout, one-click tuning to the nominal downlink and
  one-shot az/el rotator pointing.

### Contests and Cabrillo 3.0

- **21 verified contest presets across 15 families** with exchange validation, live scoring,
  rate meter, dupe checks, multiplier matrices (including WAE entities and 6 regional multiplier
  tables), and WWROF Cabrillo 3.0 export (transmitter ID column `t` for Multi-Two and CQ WW
  Multi-Single, exchange columns as wide as their content): SP DX, CQ WW CW/SSB, CQ WW RTTY, CQ WPX CW/SSB,
  CQ WPX RTTY, CQ 160m CW/SSB, IARU HF, ARRL DX CW/SSB, WAG, Ukrainian DX, King of Spain CW/SSB,
  Helvetia, EU HF Championship, Marconi Memorial HF CW, and All Asian DX CW/SSB.
- **Fail-closed scoring:** 10 additional contest presets in `RULES` (31 presets total) without
  complete verified tables or dedicated UI remain explicitly fail-closed (no invented points,
  explicit UI banner, and no `CLAIMED-SCORE` emitted).

### Online Integrations, Multi-Op LAN Sync, Plugins and Updates

- **Optional online QSL services:** LoTW (via TQSL), eQSL, Club Log, QRZ.com, HamQTH, HRDLog,
  Wavelog/Cloudlog, PSK Reporter, and WSPR, backed by one durable upload queue, journal-scoped
  upload plans, incremental confirmation downloads, durable
  crash-recoverable upload checkpoints, strict no-redirect credential POSTs, and OS credential
  storage (Windows Credential Manager / Linux Secret Service).
- **Propagation and DX information:** space weather from NOAA SWPC with the age of every value, POTA and
  WWFF activation spots, "who hears me" from PSK Reporter and RBN, and a calendar of contests and
  DXpeditions from `.ics` files. Everything that carries the callsign of the operator is off by default,
  and one window lists the services that the program contacts in the background.
- **Multi-Op LAN sync:** Encrypted TCP replication (XChaCha20-Poly1305 with Argon2id key
  derivation and CSPRNG secret generation) for new QSOs over LAN/VPN; deletions and corrections are
  proposals that the other operator accepts.
- **Extensibility and UI:** Sandboxed Rhai plugins (CPU/query/memory bounded, no direct
  filesystem/network/process access) with HTTPS allow-listed SHA-256 catalog installs from the
  official repository only, embedded loopback REST API (keyset paging, full-text search) +
  WebSocket stream, AccessKit screen-reader support (D-07), dockable multi-page workspace (`egui_dock`), Mini HUD,
  command palette, WCAG AA themes, and 10 complete UI/manual languages, three of them marked `beta` (with CLDR
  pluralization rules implemented and tested in `src/core/i18n.rs`).
- **Signed updates:** Ed25519 manifest-first verification, SHA-256/size binding, archive
  hardening, and journaled transactional replacement with startup `HealthProof`.

---

## Strengths

- **Offline-first, zero-telemetry desktop design:** Core logging, CAT, CW, contests, awards,
  maps, propagation, and exports operate completely offline with no accounts, ads, or telemetry.
- **Explicit RF and data-safety invariants:** Transmit arbitration, PTT gating, fail-closed
  error handling, journal-scoped uploads, and SQLite online backups are enforced in code and
  pinned by automated regression guards (`tests/security_guard.rs`, `tests/i18n_guard.rs`,
  `tests/theme_guard.rs`).
- **Predictable performance on large logs:** Bundled SQLite with expression indexes, in-memory
  bit-parallel Super Check Partial (`MASTER.SCP`), background export/queue offloading, and
  cached world-map/waterfall rendering keep UI latency low; the D-13 budgets are measured on
  200,000 and 500,000 QSO logs.
- **Hardened supply chain:** Ed25519-signed release manifests, permanently enforced key
  revocation, pinned CI toolchains and actions, and fail-closed Linux/Windows package verification.

---

## Limitations and Trade-offs

SPLogbook makes deliberate engineering trade-offs and has known boundaries that operators should
be aware of before deploying it at a station:

- **No Hardware-in-the-Loop (HIL) or RF bench verification:** All CAT codecs, external protocol
  clients, CW keyers, and PTT safety paths are verified **in software only** against official
  manufacturer documentation and protocol test doubles (`HARDWARE_BEHAVIOUR_NOT_VERIFIED`).
  The 10 HIL tests in `tests/cat_native_7.rs` remain `#[ignore = "hardware-in-the-loop"]`. Always
  verify new station setups into a 50 Ω dummy load before connecting an antenna.
- **Conservative contest coverage:** Of the 31 contest presets in `RULES`, 21 verified presets
  (across 15 families) compute scores and emit `CLAIMED-SCORE`. Ten other presets (`VHFUHF (SP)`,
  `WAE DX Contest`, `RSGB IOTA Contest`, `ARRL Field Day`, `Scandinavian Activity Contest`,
  `OK/OM DX Contest`, `JIDX Contest`, `RDA Contest`, `BARTG HF RTTY`, `NA RTTY Sprint`) remain
  intentionally fail-closed with an explicit UI warning until their full scoring tables and UI
  workflows are implemented.
- **Upstream external service constraints:**
  - SOTA online data (spots and the plugin lookup) is off until the SOTA service gives the consent
    it requires from programs; no request is sent there (POTA spots remain active).
  - Space weather from NOAA SWPC is shown with its age; a missing, outdated or invalid value is
    marked and never replaced with a placeholder number.
  - PSK Reporter does not answer reports, so the program can only say that a packet was sent.
  - LoTW (`lotwreport.adi`) and eQSL (`DownloadInBox.cfm`) download APIs require credentials in
    query parameters per their official documentation; SPLogbook confines exposure using
    `SecretUrl`, disabled redirects, and redacted errors, but cannot alter upstream protocols.
- **Platform, packaging and hardware scope:**
  - Prebuilt Linux packages require **x86_64, Linux kernel ≥ 7.0, and glibc ≥ 2.43** (Ubuntu
    26.04 LTS, Fedora 45, Arch Linux, openSUSE Tumbleweed). Older ABI distributions such as
    Debian 13 (glibc 2.41) and openSUSE Leap 16.1 (glibc 2.40) are not supported by prebuilt
    binaries.
  - There is no mobile app, no cloud-hosted logbook sync service, and macOS binaries are not
    published by CI (source builds only).
  - **Icom IC-706MKIIG** keeps TX, RIT, split frequency, and power disabled fail-closed because
    its published manual does not document CI-V commands `0x1C`/`0x21`/`0x25`/`0x14`.
  - **Flatpak** uses a minimal sandbox without `--device=all`; native serial CAT requires an
    explicit user override or a host-side `rigctld` over TCP.
  - **Updater boundaries:** File replacement is journaled and crash-recoverable, not power-loss
    atomic (`NOT_POWER_LOSS_ATOMIC`); a failed delegated Windows rollback can require manual
    operator intervention; Unix disk-space preflight reports `Unknown` rather than fabricating a
    byte count.
  - **First start after upgrading** from `1.4.1` or older to `1.5.0` migrates the database before the
    main window opens, without a progress window (about 30 seconds for 500,000 QSOs). Version `1.6.0`
    asks first and shows the progress in a window.
  - **Multi-Op LAN sync** replicates new QSOs; deletions and corrections are proposals, and they
    change the other log only after its operator accepts them.
  - **Satellites:** pass times come from a simplified circular-orbit model and can differ from a
    full SGP4 propagator; Doppler is displayed but not applied to the radio, and background
    auto-tracking (continuous rotator following and Doppler retuning) is not active.

Full defect history and technical details are maintained in
[`docs/KNOWN_ISSUES.md`](docs/KNOWN_ISSUES.md) and
[`docs/HARDWARE_VALIDATION_MATRIX.md`](docs/HARDWARE_VALIDATION_MATRIX.md).

---

## Keyboard Shortcuts

Press `F1` in the application for the full reference and to change the shortcuts (the PTT keys are
fixed). Core bindings:

| Shortcut | Context | Action |
|---|---|---|
| `Enter` / `F2` / `Ctrl+L` | QSO form / Global | Save the QSO |
| `Esc` / `F3` / `Ctrl+W` / `Ctrl+N` | QSO form / Global | Clear the QSO form |
| `F4` | Global | Callbook lookup for the entered callsign |
| `F5` | Global | Reload the log table |
| `F6` | Global | Send a DX cluster spot |
| `Ctrl+Shift+F7` | Global | Request PTT ON through CAT (guarded by input gates and `TxArbiter`) |
| `Ctrl+F7` | Global | Request PTT OFF through CAT; works in text fields and with a dialog open, needs the focus of the program window |
| **STOP TX** button / "STOP transmitting" in the Command Palette | Status bar | Stop voice keyer, CW, PTT, WSJT-X, JTDX and JS8Call |
| `F8` | Global | Voice keyer |
| `F11` | Global | Toggle full screen |
| `F12` / `Ctrl+H` | Global | Built-in user manual |
| `Ctrl+PgUp` / `Ctrl+PgDn` | Global | Switch workspace pages |
| `Ctrl+D` / `Ctrl+B` / `Ctrl+M` / `Ctrl+K` | Global | Toggle DX cluster / band map / world map / CW terminal |
| `Ctrl+J` / `Ctrl+Shift+J` | Global | Tune to the next / previous needed station on the VFO band |
| `Ctrl+F` | Global | Advanced log filter |
| `Ctrl+P` / `Ctrl+T` / `Ctrl+S` | Global | Station profiles / cycle theme / save configuration |
| `Ctrl+E` / `Ctrl+I` | Global | CSV export / ADIF import |
| `Ctrl+Z` / `Ctrl+Y` | Global | Undo / redo log changes (edit, deletion, bulk change) |
| `Ctrl+Shift+L` / `Ctrl+O` | Global | Go to the log table / correct the last QSO |
| `Ctrl+Shift+P` / `Ctrl+Shift+S` | Global | Command palette / statistics |
| `Ctrl+Shift+T` | Global | Entry form: live / manual time (old contacts from a paper log) |
| `Ctrl+Q` | Global | Quit |

Bare `F7` is intentionally unbound and does nothing.

---

## Download and Install

### Release Assets

Each tagged GitHub release on the [Releases](https://github.com/sp6ina/SPLogbook/releases) page
publishes verified packages alongside `SHA256SUMS.txt`, `release-manifest.json`, and
`release-manifest.json.sig` (Ed25519 signature):

| Asset | Platform | Notes |
|---|---|---|
| `SPLogbook-Windows-x64-Setup-1.5.0.exe` | Windows 10/11 x64 | Inno Setup per-user installer (`%LOCALAPPDATA%\Programs\SPLogbook`, no admin rights) |
| `SPLogbook-Windows-x64-MSI-1.5.0.msi` | Windows 10/11 x64 | WiX MSI per-machine installer (`C:\Program Files\SPLogbook`) |
| `SPLogbook-Windows-x64.zip` | Windows 10/11 x64 | Portable archive (bundles Hamlib 4.7.2 and `splogbook-updater.exe`) |
| `SPLogbook-Linux-x86_64.tar.gz` | Linux x86_64 | Portable archive (no root required) |
| `SPLogbook-Linux-x86_64.AppImage` | Linux x86_64 | AppImage (requires FUSE) |
| `SPLogbook-Linux-amd64-1.5.0.deb` | Ubuntu 26.04 LTS | DEB package (`/opt/SPLogbook` + `/usr/bin/splogbook`) |
| `SPLogbook-Linux-x86_64-1.5.0.rpm` | Fedora 45, openSUSE Tumbleweed | RPM package (`/opt/SPLogbook` + `/usr/bin/splogbook`) |
| `SPLogbook-Linux-x86_64-1.5.0.flatpak` | Linux x86_64 | Flatpak bundle (`io.github.sp6ina.SPLogbook`, not on Flathub) |

From `1.4.1` the Linux packages (`tar.gz`, AppImage, DEB, RPM) do not bundle Hamlib (D-26). Users of
a Hamlib rig or rotator install `rigctld`/`rotctld` from the distribution (`libhamlib-utils` on
Debian/Ubuntu, `hamlib` on Fedora, openSUSE and Arch) or connect to a daemon over TCP; the DEB and
RPM only suggest it. Native CAT, TCI and FLRig need nothing. See the migration note in
[`CHANGELOG.md`](CHANGELOG.md).

### Verifying a Download

```bash
# Linux / macOS
sha256sum -c --ignore-missing SHA256SUMS.txt
```

```powershell
# Windows (compare output against SHA256SUMS.txt)
Get-FileHash .\SPLogbook-Windows-x64-Setup-1.5.0.exe -Algorithm SHA256
```

To verify the Ed25519 manifest signature offline against the embedded active release key
`splogbook-release-2026-02` (fingerprint
`2a6277b72d2a97236f344f1542a1c2868a74f71c9626a22dc1735919efeb2a4a`):

```bash
cargo build --release --bin splogbook-signer
./target/release/splogbook-signer verify release-manifest.json release-manifest.json.sig
```

### Quick Install Commands (Linux)

```bash
# Portable archive
tar -xzf SPLogbook-Linux-x86_64.tar.gz && cd SPLogbook && ./SPLogbook

# Ubuntu 26.04 LTS
sudo apt install ./SPLogbook-Linux-amd64-1.5.0.deb

# Fedora 45
sudo dnf install ./SPLogbook-Linux-x86_64-1.5.0.rpm

# openSUSE Tumbleweed (unsigned RPM; verify SHA256SUMS.txt first)
sudo zypper install --allow-unsigned-rpm ./SPLogbook-Linux-x86_64-1.5.0.rpm

# AppImage
chmod +x SPLogbook-Linux-x86_64.AppImage && ./SPLogbook-Linux-x86_64.AppImage

# Flatpak
flatpak --user install --reinstall ./SPLogbook-Linux-x86_64-1.5.0.flatpak
```

For serial CAT and WinKeyer on Linux, add your user to the serial device group (`dialout` on
Ubuntu/Fedora/openSUSE, `uucp` on Arch) and log in again. See
[`LINUX_SUPPORT_SNAPSHOT_1.3.0-alpha.1.md`](LINUX_SUPPORT_SNAPSHOT_1.3.0-alpha.1.md) and the
per-format guides under [`installer/`](installer) for details.

### Upgrading

- **From `1.4.1`:** Configuration loads unchanged. On the first start the database is migrated
  from schema 11 to 12 after a verified pre-migration copy in `backups/pre-migration/` and a
  free-space check (at least twice the database with its `-wal` file); a failed copy or too
  little space leaves the log untouched. The migration runs before the main window opens: a log
  of about 500,000 QSOs takes about 30 seconds without a window. To go back, use **Help → Check
  for updates → "Return to the previous version…"** (D-10): it restores the log for `1.4.1` from
  the pre-migration copy and exports QSOs added or changed after the update to ADIF for import
  into `1.4.1`; installer and package installations get a prepared log and step-by-step
  instructions. Portable and Windows installs can update in the program; DEB/RPM/AppImage/
  Flatpak are updated via their package tools. See the migration note in
  [`CHANGELOG.md`](CHANGELOG.md).
- **From `1.4.0`:** As from `1.4.1` (the same schema 11 → 12 migration). Linux users of Hamlib
  `rigctld`/`rotctld` see the D-26 note above.
- **From `1.3.0`:** Configuration loads unchanged and database migrations run automatically
  after a fail-closed pre-migration backup in `backups/pre-migration/`. Portable `1.3.0`
  archives (ZIP / `tar.gz`) should be upgraded manually by extracting `1.5.0` into a clean
  folder (user data is stored outside the program directory). In-app self-update works from
  `1.4.0` onward for portable and Windows installs; DEB/RPM/AppImage/Flatpak are updated via
  their respective package tools.
- **From `1.2.0`:** Not supported for direct migration; export to ADIF in `1.2.0` and import
  into `1.5.0` (`Ctrl+I`).

---

## Data, Configuration and Credentials

| Data | Windows | Linux |
|---|---|---|
| Configuration | `%APPDATA%\SPLogbook\` | `$XDG_CONFIG_HOME/splogbook` (`~/.config/splogbook`) |
| Logbook database | `%APPDATA%\SPLogbook\databases\default_log.db` | `$XDG_DATA_HOME/splogbook/databases/default_log.db` |
| Reference data | `%APPDATA%\SPLogbook\reference\` | `$XDG_DATA_HOME/splogbook/reference/` |

User data always lives outside the installation directory and is never removed by installers,
updaters, or uninstallers. Service credentials, LAN sync secrets, and the local REST API key are
stored in the operating system credential store (Windows Credential Manager or a running Linux
Secret Service provider), not in `station_config.json`. Backup and recovery procedures are
documented in [`docs/DATABASE_BACKUP_RECOVERY.md`](docs/DATABASE_BACKUP_RECOVERY.md).

---

## Local REST API

The REST API is off by default. When it is switched on, an embedded Axum server listens on
`127.0.0.1:8080`, or on another port chosen in the program (loopback origins only). All
endpoints except `/api/v1/status` and `/api/v1/endpoints` require `X-Api-Key` or
`Authorization: Bearer`. Every request needs one `Host` header with a local address
(`127.0.0.1`, `localhost` or `[::1]`, optional port), as any HTTP/1.1 client sends it:

| Endpoints | Purpose |
|---|---|
| `GET /api/v1/status`, `GET /api/v1/endpoints` | Health, version, and full endpoint catalog (public) |
| `GET/POST /api/v1/qsos`, `GET/PUT/DELETE /api/v1/qsos/{id}`, `GET /api/v1/qsos/callsign/{call}` | QSO CRUD (keyset paging with `cursor` / `X-Next-Cursor`, full-text search), worked-before, and dupe checks |
| `GET /api/v1/lookup/{call}` | DXCC entity, zones, award needs, and club memberships |
| `GET /api/v1/adif/export`, `POST /api/v1/adif/import` | ADIF export and batch import |
| `GET/POST /api/v1/rig`, `/api/v1/rigs/...` | Multi-radio CAT state and control |
| `GET /api/v1/awards`, `/api/v1/journals`, `/api/v1/stats`, `/api/v1/cluster/spots` | Awards, journals, statistics, and cluster spots |
| `GET /api/v1/ws` | WebSocket stream of application events |

---

## Building from Source and Testing

Requirements: **Rust 1.99.0** or newer (edition 2024). `rusqlite` always compiles with bundled
SQLite.

`main` is the development branch. To build the latest stable release, check out its tag (for
example `git checkout v1.5.0`).

### Windows

```powershell
git clone https://github.com/sp6ina/SPLogbook.git
cd SPLogbook
cargo build --release
```

### Linux (Ubuntu 26.04 LTS)

```bash
sudo apt update && sudo apt install -y \
  pkg-config libasound2-dev libx11-dev libxcursor-dev libxrandr-dev \
  libxi-dev libxkbcommon-dev libxkbcommon-x11-dev libgl1-mesa-dev \
  libfontconfig1-dev libwayland-dev libgtk-3-dev libudev-dev
git clone https://github.com/sp6ina/SPLogbook.git
cd SPLogbook
cargo build --release
```

### Verification and Test Baseline

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-targets -j 1
cargo audit --deny warnings --no-yanked
```

The full list of approved exceptions (`--ignore …`) is in `ci.yml`; without it the last command reports
known notices. See [`docs/SECURITY_PROCESS.md`](docs/SECURITY_PROCESS.md) §2.

Canonical measured baseline (see [`docs/VERIFICATION_BASELINE.md`](docs/VERIFICATION_BASELINE.md)
for per-suite details and measurement dates):

- **Total Registered Tests**: 6561
- **Total Executed Tests**: 6550
- **Total Passed Tests**: 6550
- **Total Failed Tests**: 0
- **Total Ignored Tests**: 11 (10 `#[ignore = "hardware-in-the-loop"]` in `tests/cat_native_7.rs` + 1 manual symbolizer helper in `src/core/crash_report.rs`)
- **Total Filtered Tests**: 0 (unfiltered on Linux and in CI)

---

## Documentation

| Document | Contents |
|---|---|
| [`CHANGELOG.md`](CHANGELOG.md) | Public release history |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | Contribution workflow, required checks, and code rules |
| [`SECURITY.md`](SECURITY.md) | Security policy, private reporting, and update trust guarantees |
| [`docs/DOCUMENTATION_INDEX.md`](docs/DOCUMENTATION_INDEX.md) | Complete index of every tracked Markdown document |
| [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md) | Toolchain pins, build/test/packaging commands, git workflow |
| [`docs/VERIFICATION_BASELINE.md`](docs/VERIFICATION_BASELINE.md) | Canonical test counters and dependency-audit state |
| [`docs/ROADMAP.md`](docs/ROADMAP.md) | Delivered milestones, closed risks, and open items |
| [`docs/KNOWN_ISSUES.md`](docs/KNOWN_ISSUES.md) | Open limitations, decisions, and defect history |
| [`docs/architecture/ARCHITECTURE.md`](docs/architecture/ARCHITECTURE.md) | Module map, data flows, and security boundaries |
| [`docs/architecture/DECISIONS.md`](docs/architecture/DECISIONS.md) | Architecture Decision Records (ADRs) and invariants |
| [`docs/architecture/THEMES.md`](docs/architecture/THEMES.md) | Semantic palette, WCAG contrast, and theme guard |
| [`docs/SECURITY_PROCESS.md`](docs/SECURITY_PROCESS.md) | Maintainer security process, audit policy, and fail-closed rules |
| [`docs/security/RELEASE_SECURITY.md`](docs/security/RELEASE_SECURITY.md) | Release supply chain, Ed25519 manifest trust, and updater design |
| [`docs/security/SECURITY_KEY_ROTATION.md`](docs/security/SECURITY_KEY_ROTATION.md) | Key rotation runbook and SEC-001 incident record |
| [`docs/DATABASE_BACKUP_RECOVERY.md`](docs/DATABASE_BACKUP_RECOVERY.md) | SQLite backup, integrity validation, restore, and recovery |
| [`docs/HARDWARE_VALIDATION_MATRIX.md`](docs/HARDWARE_VALIDATION_MATRIX.md) | CAT protocol conformance matrix and hardware/HIL requirements |
| [`docs/ADIF_AWARD_REFERENCES.md`](docs/ADIF_AWARD_REFERENCES.md) | Role-aware SOTA/POTA ADIF mapping contract |
| [`docs/LOTW_EQSL_CONTRACT.md`](docs/LOTW_EQSL_CONTRACT.md) | Official ADIF 3.1.8, LoTW/TQSL, and eQSL.cc contract register |
| [`docs/CLOUD_SERVICES_CONTRACT.md`](docs/CLOUD_SERVICES_CONTRACT.md) | QRZ, Club Log, Wavelog and Cloudlog contract register: sources, limits, open points |
| [`docs/PSK_REPORTER_CONTRACT.md`](docs/PSK_REPORTER_CONTRACT.md) | Official PSK Reporter contract register: queries, reports, consent |
| [`docs/DIGITAL_MODES_CONTRACT.md`](docs/DIGITAL_MODES_CONTRACT.md) | WSJT-X, JTDX, JS8Call and FLDigi contract register: messages, commands, limits |
| [`docs/UPLOAD_SELECTION.md`](docs/UPLOAD_SELECTION.md) | Journal-scoped upload selection, batching, and checkpoints |
| [`Native CAT.md`](Native%20CAT.md) | Native CAT architecture, PTT invariants, and RF safety |
| [`LINUX_SUPPORT_SNAPSHOT_1.3.0-alpha.1.md`](LINUX_SUPPORT_SNAPSHOT_1.3.0-alpha.1.md) | Linux kernel/glibc policy and supported distributions |
| [`locales/README.md`](locales/README.md) | Translation catalogs, pluralization, and `i18n_guard` |
| [`docs/TRANSLATION_GLOSSARY.md`](docs/TRANSLATION_GLOSSARY.md) | Amateur radio terms in the 10 languages, with sources for Czech, Slovak and Ukrainian |
| [`installer/`](installer) | Per-format Windows and Linux packaging documentation |

---

## Contributing

Bug reports and pull requests are welcome. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) before
submitting changes, run the full static and test baseline, keep dependency changes isolated to
dedicated security updates, and report security vulnerabilities privately as described in
[`SECURITY.md`](SECURITY.md).

---

## License, Attribution and Support

- Licensed under the **GNU General Public License v3.0 or later** ([`LICENSE`](LICENSE)).
- World map coastlines: **Natural Earth 110m Land** (public domain,
  [naturalearthdata.com](https://www.naturalearthdata.com/)), embedded as
  `assets/maps/ne_110m_land.bin`.
- The Windows ZIP bundles **Hamlib 4.7.2** under its own LGPL/GPL license; the Linux packages
  do not bundle Hamlib (D-26).

**Author:** Mariusz Woźniak (SP6INA) — [splogbook.org](https://splogbook.org) ·
[contact@splogbook.org](mailto:contact@splogbook.org) ·
[SP6INA on QRZ.com](https://www.qrz.com/db/SP6INA) ·
[@sp6ina](https://github.com/sp6ina)

SPLogbook is free software with no advertising, telemetry, or paid tiers. If you want to support
its development, you can [buy the author a coffee](https://buycoffee.to/sp6ina).

73 de SP6INA
