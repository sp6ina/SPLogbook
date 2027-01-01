# Macierz Walidacji Sprzętowej i Protokołowej (CAT / Native / HIL / Akcesoria)

**Zakres:** trwała wiedza protokołowa i wymagania sprzętowe dla 8 backendów CAT.
**Projekt:** SPLogbook (wydanie `1.5.0`)
**Gałąź referencyjna:** `main`
**Cel dokumentu:** Rozgraniczenie elementów podsystemu radiowego pomiędzy:
1. elementy zweryfikowane testami automatycznymi w repozytorium,
2. elementy zweryfikowane z użyciem mocków/emulatorów transportu (`MockSerialTransport`, lokalny serwer TCP/WebSocket),
3. elementy wymagające fizycznego sprzętu radiowego (Hardware-in-the-Loop, Stage 7B) oraz zidentyfikowane blokery uniemożliwiające obecnie poprawną walidację sprzętową.

---

## 0. Jak czytać tę macierz

Kolumna „Wykryte i naprawione defekty protokołu” jest **rekordem historycznym**: każdy
wymieniony defekt (`CAT-00x`) został naprawiony w kodzie i jest strażony testami w
`tests/cat_native_*` oraz `src/cat/**`. Nie opisuje ona bieżącego stanu blokad.

Walidację sprzętową blokują dwie rzeczy: **dostępność fizycznych transceiverów** i **brak w programie źródła
niezależnego dowodu stanu nadajnika**, bez którego tryb HIL odmawia pracy także z podłączonym radiem.
Otwarte znalezisko **F-14 (P0)** — panika w ścieżce HIL po załączeniu PTT — zostało
**rozwiązane programowo** 2026-11-15 (`ADR-73`, `ADR-74`, `ADR-122`): odwrócony zakres jest odrzucany
przed logicznym PTT ON, a każda kontrolowana ścieżka błędu po ON podejmuje próbę PTT OFF.
To **nie** jest walidacja sprzętowa: `HARDWARE_BEHAVIOUR_NOT_VERIFIED`, a wszystkie 10 testów
pozostaje `#[ignore = "hardware-in-the-loop"]`, dopóki NATIVE-7B nie zostanie jawnie
autoryzowane przez właściciela.

Kolumnę „Co wymaga fizycznego transceivera” należy czytać jako listę wymagań sprzętowych,
a nie jako listę zadań do wykonania w repozytorium.

---

## 1. Macierz Backendów CAT i Protokołów Radiowych (8 Backendów)

| Backend / Rodzina | Implementacja w kodzie | Pokrycie testami jednostkowymi i mockami | Wykryte i naprawione defekty protokołowe / bezpieczeństwa (rekord historyczny — zamknięte w kodzie) | Co wymaga fizycznego transceivera (Stage 7B HIL) | Status walidacji sprzętowej |
|---|---|---|---|---|---|
| **1. Hamlib (`rigctld`)** | `src/cat/hamlib.rs`<br>`src/cat/supervisor.rs` | Wysokie (mock TCP serwera `rigctld`, parsowanie `RPRT`, `f`, `m`, `s`, `t`, `l STRENGTH`, `l RFPOWER`). | - `CAT-001`: Brak automatycznego reconnectu w `RigService::run_loop` po zerwaniu gniazda TCP.<br>- `CAT-009`: `poll_internal` nie odpytuje `v` (VFO), `i` (Split TX freq) ani `j`/`z` (RIT/XIT).<br>- `CAT-007`: `start_cat_service` ignoruje `HamlibConfig::auto_start_rigctld` z `station_cfg.rigs`. | - Czas startu procesu `rigctld` z fizycznym konwerterem USB-UART.<br>- Zachowanie `rigctld` przy odłączeniu kabla USB w trakcie sesji. | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |
| **2. FLRig (XML-RPC)** | `src/cat/flrig.rs` | Średnie (testy budowania/parsowania XML-RPC i mock HTTP). | - `CAT-010`: Brak HTTP Keep-Alive (`Connection: close` + `TcpStream::connect` na każde wywołanie XML-RPC = 20 gniazd TCP/s, ryzyko wyczerpania portów `TIME_WAIT` na Windows).<br>- Okrojone `RigCapabilities` (wyłączone `split`, `vfo`, `passband`, `power`). | - Rzeczywista współpraca z uruchomioną aplikacją FLRig 2.0.x pod obciążeniem ciągłego pollingu (200 ms). | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |
| **3. TCI (WebSocket)** | `src/cat/tci.rs` | Wysokie na poziomie parsera ramek (`vfo:`, `modulation:`, `trx:`, `rx_smeter:`, `tx_power:`). | - `CAT-002` **[KRYTYCZNY]**: Wyścig potwierdzenia PTT — `SetPtt(true)` nie czeka na echo `trx:0,true;`, a kolejne `poll()` czeka tylko `5 ms` (`short_poll_window`), przez co odpowiedź serwera TCI po >5 ms powoduje natychmiastowe przejście `TxArbiter` w `Unknown` i awaryjne zrzucenie PTT.<br>- `CAT-003`: `TciBackend::probe` nie jest w `impl RigBackend`.<br>- `SetVfo` nie wysyła komendy sieciowej. | - Latencja odpowiedzi `trx:0,true;` w ExpertSDR3 (SunSDR2 DX/PRO) oraz Thetis (ANAN/Hermes-Lite 2). | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |
| **4. Icom CI-V (Natywny)** | `src/cat/native/icom/codec.rs`<br>`src/cat/native/icom/backend.rs`<br>`src/cat/native/icom/models.rs` | Wysokie dla ramkowania `0xFE 0xFE ... 0xFD`, kolizji, echa Half-Duplex i częstotliwości 5-bajtowej/6-bajtowej BCD. | - `CAT-004` **[KRYTYCZNY]**: Odwrócona kolejność bajtów BCD (Little-Endian zamiast Big-Endian) w `decode_smeter` (`0x15 0x02`), `decode_power_watts` (`0x15 0x11`) oraz `SetPower` (`0x14 0x0A`) — S-meter/moc zawyżane do `255` (`S9+60dB`), a `SetPower` wysyła niepoprawne BCD odrzucane ramką `NAK 0xFA`.<br>- `CAT-011`: `SetRit`/`SetXit` wysyłają 1 bajt `[0x01]` do subkomendy `0x21 0x00` (oczekującej 3 bajtów offsetu) zamiast `0x21 0x01`/`0x21 0x02` i ignorują offset `hz`.<br>- `CAT-011`: `SetSplitFrequency` wysyła `0x05` (aktywne VFO RX) zamiast VFO nadawczego.<br>- `CAT-003`: `probe()` poza `impl RigBackend`.<br>- `CAT-016`: `HilTestBenchManifest::to_rig_config` wymusza adres `0x94` dla wszystkich modeli Icom. | - Fizyczny kabel CI-V z echem sprzętowym (1-wire CI-V) oraz port USB w IC-7300 (`0x94`), IC-7610 (`0x98`), IC-705 (`0xA4`), IC-9700 (`0xA2`), IC-706MKIIG (`0x58` — 5-bajtowy BCD, brak udokumentowanego odczytu PTT). | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |
| **5. Kenwood (Natywny)** | `src/cat/native/kenwood/codec.rs`<br>`src/cat/native/kenwood/backend.rs`<br>`src/cat/native/kenwood/models.rs` | Wysokie dla `FA;`, `FB;`, `MD;`, `IF;`, `SM0;`, `TX;`, `RX;` oraz read-only `probe()` (dziś `probe` w `impl RigBackend` mają wszystkie natywne backendy i TCI). | - `CAT-012`: `roundtrip_command` w setterach (`FA`, `MD`, `TX`, `RX`, `FT`, `FR`) czeka na echo z radia. W Kenwood settery nie odsyłają odpowiedzi, gdy `AI2;` nie zaemituje zmiany (np. ustawienie tej samej emisji lub wyłączone AI), co powoduje timeout `1500 ms` i blokadę `TxArbiter` przy `SetPtt`.<br>- `CAT-012`: Profile deklarują `passband: true, rit: true, xit: true, power: true`, ale `execute()` zwraca dla nich `Err(RigError::Unsupported)`. | - Weryfikacja na TS-590S/SG, TS-890S, TS-990S (różnice w formacie `IF;`, `MD` vs `OM` w TS-890S). | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |
| **6. Yaesu CAT (Natywny)** | `src/cat/native/yaesu/codec.rs`<br>`src/cat/native/yaesu/backend.rs`<br>`src/cat/native/yaesu/models.rs` | Wysokie dla ramek ASCII `;` (`FA`, `FB`, `MD0`, `IF`, `SM0`, `TX`, `FT`, `?;`) i profili `FT-891`, `FT-991A`, `FT-710`, `FTDX10`. | - `CAT-003` **[KRYTYCZNY]**: `YaesuBackend::probe` nie nadpisuje `RigBackend::probe`, więc polimorficzny Probe wywołuje `connect()` i wysyła `AI1;` (naruszenie zasady Read-Only Probe R10).<br>- `CAT-005` **[WYSOKI]**: `SetPtt` optymistycznie ustawia `confirmed_ptt = *ptt` bez odpytania `TX;`, a `poll()` przy `ai_active == true` odpytuje tylko `SM0;`, zwracając niepotwierdzone PTT do `TxArbiter`!<br>- `SetRit`/`SetXit` ignorują offset `hz`. | - Rozróżnienie `Enhanced COM Port` vs `Standard COM Port` (CP2105) na fizycznym FT-891, FT-991A, FT-710, FTDX10.<br>- Zachowanie przy odrzuceniu `TX1;` (`?;` poza pasmem). | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |
| **7. Elecraft (Natywny)** | `src/cat/native/elecraft/codec.rs`<br>`src/cat/native/elecraft/backend.rs`<br>`src/cat/native/elecraft/models.rs` | Wysokie dla `K3;`, `K31;`, `K4;`, `OM;`, `FA`, `FB`, `MD`, `DT`, `TQ`, `PC`, `BW`, `SM`, `FT`, `FR`, `SB`, `RO`. | - `CAT-003` **[KRYTYCZNY]**: `ElecraftBackend::probe` nie nadpisuje `RigBackend::probe`, więc polimorficzny Probe wysyła `AI2;`/`K31;`/`K41;`.<br>- `CAT-005` **[WYSOKI]**: `SetPtt` optymistycznie ustawia `confirmed_ptt = *ptt` bez weryfikacji `TQ;`, a `poll()` ignoruje błąd `let _ = self.query_and_await_response("TQ;", "TQ").await;`. | - Walidacja na fizycznych K3, K3S, K4, KX3, KX2 (w tym obsługa sub-odbiornika `KRX3` i trybów `DATA A` / `AFSK A`). | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |
| **8. FlexRadio SmartSDR** | `src/cat/native/flexradio/protocol.rs`<br>`src/cat/native/flexradio/backend.rs`<br>`src/cat/native/flexradio/models.rs` | Wysokie dla parsera linii `V`, `H`, `S<handle>|<topic>`, `R<seq>|<code>|`, `M` oraz maszyny stanów slice'ów i interlocka. | - `CAT-002` **[KRYTYCZNY]**: Wyścig potwierdzenia PTT pomiędzy `R<seq>|0|` (odpowiedź na `xmit 1`) a asynchronicznym statusem `S...|interlock state=TRANSMITTING` — jeśli `poll()` zakończy się przed nadejściem linii `interlock`, `TxArbiter` wchodzi w `Unknown`.<br>- `CAT-003`: `FlexRadioBackend::probe` nie nadpisuje `RigBackend::probe` (wysyła `sub slice all`).<br>- `CAT-013`: Settery nie wywołują `wait_for_response(seq)`, a `SetSplit` jest pustym blokiem (`no-op`). | - Rzeczywisty serwer SmartSDR TCP (`:4992`) na serii FLEX-6400 / 6600 / 6700 / 8400 / 8600 w środowisku MultiFLEX (weryfikacja `tx_client_handle`). | **NIEWYKONANA** (wymaga fizycznego transceivera; HIL Stage 7B nieuruchomiony) |

---

## 2. Macierz Podsystemów Towarzyszących (Arbitraż TX, HIL, Proxy, Rotator, WinKeyer, Audio)

| Komponent | Lokalizacja | Co zostało przetestowane automatycznie | Wykryte luki i błędy w kodzie | Co wymaga walidacji ze sprzętem / środowiskiem zewnętrznym |
|---|---|---|---|---|
| **`TxArbiter` i `RigHub::resync_tx_arbiter`** | `src/cat/tx_arbiter.rs`<br>`src/cat/hub.rs:888-908` | Pełne testy automatów stanowych (`Idle -> Claiming -> Owned -> Releasing -> Idle` oraz wejścia w `Unknown`). | - `CAT-006` **[WYSOKI]**: `RigHub::resync_tx_arbiter` przekazuje `snapshot.last_update` (aktualizowane przy przejściu stanu lub odrzuconej komendzie) zamiast `snapshot.last_state_update`, co pozwala odblokować `Unknown` na podstawie przestarzałego stanu sprzed awarii.<br>- Wariant `StateFreshness::Stale` nigdy nie jest ustawiany w `RigService`. | - Testy odcięcia zasilania/kabla USB w trakcie nadawania (`Owned -> Unknown`) i ręcznego odzyskania po przywróceniu odbioru (`ConfirmedRx`). |
| **Wykonawca HIL (`HilHardwareSession`)** | `src/cat/hil/session.rs`<br>`src/cat/hil/manifest.rs` | Testy bramek środowiskowych `SPLOG_HIL_*`, `HilTxSafetyGuard` (`acquire_tx_guard`), macierzy `HilCheckId` i generowania raportów. | - `CAT-015` **[WYSOKI]**: `HilHardwareSession::execute_controlled_ptt` (`session.rs:630-684`) omija `verify_hardware_access_authorization()`, omija `TxArbiter`, nie sprawdza początkowego RX i nie wywołuje `poll()` po `SetPtt(false)`, bezwarunkowo ustawiając `rx_restored_cleanly = true`.<br>- `run_isolated_hardware_dispatcher_at` (`session.rs:730-844`) jest zaślepką zwracającą `Blocked` / `NotRun` nawet dla `Stage7BHardware`. | - Fizyczne wykonanie 10 przypadków testowych Stage 7B ze sztucznym obciążeniem 50 Ω (`Dummy Load`) po naprawie `execute_controlled_ptt`. |
| **Hamlib TCP Proxy (`:4534`)** | `src/cat/server.rs`<br>`src/gui/app_async.rs:258-307` | Testy komend protokołu `rigctld` (`f`, `F`, `m`, `M`, `t`, `T`, `s`, `S`, `\dump_state`, `\chk_vfo`). | - `CAT-008` **[WYSOKI]**: Optymistyczna mutacja `shared_state` i zwrot `RPRT 0` przed przekazaniem `T 1` do `TxArbiter` przez pętlę GUI.<br>- Pusta gałąź passbandu w `M <mode> <passband>` (`server.rs:165`). | - Równoczesna praca z WSJT-X / JTDX podłączonym jako `Hamlib NET rigctl` do `127.0.0.1:4534`. |
| **Rotator (`RotorClient` / `rotctld`)** | `src/cat/rotor.rs`<br>`src/gui/app_cat.rs:10-46`<br>`src/gui/astronomy_dialog.rs:233-236` | Testy formatowania komend `P <az> <el>`, `S`, `p` na mocku TCP. | - `RotorClient::get_position` nigdy nie jest wywoływany cyklicznie (brak pollera pozycji anteny).<br>- Przyciski śledzenia Księżyca/Słońca w `astronomy_dialog.rs:233-236` mutują tylko pola w pamięci i nie wywołują `rotate_antenna_to_el`. | - Współpraca z `rotctld` i fizycznym sterownikiem rotatora (Yaesu GS-232A/B, AlfaSpid, Prosistel). |
| **Kluczowanie CW (`Winkeyer` / Terminal CW / Makra)** | `src/cat/winkeyer.rs`<br>`src/cat/cw_keyer.rs`<br>`src/gui/cw_terminal.rs` | Testy jednostkowe protokołu `WinkeyerProtocol` (`<09>` PinConfig, `<04>` Lead/Tail, status WK1 vs WK2/WK3), bufora `CwTerminalBuffer` oraz sterownika `cw_keyer.rs` (`tokio_serial`, DTR/RTS, Hamlib, TCI, CWX). | - Historyczny `FUNC-004` został zamknięty w `1.4.0` poprzez implementację sterownika portu szeregowego `tokio_serial` w `src/cat/cw_keyer.rs` i kontrolki PinConfig/PTT Lead/Tail w `src/gui/cw_terminal.rs`. | - Walidacja na fizycznym kluczu K1EL WinKeyer USB (WK2 / WK3) oraz interfejsie DTR/RTS (brak fizycznego HIL). |
| **Voice Keyer i Nagrywanie Audio** | `src/gui/voice_keyer.rs`<br>`src/media/voice_keyer.rs`<br>`src/media/audio_recorder.rs` | Testy ścieżek plików WAV, `probe_wav_file` przed PTT, zwalniania PTT między cyklami powtarzania i inicjalizacji stanu. | - Historyczne `CAT-008` / `FUNC-004` zamknięte w kodzie (`request_tx_confirmed`/`release_tx_confirmed`, walidacja WAV przed PTT, poprawne zatrzymanie nagrywania i `request_stop()` w `on_exit`). | - Dobór karty dźwiękowej TX/RX (kodek USB w transceiverze vs głośniki systemowe) — obecnie `rodio`/`cpal` otwiera wyłącznie domyślne urządzenie systemowe. |

---

## 3. Minimalny Zestaw Warunków Wejścia do Fizycznych Testów Sprzętowych (Stage 7B)

Przed podłączeniem fizycznego transceivera do procedury HIL należało zamknąć następujące zadania programowe. **Wszystkie pięć jest zamkniętych w kodzie**
(między innymi `CAT-006` i `CAT-015`); lista zostaje jako historia:
1. Przenieść implementacje `probe()` do `impl RigBackend` w backendach `IcomCiV`, `Yaesu`, `Elecraft`, `FlexRadio` oraz `Tci` (`CAT-003`).
2. Naprawić potwierdzanie PTT w `TciBackend`, `FlexRadioBackend`, `YaesuBackend`, `ElecraftBackend` i `KenwoodBackend` (`CAT-002`, `CAT-005`, `CAT-012`).
3. Naprawić kodowanie Big-Endian BCD dla S-metra/mocy oraz komendy `0x21` (RIT/XIT) w `IcomCiVBackend` (`CAT-004`, `CAT-011`) oraz rezolucję adresu CI-V w `HilTestBenchManifest::to_rig_config` (`CAT-016`).
4. Naprawić `RigHub::resync_tx_arbiter` (`last_state_update` + `StateFreshness::Stale`, `CAT-006`).
5. Zabezpieczyć `HilHardwareSession::execute_controlled_ptt` poprzez pełne użycie `acquire_tx_guard` i `release_and_confirm_rx` (`CAT-015`).

---

## 4. Macierz zgodności protokołów — weryfikacja programowa (P0-F14, 2026-11-15)

Sekcja zapisuje **programową** weryfikację ramek PTT (`ADR-73`–`ADR-80`, `ADR-122`)
wobec oficjalnej dokumentacji producentów. Nie jest dowodem zachowania sprzętu.

Flagi tej sekcji:

- `SOFTWARE_ONLY_VERIFICATION=true`
- `HARDWARE_BEHAVIOUR_NOT_VERIFIED=true`
- `TEST_DOUBLE_PRODUCTION_EXCLUSION_VERIFIED=true`
- `REAL_PTT_EXECUTED=false`, `RF_TRANSMISSION_EXECUTED=false`, `HIL_EXECUTED=false`

Legenda statusów: `OFFICIAL_MODEL_SPECIFIC_VERIFIED`, `OFFICIAL_FAMILY_LEVEL_VERIFIED`,
`OFFICIAL_PROTOCOL_LEVEL_VERIFIED`, `DOCUMENTATION_NOT_FOUND`.

| Producent | Model / rodzina | Backend | Transport | PTT ON | PTT OFF | Dokument oficjalny (rewizja) | Odpowiedź / potwierdzenie | Timeout | Cleanup po ON | Test | Status dokumentacyjny |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Icom | IC-7610 | `IcomCiV` | Serial CI-V | `1C 00 01` | `1C 00 00` | CI-V Reference Guide **A7380-7EX-4**, Sep. 2025 | ramka statusu `1C 00 <00/01>`; `*1` auto-output tylko gdy `1C 04`=ON | `write_timeout`/`read_timeout` konfiguracji | `RX` + `poll()` (ConfirmedRx) | `protocol_conformance`, `cat_f14_fail_safe` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Icom | IC-7300 | `IcomCiV` | Serial CI-V | `1C 00 01` | `1C 00 00` | 補足説明書 CI-V **A7290-2J-8**, 2023-12 | ramka `1C` (00=受信, 01=送信) | j.w. | j.w. | `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Icom | IC-705 | `IcomCiV` | Serial CI-V | `1C 00 01` | `1C 00 00` | CI-V Reference Guide **A7560-8EX-1** (2020) — wiersze odczytane; wydanie **-4b** (Mar. 2021) jest zaszyfrowane AES-256 | ramka statusu `1C 00 <00/01>`; `14 0A` moc; `15 02` S-meter | `write_timeout`/`read_timeout` konfiguracji | `RX` + `poll()` (ConfirmedRx) | `protocol_conformance`, `cat_f14_fail_safe` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Icom | IC-706MKIIG | `IcomCiV` | Serial CI-V | `1C 00 01` (protokół CI-V) | `1C 00 00` | instrukcja modelu (DE, s. 46): tabela komend kończy się na `19`; brak `1C`/`21`/`25` | j.w. | j.w. | j.w. | — | `DOCUMENTATION_PARTIAL` — PTT/RIT/split przez CI-V nieudokumentowane; `HARDWARE_BEHAVIOUR_NOT_VERIFIED` |
| Yaesu | FT-891 | `Yaesu` | Serial | `TX1;` | `TX0;` | CAT Operation Reference **1909-C** (2019) | Answer `TX P1;` (P1=1 TX, 0 RX, 2 „RADIO TX ON, CAT TX OFF”) | brak reguły w dokumencie; `CAT TOT` 10 ms (menu) | `TX0;` + `TX;` (ConfirmedRx) | `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Yaesu | FT-991A | `Yaesu` | Serial | `TX1;` | `TX0;` | CAT Operation Reference **1711-D** (2017) / **1808-D** (DG-ID) | j.w. | j.w. | j.w. | `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Yaesu | FT-710 | `Yaesu` | Serial (CAT-1) | `TX1;` | `TX0;` | CAT Operation Reference **2306-C** (2023) | j.w. + AI push po zmianie stanu | j.w. | j.w. | `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Yaesu | FTDX10 | `Yaesu` | Serial (Enhanced COM) | `TX1;` | `TX0;` | CAT Operation Reference **2308-F** (2023) | j.w. | j.w. | j.w. | `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Kenwood | TS-590S / TS-590SG | `Kenwood` | Serial / USB | `TX;` | `RX;` | PC CONTROL COMMAND **B5A-0316-20/01** (2019-01-30) | odpowiedź tylko gdy AI ON; status `IF` P8 (0=RX, 1=TX) | brak reguły w dokumencie | `RX;` + status | `cat_018_kenwood_conformance`, `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` |
| Kenwood | TS-890S | `Kenwood` | Serial / LAN | `TX;` | `RX;` | PC CONTROL COMMAND **B5A-2944-00/01** (2019-01-30) | odpowiedź tylko gdy AI ON; **brak `IF` w referencji** — potwierdzenie wyłącznie Auto Information (`TX P1;`/`RX;`) | brak reguły | `RX;` | `cat_018_kenwood_conformance`, `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` (keying + kanał AI) |
| Kenwood | TS-990S | `Kenwood` | Serial / LAN | `TX;` | `RX;` | PC CONTROL COMMAND **B5A-3170-00** (2019-01-30) + instrukcja (s. 31–32): `IF` z P8 = zawsze 0 i P12 = split | j.w. (`IF` istnieje, lecz P8 nie potwierdza TX — kanał AI) | brak reguły | `RX;` | `cat_018_kenwood_conformance`, `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` (keying + kanał AI) |
| Elecraft | K3 / K3S / KX3 / KX2 | `Elecraft` | Serial | `TX;` | `RX;` | Programmer's Reference **Rev. G5** (2019-02-20) | `TQ;` → `TQ0;`/`TQ1;` | dokument: typowa odpowiedź <10 ms, najgorsza ~100 ms; brak reguły retry | `RX;` + `TQ;` | `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` (K3) / `OFFICIAL_FAMILY_LEVEL_VERIFIED` (K3S/KX3/KX2) |
| Elecraft | K4 / K4D / K4HD | `Elecraft` | TCP (K4) | `TX;` | `RX;` | K4 Programmer's Reference **Rev. D12** (2026-05-04) | `TQ;` → `TQ1;` (TQX od Rev. C10) | PING 1 s / drop po 10 s | `RX;` + `TQ;` | `protocol_conformance` | `OFFICIAL_MODEL_SPECIFIC_VERIFIED` (K4) / `OFFICIAL_FAMILY_LEVEL_VERIFIED` (K4D/K4HD) |
| FlexRadio | FLEX-6400/6600/8400/8600M | `FlexRadio` | TCP 4992 | `xmit 1` | `xmit 0` | SmartSDR TCP/IP API, `TCPIP xmit` rev `177f09f` (2024-07-01) + `interlock` status (2026-10-06) | `R<seq>|0|`; stan wyłącznie przez `S…|interlock state=… tx_allowed=…` | keepalive 1 s / 15 s | `xmit 0` + interlock RX | `protocol_conformance` | `OFFICIAL_FAMILY_LEVEL_VERIFIED` |
| Expert Electronics | TCI (SunSDR / Thetis) | `Tci` | WebSocket | `trx:0,true;` | `trx:0,false;` | TCI Protocol **2.1** (Sep. 2026) | `TRX:arg1,arg2;` (broadcast 30 ms tick; 200 ms monopoly) | brak wymaganego ack/timeout w specyfikacji | `trx:…,false;` + potwierdzenie | `protocol_conformance` | `OFFICIAL_PROTOCOL_LEVEL_VERIFIED` |
| Hamlib | `rigctld` (dowolny model backendu) | `Hamlib` | TCP | `T 1` | `T 0` | `rigctld(1)` @ **4.7.2** + `rig.h` | `RPRT x` (0 = OK, ujemne = kod błędu); `t` → 0/1/2/3 | brak timeoutu po stronie klienta w dokumentacji | `T 0` + `t` | `protocol_conformance` | `OFFICIAL_PROTOCOL_LEVEL_VERIFIED` |
| FLRig | FLRig 2.0.00 | `Flrig` | TCP XML-RPC 12345 | `rig.set_ptt` `<int>1</int>` | `rig.set_ptt` `<int>0</int>` | `xml_server.cxx` @ tag `v2.0.00` (metoda `n:i`; `rig.get_ptt` `i:n`) | `rig.set_ptt` → nil (brak `<value>`); `<int>0</int>` = transceiver offline / XML-RPC wyłączone (komenda **nie** wykonana); `rig.get_ptt` → `<int>` 0/1 | brak timeoutu XML-RPC w dokumentacji; klient 1500 ms | `rig.set_ptt 0` + `rig.get_ptt` | `cat_019_flrig_conformance`, `protocol_conformance` | `OFFICIAL_PROTOCOL_LEVEL_VERIFIED` |
| K1EL | WinKeyer USB (WK3) | `Winkeyer` | Serial (`tokio_serial` w `src/cat/cw_keyer.rs`) | nie dotyczy: PTT sterowane sprzętowo przez klawer (`<09>` PinConfig, `<04>` Lead/Tail) | `PTT On/Off 0x18` tylko gdy PTT wyłączone | WinKeyer3 IC Manual **Rev. 1.3** (2019-03-19), WKUSB **Rev. 1.4** (2023-09-02) | brak komendy hosta bezpośrednio załączającej PTT | tune watchdog 100 s | n/d (brak ścieżki hosta) | `cw_keyer`, `winkeyer` | `OFFICIAL_PROTOCOL_LEVEL_VERIFIED` / `PTT_NOT_SUPPORTED` (host) |

Uwagi:

1. Parser Kenwooda realizuje **udokumentowany model odpowiedzi** `TX P1;`: `P1=0` (`SEND`),
   `P1=1` (`DATA SEND`) i `P1=2` (`TX Tune`) oznaczają nadawanie; `RX;` oznacza odbiór. Sama
   komenda `TX;` nie jest udokumentowaną odpowiedzią. Kanał potwierdzenia jest modelowy:
   `IF` (P8) jest udokumentowany w instrukcji TS-590S/590SG oraz TS-990S (P8 = zawsze 0, więc
   nie potwierdza TX). Nowsza referencja TS-890S/TS-990S pomija `IF`, dlatego backend korzysta
   z odpowiedzi Auto Information i nie opiera potwierdzenia na `IF`.
   Szczegóły: [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md) (CAT-018).
2. Klient FLRig wysyła udokumentowany parametr `<int>` (`n:i`), akceptuje udokumentowaną
   odpowiedź `nil`, odrzuca każdą wartość zwracaną (w tym `<int>0</int>` = transceiver offline),
   wymusza `<int>` dla `rig.get_ptt` i odrzuca statusy HTTP inne niż 200. Brak fallbacku
   boolean/int: błąd typu kończy operację fail-closed. Szczegóły: [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md)
   (CAT-019).
3. Testowe implementacje protokołów istnieją wyłącznie w `tests/support/protocol_double.rs`,
   `tests/support/kenwood_wire.rs` i `tests/support/flrig_wire.rs` oraz w modułach
   `#[cfg(test)]`; nie są kompilowane do wersji release, nie są dostępne z GUI/CLI/konfiguracji/
   środowiska i nie ma na nie automatycznego fallbacku
   (`TEST_DOUBLE_PRODUCTION_EXCLUSION_VERIFIED=true`).

## Uzgodnienie z kodem (stan `release/1.4.0`)

Powyższa tabela jest punktem wyjścia audytu; poniższe pozycje opisują stan faktyczny kodu w HEAD.

- **Icom CI-V (`src/cat/native/icom/**`):**
  - Profile aktywne: `IC-705` (`0xA4`, 10 W), `IC-7300` (`0x94`, 100 W), `IC-7300MK2` (`0xB6`, 100 W),
    `IC-7610` (`0x98`, 100 W, `07 D0`/`07 D1`), `IC-7760` (`0xB2`, 200 W, `07 D0`/`07 D1`, `1A 06`),
    `IC-9700` (`0xA2`, 100 W), `IC-905` (`0xAC`, 10 W, 6-bajtowy BCD do 10 GHz),
    `IC-2730E` (`0x90`, 50 W), `IC-R8600` (`0x96`, odbiornik `power: false`, `ptt: false`),
    `IC-706MKIIG` (`0x58`, fail-closed: `ptt: false`, `rit: false`, `split_frequency: false`, `power: false` —
    `SetPtt` zwraca `Unsupported` i wysyła 0 bajtów).
  - Moc RF skalowana per `max_power_watts` z profilu modelu (bez sztywnego 100 W); adresy CI-V
    wyłącznie z profilu lub jawnej konfiguracji użytkownika (bez fallbacku `0x44`; dla modelu Icom nieznanego programowi bez podanego adresu używany jest `0x94`, więc adres trzeba wtedy wpisać).
  - Dwubajtowe `1A 06` (`DATA ON 01 01` / `DATA OFF 00 00`) tylko dla modeli wspierających,
    obsługa `DATA-L` oraz trybów `PSK`, `PSK-R`, `DD`; S-meter do `0241`, ramki CI-V do 1024 B.
- **Yaesu ASCII (`src/cat/native/yaesu/**`):**
  - Profile aktywne: `FT-891`, `FT-991A` (odrzuca PSK), `FT-710`, `FTDX10`, `FTDX101D`/`FTDX101MP`
    (9-cyfrowe `FA`; `FTDX101MP` wspiera `SetPower` przez `PC` do 200 W), `FTDX3000` i `FT-450D`
    (8-cyfrowe `FA`), oraz `FTX-1` (9-cyfrowe `FA`, split `ST`).
  - `IF` 25/27-znakowe bez wnioskowania TX/SPLIT, `ST;` w pollingu i AI, `ST`/`FT3` per model,
    obsługa offsetów RIT/XIT, obsługa ramek odrzucenia `?;` oraz wysyłanie `TX0;` po przekroczeniu
    timeoutu PTT.
- **Kenwood (`src/cat/native/kenwood/**`):**
  - `TS-590S/SG`: `MD` (kod `8` nieużywany, `9` = FSK-R), `IF` P8 jako kanał statusu, `FR` zgodny z TX VFO.
  - `TS-890S` / `TS-990S`: tryby przez `OM`, split przez `TB`, limity mocy 100/200 W (AM 25/50 W),
    S-meter 0–70, `TS-990S` `SetVfo` wykonuje `CB0;/CB1;` (wybór Main/Sub) i zwraca `Ok(())`,
    KNS LAN z bezpiecznym dekodowaniem UTF-16LE.
  - Wspólne: offsety RIT/XIT oraz komenda `TX1;` dla emisji cyfrowych (`FT4`, `JS8`, `DIGI`, `FSK`).
- **Elecraft (`src/cat/native/elecraft/**`):**
  - Dokładne dopasowanie nazw modeli, weryfikacja RX przez `TQX;` na `K4`/`K4D`/`K4HD` oraz `TQ;`
    na `K3`/`K3S`/`KX2`/`KX3`, keep-alive `PING;` co 1 s na K4 TCP, limit 110 W dla K3/K4,
    sufiks `L` w `PC` wyłącznie na K4.
- **FlexRadio SmartSDR (`src/cat/native/flexradio/**`):**
  - Dokładne dopasowanie modeli, `info` parsowane po przecinkach, `PKTUSB`/`PKTLSB` → `DIGU`/`DIGL`,
    `FLEX-6700R` jako odbiornik bez TX, `FLEX-6300` z 2 panadapterami, `AutoDiscovery` przez
    `discover_radios`, czyszczenie `ptt_request_pending` przy `disconnect()`, `safe_poll_commands`
    bez `sub interlock all`, poprawne skalowanie `rfpower`.
- **Protokoły zewnętrzne i arbitraż TX (`src/cat/{hub,tx_arbiter,service,hamlib,server,rotor,flrig,tci,winkeyer}.rs`, `src/digital/**`):**
  - **`TxArbiter` / `RigHub` / `RigService`:** awaryjne `SetPtt(false)` anuluje stan `Requesting`
    i zeruje watchdog TX (od `1.6.0` od 30 s do 10 min, domyślnie 3 min); `shutdown()` w `Unknown` podejmuje ograniczoną próbę RX;
    `RigHub::remove_rig` wysyła awaryjne `StopCw` i `SetPtt(false)`.
  - **Hamlib (`rigctld`, proxy, `rotctld`):** dekodowanie stanów PTT `1`/`2`/`3` jako nadawanie,
    `T 0\n` przy `disconnect()`; wbudowane proxy TCP wspiera passband w `M`, komendy CW
    `b`/`\send_morse`/`\stop_morse` oraz pełne `\dump_state`; `rotctld` działa fail-closed przy EOF.
  - **FLRig 2.0:** settery `n:*` korzystają z `call_nil()`, `set_power` wysyła `<int>`, `get_ptt`
    propaguje błędy zamiast zakładać RX, `disconnect()` wysyła PTT OFF.
  - **TCI 2.1:** parser ramek niewrażliwy na wielkość liter, WPM `1..=60`, zachowanie prosignów
    `|SK|`, poprawne skalowanie `drive`.
  - **K1EL WinKeyer (WK1–WK3):** komendy `<09>` PinConfig i `<04>` Lead/Tail, rozróżnienie bitu
    statusu `0x08` między WK1 a WK2/WK3.
  - **Mostki cyfrowe:** WSJT-X UDP (czyszczenie pustego znaku wg `NetworkMessage.hpp`, czasy
    Qt `QDateTime` timespecs `0..=3`, limit 64 peerów), JS8Call (odrzucanie `<= 0 Hz`),
    fldigi (domyślne RST zależne od emisji `59`/`599`, fail-closed `tx()`), N1MM (`set_broadcast(true)`).

Wszystkie powyższe zachowania są zweryfikowane wyłącznie programowo (testy jednostkowe i
integracyjne na mockach). Nie wykonano HIL ani emisji RF: `SOFTWARE_ONLY_VERIFICATION=true`,
`HARDWARE_BEHAVIOUR_NOT_VERIFIED=true`, `REAL_PTT_EXECUTED=false`, `RF_TRANSMISSION_EXECUTED=false`,
`HIL_EXECUTED=false`.

---

## 5. Zatrzymywanie nadawania w `1.6.0` (bramka `5A`) — do sprawdzenia na prawdziwym radiu

**Stan: NIEWYKONANE.** Wszystko poniżej sprawdzono tylko na atrapach w pamięci i na `127.0.0.1`.
Każdą próbę wykonuje człowiek przy radiu: sztuczne obciążenie 50 Ω zamiast anteny, najmniejsza
moc, limit czasu nadawania (TOT) włączony w radiu, wyłącznik zasilania pod ręką. `F-15` i jego
bramki obowiązują bez zmian.

| # | Co sprawdzić | Kroki | Wynik oczekiwany |
|---|---|---|---|
| 1 | OFF w czasie odczytu | odpytywanie co 250 ms; `Ctrl+Shift+F7`, po 5 s `Ctrl+F7`; 20 razy | radio przechodzi na odbiór bez zauważalnej zwłoki, na pasku „Odbiór” |
| 2 | OFF podczas zmiany częstotliwości | kręć pokrętłem VFO w programie i naciśnij `Ctrl+F7` | jak wyżej, częstotliwość w programie zgodna z radiem |
| 3 | Icom z echem CI-V i bez | ustawienie „CI-V USB Echo Back” włączone, potem wyłączone; próby 1 i 2 | brak „TX nieznany”, brak przesuniętych odczytów |
| 4 | Radio bez odczytu PTT (np. Hamlib z `RPRT -11`) | ON, OFF, okno „Stan TX” | „TX nieznany”; potwierdzenie działa dopiero po „Wyślij PTT OFF i sprawdź”; następne ON jest możliwe |
| 5 | Limit czasu nadawania | ustaw 30 s, włącz PTT i czekaj | odliczanie, po 30 s radio odbiera, komunikat z nazwą radia i czasem |
| 6 | Zerwane łącze podczas nadawania | ON, wyjmij przewód CAT, włóż go po 10 s | „TX nieznany”, po powrocie łącza OFF i odbiór. **Bez przewodu program nie zatrzyma radia: wyłącz je przy urządzeniu** |
| 7 | „STOP TX” | klucz głosowy, tekst CW, PTT z REST, nadawanie z mikrofonu; za każdym razem „STOP TX” | radio odbiera; przy wciśniętym mikrofonie program podaje nazwę radia, które dalej nadaje |
| 8 | Proxy Hamlib | WSJT-X przez port proxy, `Tune`, potem zamknij WSJT-X w czasie nadawania | radio przechodzi na odbiór |
| 9 | Dwa radia | ON na drugim radiu, aktywna zakładka pierwszego, `Ctrl+F7` | wyłącza się drugie, pierwsze nie dostaje polecenia |
| 10 | FlexRadio: ON i zaraz OFF | `Ctrl+Shift+F7` i od razu `Ctrl+F7`, 20 razy, z włączoną diagnostyką CAT | „Odbiór” dopiero po `interlock state=READY`, które przyszło po `xmit 1`; zapisz kolejność odpowiedzi `R…` i stanów `PTT_REQUESTED`, `TRANSMITTING`, `UNKEY_REQUESTED`, `READY` |

Po każdej próbie zapisz raport z okna „Diagnostyka CAT”: zawiera czasy od żądania OFF do zapisu
i do odczytu odbioru.

---

## 6. Sterowanie radiem w `1.6.0` (bramka `7A`) — próby na sztucznym obciążeniu

**Stan: NIEWYKONANE.** Program był sprawdzany tylko z atrapami radia. Warunki jak w §5: sztuczne obciążenie 50 Ω,
najmniejsza moc, limit czasu nadawania (TOT) włączony w radiu, wyłącznik zasilania pod ręką. Przed próbą włącz
„Diagnostykę CAT”, po próbie zapisz raport. **Gdy wynik jest inny niż oczekiwany, wyłącz radio i przerwij próby.**

### 6.1. Próby wspólne dla każdego radia

| # | Co sprawdzić | Kroki | Wynik oczekiwany |
|---|---|---|---|
| A | STOP | `Ctrl+Shift+F7`, po 3 s „STOP TX”; to samo z kluczem głosowym i z tekstem CW | radio odbiera od razu, na pasku „Odbiór”; reszta tekstu CW nie jest nadawana |
| B | OFF w otwartym oknie | `Ctrl+Shift+F7`, potem otwórz „Ustawienia CAT” i naciśnij `Ctrl+F7` | radio odbiera; `Ctrl+Shift+F7` przy otwartym oknie nic nie robi |
| C | ON bez potwierdzenia | w radiu włącz blokadę nadawania (TX INHIBIT) albo ustaw pasmo, na którym radio nie nadaje; `Ctrl+Shift+F7` | program mówi, że radio nie potwierdziło, wysyła OFF i nie pokazuje nadawania |
| D | Zerwane łącze | nadawaj i wyjmij przewód CAT; **wyłącz nadawanie przy radiu**; włóż przewód | „TX nieznany”, a po pierwszym odczycie „odbiera” powrót do „Odbiór” |
| E | Stan po połączeniu | ustaw na radiu CW i split, dopiero potem połącz program | program pokazuje częstotliwość, emisję, VFO i split takie jak radio |
| F | Odmowa | poproś o częstotliwość spoza zakresu radia | komunikat o odmowie, w programie zostaje stan z radia |
| G | Spot z `UP 2` | radio w splicie z poprzedniej stacji; kliknij spot CW z „UP 2” | odbiór na spocie, nadawanie 2 kHz wyżej, oba VFO w CW; dopiero wtedy krótko nadaj i sprawdź częstotliwość na drugim odbiorniku |
| H | QSO w splicie | po próbie G zapisz QSO | w QSO obie częstotliwości i CW |

### 6.2. VFO B i split osobno dla każdego producenta

| Radio | Kroki | Wynik oczekiwany |
|---|---|---|
| Yaesu FTDX101, FTDX10, FT-710, FTX-1 | przejdź na radiu na VFO B; zmień emisję B; „⇄ A/B”; split z programu i z radia | program podąża za B razem z emisją; przycisk zmienia VFO odbioru; split włącza się **i wyłącza** za każdym razem (10 razy) |
| Yaesu FTDX3000 | jak wyżej; patrz na wyświetlacz przy włączaniu splitu | radio przechodzi na chwilę na drugie VFO i wraca |
| Yaesu FT-991A, FT-891 | „⇄ A/B”, split z programu | częstotliwości A i B się zamieniają; odbiór zostaje na A |
| Kenwood TS-590, TS-890 | VFO B i split z radia i z programu | program podąża za B; po wyłączeniu splitu nadawanie wraca na VFO odbioru |
| Kenwood TS-990 | przejdź na pasmo SUB; ustaw tam inną emisję | program pokazuje częstotliwość i emisję SUB |
| Elecraft K3, KX3, K4 | włącz split na radiu, potem „⇄ A/B” | split zostaje włączony; częstotliwości się zamieniają; program pokazuje split |
| Elecraft w DATA | FT8 albo RTTY w splicie | VFO B w tym samym rodzaju DATA co A, zanim split się włączy |
| Icom z poleceniem `26` | split z programu, na VFO B wcześniej inna emisja | nadawanie w emisji odbioru, razem z trybem DATA i filtrem |
| Icom bez polecenia `26` | jak wyżej; patrz na wyświetlacz | radio zamienia VFO na chwilę i wraca |
| FlexRadio | jeden slice, split z programu; potem dwa slice'y tego samego klienta | najpierw odmowa z wyjaśnieniem i nic się nie zmienia; potem nadawanie na drugim slice'ie, odbiór stoi w miejscu |
| FlexRadio z drugim programem | slice nadawania należy do innego klienta | program go nie zmienia |
| FlexRadio bezczynne | zostaw połączone 10 minut bez ruchu | stan „połączono”, bez ostrzeżeń |
| TCI | split i VFO B w ExpertSDR lub Thetis; „⇄ A/B” | odbiór A, nadawanie B; częstotliwości się zamieniają |
| FLRig | VFO B i split w FLRig i w programie | oba programy pokazują to samo |
| Hamlib | split z programu z włączonym podglądem wyświetlacza | split może mignąć przed ustawieniem emisji, na końcu wszystko się zgadza |

### 6.3. Filtr, rotor i udostępnianie CAT

| Co sprawdzić | Wynik oczekiwany |
|---|---|
| przyciski filtru FIL1–FIL3 (Icom: numer filtru; pozostałe: szerokość) | radio zmienia filtr, a dopiero potem przycisk jest wyróżniony |
| rotor: obrót z mapy | program pokazuje położenie z rotora w czasie ruchu, a nie cel |
| WSJT-X przez port udostępniania przy dwóch radiach | WSJT-X widzi radio, z którym się połączył, także po zmianie karty w programie |
