# SPLogbook — Verified baseline

Single source of truth for verified test counters and dependency-audit state. Counters appear
only here; every other document links to this file. Never update a counter without a real
measurement, and always record the measurement date.

**Data pomiaru:** 2027-01-02 (ostatni pomiar: `v1.6.0` Bramka `#7` zlecenie `7C` — poprawki po ponownym audycie: koniec tekstu CW i potwierdzenie STOP, nieznane VFO i split, dziennik otwarty w dwóch programach, QSO z różnych komputerów, Multi-Op, pola i eksport, niepewne wysyłki, ustawienia, nagrania i aktualizacje; +126 testów; 2027-01-01 zlecenie `7B` — dane dziennika, dyplomy i zawody według zasad, serwisy, Multi-Op, REST, dane z sieci, aktualizacje i wtyczki, okna, nagrania i zdjęcia, teksty i podręcznik, `zbus 5.19.3`; +242 testy; 2026-12-31 zlecenie `7A.1` — dzierżawa CW klucza lokalnego niezależna od tekstu z CAT, `zbus 5.19.2` i koniec wyjątku `RUSTSEC-2026-0724`; +5 testów; wcześniej tego dnia zlecenie `7A` — nadawanie i sterowanie radiem po audycie: potwierdzenie PTT, zasady PTT dla telegrafii, zatrzymanie całej stacji, stan z radia, VFO B i split, FlexRadio, udostępnianie CAT, rotor i ustawienia CAT; +107 testów; 2026-12-28 Bramka `#6` zlecenie `6.1` — nazwy języków zamiast flag, znak własnej stacji, kraj, adres i port oraz nazwa pierwszego dziennika w języku programu; +15 testów; 2026-12-27 Bramka `#6` — języki czeski, słowacki i ukraiński (`beta`), język systemu przy pierwszym starcie, zgłaszanie błędów w tłumaczeniu, test uciętych tekstów w 10 językach; +29 testów; wcześniej tego dnia czasowy wyjątek `RUSTSEC-2026-0724` w `cargo audit`; +1 test; wcześniej tego dnia Bramka `#5` zlecenie `5B.1` — różnica między znakiem w ustawieniach a znakiem dziennika zastana przy starcie jest pytaniem do operatora; +30 testów; wcześniej tego dnia zlecenie `5B` — własny znak i operator w każdym QSO, dane stacji i usuwanie w Oknie dzienników, „Kontrola dziennika” z podglądem i cofaniem, logowanie Kenwood LAN w ustawieniach radia, WWFF w profilu i w CSV, okno postępu migracji dziennika oraz drobne błędy z audytów; +115 testów; 2026-12-26 zlecenie `5A.1` — FlexRadio potwierdza odbiór tylko stanem nowszym niż `xmit 1`, dwa testy niezależne od czasu i losowego separatora, zwalnianie portu po przekroczeniu limitu łączenia; +8 testów; wcześniej tego dnia zlecenie `5A` — `PTT OFF` przed wszystkimi poleceniami, Icom CI-V, watchdog nadawania, proxy Hamlib i moc, okno „Stan TX” i „STOP TX”, diagnostyka czasu OFF; +78 testów; wcześniej tego dnia Bramka `#2` zlecenie `2C` — formularz QSO, referencje obu stacji i ręczny czas; +42 testy; wcześniej tego dnia Bramka `#4` zlecenie `4B.1` — QSO poprawione w trakcie wysyłania i zakaz wysyłki dla QSO w kolejce; +12 testów; wcześniej tego dnia zlecenie `4B` — import ADIF w tle, jedna kolejka wysyłki do siedmiu serwisów, przyrostowe potwierdzenia LoTW i eQSL, QRZ, Club Log REST API v1, Wavelog i Cloudlog, panel „Potwierdzenia i serwisy”; +128 testów; 2026-12-25 zlecenie `4A` — lista stacji i lista „Do zawołania” z WSJT-X / JTDX, kwadraty lokatora na mapach, JS8Call w obie strony i FLDigi; +159 testów; wcześniej tego dnia Bramka `#3` zlecenie `3B` — mapa azymutalna, mapa słyszalności, porównanie anten i mocy oraz „Gdzie teraz zawołać?”; +71 testów; wcześniej tego dnia zlecenie `3A.1` — łączności przez przemiennik i satelitę nie są zgłaszane do PSK Reporter; +8 testów; wcześniej tego dnia zlecenie `3A` — pogoda kosmiczna z NOAA SWPC, spoty i zapowiedzi WWFF, PSK Reporter (odbiór i wysyłanie), kalendarz `.ics` i okno źródeł danych; +150 testów; 2026-12-24 Bramka `#2` zlecenie `2B.1` — kopia dużego usunięcia nie przepada przy cofaniu; +9 testów; wcześniej tego dnia zlecenie `2B` — zapis edycji bez utraty danych, trwałe cofanie z historii zmian, tabela dziennika bez myszy, zmiana skrótów, paleta poleceń i profile z radiem, kluczem i wtyczkami; +111 testów; wcześniej tego dnia zlecenie `2A` — polecenia w polu znaku, Call History, cyfry skrócone w odbieranej wymianie, panel „zrobione” i jedna lista podpowiedzi; +122 testów; wcześniej tego dnia Bramka `#1` podbramka `1D.1` — jedna nazwa emisji w dzienniku i w spocie, split tylko w paśmie stacji, stacje `/MM` i `/AM` w zawodach według regulaminów, kolory panoramy SDR na ciemnym tle, niepowtarzalne numery reguł alertów i ustawienia z nowszej wersji; +27 testów; wcześniej tego dnia podbramka `1D` — reguły alertów spotów, lista użytkowników LoTW i okno alertów; +53 testów; wcześniej podbramka `1C.3` — mnożniki i duplikaty w zawodach; +53 testów; wcześniej tego dnia podbramka `1C.2a` — strojenie z panoramy z emisją i splitem, referencje korespondenta z każdego widoku; +5 testów; wcześniej tego dnia podbramka `1C.2`, część 2: panorama pasma; +21 testów; wcześniej tego dnia podbramka `1C.2` — zasady oceny spotów (potwierdzenie, statusy, pasma), podpowiedź „dlaczego potrzebna”, wspólna legenda i filtr statusu; +17 testów; wcześniej tego dnia podbramka `1C.1a` — migawka ocen spotów zmieniana przyrostowo deltami `DeltaHub` (pełny odczyt tylko na starcie, po zmianie dziennika, `JournalReset`, luce w `seq` i błędzie); +10 testów; wcześniej tego dnia podbramka `1C.1a` — spot spoza pasm amatorskich (`OTHER`) oceniany tylko według kraju i klasy emisji, bez fałszywego `New Band`; +2 testy; wcześniej tego dnia podbramka `1C.1` — ocena spotów („needed”) z liczników `agg_journal_slot` przez pulę RO w tle, bez blokady silnika dyplomów w klatce (statusy `new_slot` i `unconfirmed`, emisje klasami), normalizacja statusów QSL `V` / `y` przy imporcie ADIF i z LAN Sync, `DXCC = 0` poza licznikami dyplomów; +26 testów; wcześniej tego dnia podbramka `1B.1` — zgłoszenie automatyczne (RBN, WSJT-X) nie zastępuje komentarza ani zgłaszającego człowieka przez okno deduplikacji, spot człowieka odświeżony przez RBN poza limitem RBN, brak poleceń dla węzła AR Cluster (prośba o własny filtr raz na połączenie); +9 testów; wcześniej tego dnia podbramka `1B` — spoty skimmerów RBN przekazywane przez węzeł klastra (parser linii CC Cluster / AR Cluster / DX Spider na fiksturach syntetycznych, najlepszy SNR i liczba skimmerów w agregatorze, limit RBN, odległość do skimmera), polecenia węzła włączające i wyłączające te spoty (opt-in, domyślnie wyłączone, rozpoznanie węzła z powitania) i dymek wiersza RBN; +32 testy; wcześniej tego dnia podbramka `1A.1` — przełącznik dekodów CQ WSJT-X / JTDX w ustawieniach spotów (domyślnie wyłączony; wyłączenie usuwa wpisy zgłoszone wyłącznie przez WSJT-X), licznik `reports` agregatora liczy tylko niezależne zgłoszenia (nowe źródło albo nowy zgłaszający); +7 testów; wcześniej tego dnia podbramka `1A` — wspólny agregator spotów (Telnet, POTA, SOTA, dekody CQ WSJT-X, spoty lokalne; deduplikacja, twarde limity i retencja wieku), utwardzenie spotów `F-LOW-10` (częstotliwość `INFINITY` / `NaN` / spoza zakresu, ANSI i znaki sterujące), FlexRadio bez slice'a bez zastępczych 14.000 MHz (`3.12`) i częstotliwość spotu / VFO zachowana przy radiu CAT bez odczytu (`3.13`); +18 testów; wcześniej tego dnia `v1.6.0` integracja PR `#20` — okno CAT Settings uruchamia CAT po przywróceniu `cat_station`, „Połącz” włącza edytowane radio, „Zapisz” nie włącza wyłączonych radiów i zatrzymuje CAT bez włączonego radia, `start_cat_service` bez włączonego radia nie startuje pustego `CatRuntime`; +4 testy; wcześniej tego dnia `v1.6.0` Bramka `#0` — przypięty opublikowany tag `v1.5.0`, `CURRENT_RELEASE_TAG` = `v1.6.0`, `build-and-release.yml` tylko dla tagów `v*` i ręcznego uruchomienia (model trunk-based na `main`); +1 test; wcześniej tego dnia `v1.5.0` Bramka `#10` podbramka `10B.2` — przygotowanie wydania `1.5.0`: wersja `1.4.1 → 1.5.0`, wpis `1.5.0` w changelogu programu w 7 językach, AppStream i `%changelog` RPM; liczba testów bez zmian, `cargo audit` 1683 advisories / 681 crate'ów; 2026-12-22 podbramka `10B.1j` — warunki re-audytu zamknięcia: FlexRadio bez starego RX po anulowanym `xmit`, potwierdzenie PTT krótsze niż termin huba, odrzucone `xmit 0` nie zwalnia nadajnika, `Drop` jak `disconnect()`; PTT ON z potwierdzeniem „w toku” z odświeżeniem migawki; zapasowy `Enter` zawodów zablokowany za oknem modalnym; kanoniczne adresy zdjęć bez znaków sterujących; nagrywanie i odtwarzanie bez osieroconych procesów (`Drop`, blokada startu, zatrzymanie przy wyjściu); rollback fallbacku PowerShell raportuje nieudane przywrócenie i zawsze zdejmuje blokadę; +12 testów; 2026-12-22 podbramka `10B.1i` — tabela spotów klastra wypełnia wysokość panelu i okna przy zamkniętym i otwartym panelu filtrów (przewijany panel filtrów), etykiety panoramy pasma przycięte do płótna skali, a stos spotów na jednej częstotliwości kończy znacznik `+N` z listą znaków w podpowiedzi; +4 testy; 2026-12-22 podbramka `10B.1h` — LAN Sync zatrzymuje się także przy zamkniętym kanale i w trakcie uzgadniania, Peer łączy się z limitem czasu i wymaga zaszyfrowanej wiadomości od Hosta (zgodnie z 1.4.1), ciche połączenia nie zajmują slotów Argon2id (2 s na `ClientHello`, 16 na adres, 64 oczekujące), ograniczone akumulatory i wysyłka catch-upu z limitem czasu; wtyczki tylko z oficjalnego repozytorium, odczyty katalogu, skryptów i odpowiedzi usług z limitem rozmiaru; wybrane F-MED: kopia do Undo przed masowym usuwaniem, teksty przywrócenia i pytania, `Esc` w oknie raportów awarii, nagrania Voice Keyera, eQSL, dowód zdrowia i fallback PowerShell aktualizatora, REST API (błędy, eksport, stan radia), Telnet, kolejka wysyłek, redakcja hasła LoTW, Cloudlog `https://`; +31 testów; 2026-12-17 podbramka `10B.1g` — warunki re-audytów R1 i R2 oraz blokery pełnego audytu: PTT OFF i rozłączenie po przekroczeniu czasu w Hamlib, TCI, FlexRadio, Kenwood i Icom, stan RX tylko z odczytu radia, watchdog TX do potwierdzonego RX, jedno zadanie Voice Keyera zatrzymywane po utracie fokusu i przy oknie modalnym, PTT z palety poleceń, skróty globalne za oknem modalnym, adresy zdjęć z callbooka, prywatny plik nagrania; +51 testów; 2026-12-17 podbramka `10B.1f` — PTT OFF po przerwanej wymianie z `rigctld` zamyka tylko kierunek zapisu starego gniazda i odbiera resztę z limitem czasu i danych, więc spóźniona odpowiedź nie resetuje połączenia; +3 testy; 2026-12-17 podbramka `10B.1e` — częstotliwość w QSO tylko z rzeczywistego źródła (CAT, strojenie, spot, WSJT-X, JS8Call), także na 20 m bez CAT; przerwana wymiana z FLRig zamyka połączenie, więc spóźniona odpowiedź nie trafia do następnego zapytania; +9 testów; 2026-12-17 podbramka `10B.1d` — ściślejsza kontrola lokalnych żądań REST API, PTT OFF przed zatrzymaniem `rigctld` i brak przesuniętych odpowiedzi po przerwanej wymianie, QSO bez znanej częstotliwości, dane z callbooka tylko dla właściwego znaku, dane stacji w opuszczanym dzienniku, jeden moduł kółka myszy (ząbek = krok VFO), jednoznaczne numery ADR i tabela wyjątków `cargo audit`; +47 testów; 2026-12-17 podbramka `10B.1b` — poprawki Przebiegu B audytu i `C-07`: jeden wpis `LogIndex` na `id` w delcie, `JournalReset` w trakcie przebudowy dyplomów ponawia ją, Online Sync / okno dzienników / kolejka QSL / zapytania wtyczek przez `DbHandle` (strażnik połączenia piszącego w `src/gui/**`, ratchet `.lock()` 52 → 44), strumieniowy eksport filtra, stany błędu z „Ponów” (statystyki, widoki dyplomów, indeks), sponsor w szczegółach dyplomu, SCP z delt, masowe usuwanie bez synchronicznej ścieżki, `id` pasków panoramy, wersja listy spotów; optymalizacje klatki po zapisie: domyślny porządek `LogIndex` bez sortowania, wirtualizacja tabeli klastra, rekord z delty w cache stron; +22 testy; 2026-12-13 podbramka `10B.1a` — poprawki po niezależnym audycie `main..dev/1.5.0` (Przebiegi A i C): rollback D-10 (stan `ReopenFailed` po nieudanej podmianie i ponownym otwarciu, unikalne nazwy ADIF, różnice `qso_extra`, plan sprawdzany ponownie pod wstrzymanym `DbHandle`), retencja `qso_history` przy zamknięciu, `DbHandle` odporny na panikę odbiorcy delty i z pokoleniami puli czytelników, blokada znacznika sesji (`dev`/`ino`, Windows bez `FILE_SHARE_DELETE`), import pomijający duplikat zapisany równolegle, schemat w `Test-HealthProof` fallbacku PowerShell, redakcja raportu CAT (`##ID`, IP, nazwy DNS, pełne linie RX Flex), FTS5/REST API (`\0`, limity filtrów, ogólne 500) i Cabrillo (znaki sterujące, seriale WPX, `CATEGORY-TRANSMITTER`); +25 testów regresyjnych; wcześniej tego dnia podbramka `10B.1` — zdjęcie ścieżki awaryjnej `SPLOG_LOG_VIEW=legacy` i bufora tabeli z `src/gui` (wyrocznia testu różnicowego w `tests/support/log_view_oracle.rs`, testy F-16 i testy cache widoku na wyniku `LogIndex`; −8 testów martwego silnika bufora), ratchet `.lock()` 52 / `log_db` 5, `FULL_LOG_EXCEPTIONS` puste, diagnostyka `O12` i sekcja `d13_budgets` w `perf_v141_baseline`, `cargo audit` bez nieaktualnych `RUSTSEC-2026-0249` / `RUSTSEC-2026-0097`; 2026-12-12 podbramka `9B.2` — benchmark `Klawisz → CAT / PTT OFF` (`tests/perf_v150_cat_latency.rs`, opt-in) i zawsze uruchamiane testy kolejności PTT OFF / `Abort` CW, krok w `perf-nightly.yml`; 2026-12-11 podbramka `9B.1` — diagnostyka CAT: rejestracja ramek TX/RX/ERR/EVENT w 6 rodzinach transportów, redakcja D-18 (u źródła `##ID` KNS, przy eksporcie `Redactor` + `grid=` + polityka hostów), raport i niemodalne okno „Diagnostyka CAT”; wcześniej tego dnia Bramka `#8` podbramka `8B.2` — AccessKit w pozostałych widokach: tabela dziennika (wiersze z kontekstem QSO, leniwie), okno edycji QSO, kolumny, VFO, paski programu, okno zawodów, terminal CW, panorama (zbiorcza etykieta płótna), macierz dyplomów, ustawienia CAT, modale; wcześniej tego dnia podbramka `8B.1` — AccessKit: feature `accesskit` w `eframe` (adapter czytników ekranu, zero nowego C), `gui::a11y`, nazwy kontrolek formularza QSO i MiniHud, regiony `live` toastów i DUPE, kontroler drzewa headless; wcześniej tego dnia Bramka `#7` podbramka `7B.2` — FTS5 dla filtra zaawansowanego, keyset `GET /api/v1/qsos` (`cursor`, `X-Next-Cursor`), eksport filtra GUI przez `DbHandle`, ratchet `.lock()` 54 → 53; wcześniej tego dnia Panorama pasma — kilka jednoczesnych pasków (Auto + przypięte, do 4), wspólny indeks spotów po paśmie; wcześniej tego dnia Bramka `#7` podbramka `7B.1` — Cabrillo: kolumna nadajnika `t` wg WWROF (M/2, CQWW M/S), dynamiczne kolumny wymiany do 32 znaków, seriale WPX per nadajnik, `CATEGORY-TRANSMITTER` i wybór TX w UI; wcześniej tego dnia poprawka `#6c` — usuwanie z `LogIndex` po kluczu `(chrono_utc, id)` zamiast pełnego skanu, jedno nałożenie delty dla zapisów GUI, debounce statystyk 1,5 s, izolacja scenariuszy pomiaru; wcześniej tego dnia poprawka `#6b` — `DbHandle` zwalnia blokadę pisarza przed publikacją delt i odpowiedzią (wyścig wykryty w próbnym CI Linux); wcześniej tego dnia Bramka `#6` podbramka `6B.2` na gałęzi `dev/1.5.0` — widoki DXCC Challenge / 5BDXCC / 5BWAZ / CQ DX Marathon / macierz z `agg_journal_slot`, leniwe szczegóły, odczyty okna dzienników i `online_sync_upload` przez `DbHandle`, deterministyczny test astronomii; 2026-12-10 `6B.1` — rdzeń `QsoDelta`/`DeltaHub`, `qso_history` w transakcji pisarza, `AwardsEngine` na licznikach, ingest bez pełnych odczytów dziennika; wcześniej tego dnia `5B.2` — GUI na `LogIndex`, start „okno najpierw” (worker `log-load`), eksporty strumieniowe przez pulę RO, strażnik zakazu pełnego dziennika w `src/gui/**`; wcześniej tego dnia 5B.1 (rdzeń `LogIndex`) i Bramki `#1` (D-10), `#2` (D-29), `#3` (`DbHandle`) i `#4` (Migracja 12); pełny przebieg bez filtra, `--locked --no-fail-fast`; poprzednio 2026-12-09, Bramka `#0`)
**Środowisko:** Fedora Linux x86_64, `rustc 1.99.0`, `cargo 1.99.0`
**HEAD pomiaru:** commit zawierający ten plik (`git log -1 --format=%H`)

---

## 1. Canonical counting command

```
cargo +1.99.0 test --locked --workspace --all-targets --no-fail-fast
```

- Registered = the number of tests reported by `cargo test --workspace --all-targets -- --list`.
- Executed = tests that ran (registered minus ignored minus filtered).
- Filtered = tests excluded on a restricted host only (`0` on Linux and in CI; on an interactive
  Windows sandbox the host-limited test `windows_helper_test::powershell_real_execution_full_cycle_success`
  may be skipped with `-- --skip powershell_real_execution_full_cycle_success`, giving `1`).
- Ignored = tests whose bodies are not run (**11** total):
  - **10** hardware-in-the-loop tests in `tests/cat_native_7.rs` marked `#[ignore = "hardware-in-the-loop"]`;
  - **1** manual developer tool test in `src/core/crash_report.rs`
    (`core::crash_report::tests::write_real_crash_report_for_the_symbolizer`, added in `v1.4.1` gate `#8`)
    marked `#[ignore = "manual: writes a real crash report for scripts/symbolize_crash_report.py"]`.

## 2. Workspace counters

| Metric | Value |
|---|---|
| TOTAL REGISTERED TESTS: | 6688 |
| TOTAL EXECUTED TESTS: | 6677 |
| TOTAL PASSED TESTS: | 6677 |
| TOTAL FAILED TESTS: | 0 |
| TOTAL IGNORED TESTS: | 11 |
| HIL IGNORED TESTS: | 10 |
| MANUAL TOOL IGNORED TESTS: | 1 |
| TOTAL FILTERED TESTS: | 0 |
| Doc-tests | 0 |
| Test binaries | 62 |

On Fedora Linux and in CI the full workspace runs unfiltered (`TOTAL FILTERED TESTS: 0`, including
all 39 tests in `windows_helper_test`). On interactive Windows sandboxes where
`windows_helper_test::powershell_real_execution_full_cycle_success` can block on a Windows security
prompt, that single test may still be skipped locally (`filtered <= 1`); CI never filters it.

**Test zależny od zegara — naprawiony 2026-12-11 (`cc5875f`):**
`core::astronomy::tests::test_lunar_coordinates` używał `Timestamp::now()` i granicy 410 000 km,
a `calculate_eme` liczy odległość topocentryczną (do ~413 100 km w apogeum z Księżycem pod
horyzontem). Test liczy teraz dla stałych chwil UTC (perygeum 2016-11-14, apogeum 2019-09-13,
chwila regresji 2026-12-10) z granicami fizycznymi; drugi test przegląda rok 2026 co 6 h.

## 3. Per-suite counters

| Suite | Value |
|---|---|
| `security_guard` (incl. `chrono_replacement_*`, `f20r4_*`, `p1_f21_*`, F-18/eQSL/F-06 rules, ADR-72 release guards, D-36 crash/symbol guards, `v1.5.0` gate `#0` hygiene guards, `v1.5.0` gate `#1` D-10 health-proof compatibility guard, `v1.5.0` gate `#3` `DbHandle` queue limits and read-only pool, `v1.5.0` gate `#4` Migration 12 pragmas/FTS suspension/free space, `v1.5.0` #10 10B.1d source order guards, unique ADR ids and the audit exception table, `v1.6.0` #0 pinned `v1.5.0` tag and trunk-based release triggers, `v1.6.0` #4 4B the Club Log code never asks to clear a log, `v1.6.0` #5 5A the operator confirmation has one caller and "STOP TX" cannot turn PTT on, 5B every HTTP answer is read with a size limit, `v1.6.0` the `zbus 5` audit exception ends with `zbus 5`, 7A documents describe PTT from the window as it is, 7B documents promise only what the code does, no working notes in tracked files) | 245 / 245 |
| `architecture_guard` (`.lock()` ratchet GUI 29 / `log_db` 5, log writer reachable in `src/gui/**` only from `app_backup.rs` incl. aliases (`v1.5.0` #10 10B.1b, audit C-07), D-29 module boundaries with an empty exception list, `DbHandle` owns the log in api/sync/ingest, no `get_all_qsos_for_journal` in `src/gui/**` (empty `FULL_LOG_EXCEPTIONS`, `v1.5.0` #10), no full journal read in `src/core/ingest/**` (`v1.5.0` #6), D-35 no-new-C, mouse wheel read only in `src/gui/wheel.rs` (`v1.5.0` #10 10B.1d), no SOTA service address (`v1.6.0` #2 2A), every network address is in the list of data sources or on the exception list with a reason, views of online data do not read or parse (`v1.6.0` #3 3A)) | 36 / 36 |
| `cat_rigctld_stop_order` (`v1.5.0` #10 10B.1d: PTT OFF reaches a model `rigctld` before it is stopped, on disconnect and on restart) | 2 / 2 |
| `qso_unknown_frequency` / `entry_autofill_callsign_change` / `journal_station_data` (`v1.5.0` #10 10B.1d, 10B.1e) | 6 / 6, 5 / 5, 6 / 6 |
| `p1_f20_upload_selection` | 29 / 29 |
| `p1_f20r_recovery` / `p1_f20r_sent_dates` / `p1_f20r_credential_safety` | 31 / 31, 21 / 21, 14 / 14 |
| library unit tests (`--lib`) | 5020 executed / 5020 passed (+1 manual `#[ignore]` symbolizer helper; 5021 registered; `v1.6.0` #7 7C fixes after the second audit; `v1.6.0` #7 7B log data, awards and contests, services, Multi-Op, REST, network data, updater, plugins, windows, recordings and photos: +211; `v1.6.0` #7 7A confirmed PTT, state read from the radio, stopping the whole station, proxy, rotator and CAT settings: +56; `v1.6.0` #6 6.1 names of languages, own callsign, address labels and the first log: +13; `v1.6.0` #6 ten interface languages: +22 (language list and codes, system language at the first start, wizard, plugin texts, translation report, texts not cut off in ten languages); `v1.6.0` #5 5B.1 a different own callsign found at the start is a question: +30; `v1.6.0` #5 5B own callsign in every QSO, journal window, log check and repair, Kenwood LAN login, migration window and small faults: +113; `v1.6.0` #5 5A stopping a transmission, TX state window, proxy and diagnostics: +29; `v1.6.0` #2 2C entry form, references and manual time: +42; `v1.6.0` #4 4B.1 corrections and bans during an upload: +12; `v1.6.0` #4 4B upload queue, confirmation downloads, online services and the services panel: +127; `v1.6.0` #3 3B azimuthal map, map of the receivers that hear the station, comparison of antennas and power, "Where to call now?": +71; `v1.6.0` #3 3A.1 repeater and satellite contacts are not reported to PSK Reporter: +8; `v1.6.0` #3 3A space weather from NOAA SWPC, WWFF spots and agendas, PSK Reporter reception and reports, `.ics` calendar and the list of data sources: +147; `v1.6.0` #2 2B.1 the copy of a large deletion survives a refused undo, an error and a change of the log: +9; `v1.6.0` #2 2B safe edits, undo from the change history, log table without a mouse, shortcut editor, command palette and layout profiles with the radio, keyer and plugins: +111; `v1.6.0` #2 2A commands in the callsign field, Call History, cut numbers, worked panel and suggestions: +121; `v1.6.0` #1 1D.1 one name of a mode, split limits, mobile stations in contests, unique rule numbers: +27; `v1.6.0` #1 1D spot alert rules, LoTW users and the alert window: +53; `v1.6.0` #1 1C.3 contest multipliers, duplicates and status colours: +53; `v1.6.0` #1 1C.2a one tuning path for every spot view: +5; `v1.6.0` #1 1C.2 band map: +21; `v1.6.0` #1 (1C.2): +17 tests (confirmation rule, switched-off marks, counted bands, why-needed text, legend, status filter); `v1.6.0` #1 (1C.1a): +10 tests (incremental needed counters equal a full read after seeded random inserts, edits, deletes, restores, imports and QSL matches, also with full reads in flight; duplicate station, DXCC 0 to an entity and back, journal switch during a read, `seq` gap and mismatch, `JournalReset`, full buffer, cancelled read, the read waits for the table at startup, marks in the next frame, late change after a file swap; two tests of the removed index-based station set dropped); `v1.6.0` #1 (1C.1a): +2 tests (a spot with an unknown band is assessed by entity and mode only, in the assessment and in the badge); `v1.6.0` #1 (1C.1): +26 tests (ADIF import and LAN Sync store `V`, `v` and `y` as `Y` and keep `N`, `R` and `I`, export and import keep the confirmation, a stored `V` stays as it is; DXCC 0 is no entity for the awards engine, the slot, year and marathon reads and a spot badge; spot assessment: table of statuses and reasons, confirmation policy as a parameter, mode classes, missing data is never new, letter case, cancellation, counters summed over years, differential test against the awards engine; GUI: standard badge before the journal is loaded, after a journal switch, a failed read and a file swap, badges follow a save, an edit, an import and a deletion, nothing is read after the shutdown; plugin badge ids, symbols and colours); `v1.6.0` #1 (1B.1): +9 tests (an RBN or WSJT-X report keeps the comment, spotter and split hint of a human in both orders and when late, the protection ends with the deduplication window counted from the last human report, the newest human comment wins, an empty human comment does not block the skimmer, a human spot refreshed by RBN survives an overflow of the RBN cap; AR Cluster gets no command on switching on, off and reconnecting and the operator is told once per connection in 7 languages, no switch-off command after changing the style to AR Cluster; a click on such a spot still sets split); `v1.6.0` #1 (1B): +32 tests (RBN skimmer lines of CC Cluster, AR Cluster and DX Spider from synthetic fixtures, damaged lines with unknown fields or no spot, the `-#` suffix as the RBN source, best SNR and freshest speed on merging, 5 and 60 skimmers counted once each, a human report merged with RBN, the RBN cap, distance to the best skimmer only with a locator and a known prefix, spot format unchanged; cluster node software recognised from greeting fixtures, commands per software, unknown or conflicting greeting sends nothing and asks once, a command per connection and per change, single Telnet lines; GUI: off by default also for old settings, nothing sent while off, the switch through a channel double, removal of pure RBN entries only, reconnection, settings named for AccessKit in 7 languages, tooltip of an RBN row); `v1.6.0` #1 (1A.1): +7 tests (WSJT-X / JTDX CQ decodes stay out of the cluster by default, old settings without the field load with the switch off, switching on feeds the spot list and switching off removes only the pure WSJT-X entries with a new list version, the switch named for AccessKit in 7 languages and toggled by a click; spot aggregator: repeated polls of one activation are one report and a new spotter or source is counted, bounded and deterministic reporter state, removing a source keeps merged entries and moves the version); `v1.6.0` #1 (1A): +18 tests (spot aggregator: one entry for Telnet + POTA + SOTA + WSJT-X reports of a station with every source and the POTA program kept, fresher report wins, separate bands / frequencies / calls, a late report after the window, hard and per-source caps with the oldest dropped first, age expiry and list version, invalid frequencies, ANSI and control characters, a long mixed stream; Telnet `INFINITY` / `NaN` / out-of-range frequency and coloured lines; GUI: every source into one deduplicated list incl. WSJT-X CQ decodes, plugin spots validated and capped, list version / band map index / cluster table in step; FlexRadio without a slice reports no frequency; a reading without frequency keeps only the operator frequency; clicked spot and manual VFO frequency kept with a configured CAT radio that never answers); `v1.6.0` (PR #20): +4 tests (CAT Settings: Connect enables and registers the edited rig, Save keeps disabled rigs disabled and stops CAT without an enabled rig, no empty `CatRuntime` start); `v1.5.0` #10 (10B.1j): +12 tests (FlexRadio: cancelled `xmit 1` / `xmit 0` leaves no fresh RX, failure path with the emergency `xmit 0` within the 1500 ms hub deadline, rejected `xmit 0` is not a release, drop releases like disconnect; confirmed TX request in flight with a refreshed snapshot; contest Enter behind a modal; canonical photo addresses without control characters; dropped recording stops the recorder and removes the file, parallel playback and parallel starts leave no extra process, exit stops recording and playback; PowerShell rollback failures reported with code 21 and always unlocked); `v1.5.0` #10 (10B.1i): +4 tests (cluster spot table fills a 600/800 px panel with the filter sidebar closed and open, cluster window keeps its saved size, band map labels of 20 spots on one frequency stay inside and are clipped to the plot with a `+N` marker in single, multi-pane and detached layouts, label stacking with the lane limit); `v1.5.0` #10 (10B.1h): +31 tests (LAN Sync stop during a handshake and on a closed stop channel, host proof and connect timeouts, version 1.4.1 host, silent connections and the per-address limit, catch-up back-pressure, accumulator reset and identity limit, catch-up errors ending the session; bounded HTTP reads, plugin download paths, nested array bombs and oversized scripts; undo copy before bulk delete, restore and confirmation texts, Escape on the crash reports window, voice keyer slot removal during recording, eQSL counts, health proof written just before exit, PowerShell literals and copy rollback, REST API join errors / export bounds and `qso_extra` / active rig state, Telnet lines, upload queue saved before upload, LoTW `Debug`, Cloudlog cleartext hosts); `v1.5.0` #10 (10B.1g): +50 tests (session marker retries and release result, addresses followed by words and DNS root dot in the CAT report, Cabrillo contest name, wheel modifiers / covered control; PTT OFF and disconnect after a timeout or a lost socket in every CAT backend, fresh PTT readings only from the radio, TX watchdog disarmed by a verified RX, one FLRig PTT OFF retry; focus loss during a pending PTT request, single voice keyer task, palette PTT commands, shortcuts behind modals, photo addresses, private WAV file finished by SIGINT, VFO range, CW terminal gate, page-name focus); `v1.5.0` #10 (10B.1f): +3 tests (PTT OFF and disconnect after an interrupted `rigctld` exchange: no socket reset, bounded draining); `v1.5.0` #10 (10B.1e): +8 tests (stored QSO frequency from every source and without CAT, interrupted FLRig exchanges with the CAT frame log); `v1.5.0` #10 (10B.1d): +22 tests (REST API request checks, interrupted `rigctld` exchanges, mouse wheel gestures on VFO digits and the world map); `v1.5.0` #10 (10B.1b): +20 tests of the audit findings B (one index entry per `id` in a delta and the last change wins, `JournalReset` during an awards rebuild, sync effects without a full rebuild and downloads refused while the handle is suspended, failed statistics / award views / index load with a retry, sponsor of the clicked award row, delta callsigns in SCP, bulk delete without the synchronous path and with `qso_extra` in undo, pane `id` overflow, clear-filter button, lazy toast announcements, spot list version, Marathon year 0) and of the frame optimizations (default-order fast path = full sort, only visible cluster rows drawn with stable columns, saved record served from the page cache); #10 (10B.1a): +25 regression tests of the audit findings A/C (D-10 failed swap + failed reopen → `ReopenFailed`, stale plan aborted under the suspended handle, distinct ADIF names for colliding journal names, `qso_extra`-only edits counted as changes; `qso_history` pruned on close within `DB_SHUTDOWN_TIMEOUT`, panicking delta sink keeps `db-writer`, reader spawn failure leaves the pool closed, stale reader exits after an aborted swap, `with_origin` restored after a panic; session-marker lock retried on an unlinked inode; racing duplicate skipped in `import_batch`; fallback `Test-HealthProof` schema gate; free-space checks follow a symlink and the copy volume, `f_frsize = 0`; KNS `##ID` in errors and after `##ID0;`, glued / `::`-terminated / mapped `:port` addresses, DNS names case-insensitive + remembered across config changes + `scheme://host` / `fqdn:port`, whole Flex RX lines; FTS5 control characters / length cap, REST API 400 limits and generic 500 body; Cabrillo control characters, WPX serial 0 / non-numeric, strict `CATEGORY-TRANSMITTER`); `v1.5.0` #10 (10B.1): −8 tests of the removed legacy table buffer and `SPLOG_LOG_VIEW` switch, view-cache tests moved onto the `LogIndex` `ViewKey`; incl. 21 #9 (9B.1) CAT diagnostics tests (frame log: zero renders and no new generation while disabled, 4000-entry ring with 256 B truncation `…(+N B)` and dropped counter, buffer survives a service restart per `RigId`, hex / escaped ASCII / UTF-16 / `[binary N B]` rendering, KNS `##ID` login never kept (any case, UTF-16 too), redacted `ERR` and actor counters; capture on every transport family with in-memory doubles — Icom CI-V hex over `duplex`, Kenwood LAN UTF-16 session with `##ID[REDACTED];`, Hamlib lines, FLRig XML bodies without HTTP headers, TCI text + binary length, Flex handshake/command lines, `RigService` attaches the tap and records lifecycle events; report: O8 host policy incl. `::ffff:` mapped addresses, IP redaction in text, D-18 redaction (secrets, `Authorization`, home/user paths incl. PTY in `$HOME`, `grid=`/`grid:`, `lat`/`lon`/QTH), full report with identity/sessions/frames, file name; GUI: non-modal named window with a polite recording status, preview = saved file byte for byte with the view filter not cutting the export, 4 Hz refresh limit), 11 #8 (8B.2) AccessKit tests (logbook table rows named with the QSO callsign only while AccessKit is active, pagination unchanged; edit-QSO dialog and column settings; VFO panel and program bars incl. icon-only toolbar; contest window incl. expanded Cabrillo categories and the custom contest editor; contest `Tab` from call straight to exchange with SCP hints; CW terminal incl. expanded options and a named stop at every `Tab` up to the send field; D-02 standalone warning and indicator as assertive live regions; band panorama controls + canvas summary, all award tabs, every CAT backend form; storage modals; label colon trimming; lazy names built only with AccessKit), 10 #8 (8B.1) AccessKit tests (headless tree checker incl. the negative case — unnamed field, icon-only button and empty-label checkbox are detected; QSO form fields, band/mode and icon buttons named in PL and EN; MiniHud window and operating bar named; clean MiniHud `Tab` order with a name at every stop; QSO form `Tab` order unchanged with AccessKit on; DUPE and toasts as `Polite`/`Assertive` live regions with the severity as text; helpers build nothing without an active adapter), 8 #7 (7B.2) tests (advanced filter FTS5 = LIKE oracle on ASCII incl. FTS/LIKE syntax characters, 3-character threshold counted in Unicode characters, SQL offset and keyset pages covering the result exactly once with the `chrono_utc IS NULL` tail and LIMIT + 1 lookahead, keyset across inserts/deletes, REST API v1 cursor walk + `X-Next-Cursor`, 400 for bad cursors and cursor + offset, 503 for a suspended handle, filter export through `DbHandle`), 7 multi-band panorama tests (pane add/remove and hard limit, config normalization and old files as one Auto pane, band resolution/zoom/markers, per-band spot index rebuilt only on list changes, GUI render of Auto + pinned panes with VFO/split markers only on the matching band, tuning from a pinned pane keeps its band, config round trip), 6 #7 (7B.1) tests (Cabrillo transmitter column `t` per WWROF category matrix, dynamic exchange columns byte-identical up to 6 characters, token round-trip + ADIF `tx_id`, WPX serials per transmitter in Multi-Two, session `tx_id` stamping, GUI M/2 session), 6 #6c tests (keyed `LogIndex` deltas vs the full-scan oracle and a rebuild, cross-block move + fallback, Rust vs SQL `chrono_utc` edge cases, statistics debounce, own GUI mutation applied exactly once, `DbHandle::wait_quiescent`), 3 `core::database::handle` #6b regressions (writer mutex free when `write*`/`read*` return, deltas published after unlocking and before returning, committed delta kept after a panic), 7 `core::awards::views_tests` (6B.2 views vs hand-counted values and the full-record oracle, lazy details vs oracle, `IN ≤ 200` pages), 2 deterministic lunar tests, 9 `core::awards::delta_tests` (deltas = full rebuild, legacy-engine oracle — 50k opt-in with `SPLOG_RUN_AWARDS_ORACLE=1`, rebuild race/overflow, `qso_history` atomicity and retention); incl. the opt-in Migration 12 measurement fixture, skipped without `SPLOG_RUN_M12_MIGRATION_PERF=1`) |
| `perf_v150_cat_latency` (`v1.5.0` gate `#9` 9B.2: always-on deterministic order tests — PTT OFF reaches the radio exactly once and before waiting commands (since `v1.6.0` #5 5A), CW Abort preempts queued text and clears the queue; opt-in `SPLOG_RUN_CAT_LATENCY=1` release benchmark with idle L1/L2 p99 budgets 5 ms CAT / 10 ms PTT OFF and, since 5A, 25 ms for PTT OFF during a reading (F-a) and with a busy hub (F-b); report-only L0, other commands in F-a and CW Abort) | 3 / 3 |
| `cat_v160_tx_stop` / `cat_v160_off_interrupts` / `cat_v160_icom_replies` / `cat_v160_tx_watchdog` / `cat_v160_secrets` (`v1.6.0` #5 5A: PTT OFF on its own path, interrupted readings and the table of eight backends, Icom CI-V answers, transmit time limit, Kenwood LAN login; 5A.1 FlexRadio state from before `xmit 1` and the port released after a timed-out connection: +8) | 11 / 11, 27 / 27, 11 / 11, 9 / 9, 1 / 1 |
| `cat_v160_kns_log` (`v1.6.0` #5 5B: the Kenwood LAN login from the settings is not in the log of the program) | 1 / 1 |
| `cat_v160_failed_on` / `cat_v160_cw_tx` / `cat_v160_radio_state` / `cat_v160_vfo_b` / `cat_v160_flex` (`v1.6.0` #7 7A: an unconfirmed `PTT ON` ends with `PTT OFF`; CW follows the rules of PTT, incl. 10 000 random interleavings on two radios; 7A.1: a local CW keyer keeps its own lease: +5; the state comes from the radio; VFO A, VFO B and split on fourteen simulated radios; FlexRadio split, unreadable lines and model) | 7 / 7, 21 / 21, 12 / 12, 8 / 8, 9 / 9 |
| `cat_v160_split_state` (`v1.6.0` #7 7C: an unknown VFO stays unknown, split is checked and taken back after a refusal) | 16 / 16 |
| `log_index_differential` (`v1.5.0` gate `#5` 5B.1: legacy `Vec` view vs `LogIndex`; oracle in `tests/support/log_view_oracle.rs` since `#10` 10B.1; 50k/200k and memory opt-in with `SPLOG_RUN_LOG_INDEX_DIFF=1`) | 3 / 3 |
| `p1_f21_cabrillo_export` | 9 / 9 |
| `p1_f19_award_references` | 51 / 51 |
| `p1_f16_logbook_pagination` | 55 / 55 |
| pagination model (`gui::pagination`, lib) | 23 / 23 |
| logbook pagination state (`gui::state::log_view`, lib) | 4 / 4 |
| `p1_f17_ptt_gating` | 32 / 32 |
| `cat_f14_fail_safe` | 21 / 21 |
| `cat_f15_independent_evidence` | 9 / 9 |
| `protocol_conformance` | 23 / 23 |
| `cat_018_kenwood_conformance` | 22 / 22 |
| `cat_019_flrig_conformance` | 23 / 23 |
| `linux_flatpak_packaging_test` | 31 / 31 |
| `linux_xdg_data_preservation_test` | 7 / 7 |
| `process_environment_isolation_test` | 12 / 12 |
| `linux_deb_packaging_test` | 19 / 19 |
| `linux_rpm_packaging_test` | 19 / 19 |
| `linux_archive_security_test` | 13 / 13 |
| `linux_appimage_packaging_test` | 14 / 14 |
| `linux_portable_tar_gz_test` | 7 / 7 |
| `linux_multi_distribution_compatibility_test` | 5 / 5 |
| `splogbook-updater` unit tests | 7 / 7 |
| `updater_safety` (`v1.6.0` #7 7B: an interrupted update leaves one complete version; 7C: a start of the program leaves an update in progress alone) | 8 / 8 |
| `windows_helper_test` | 39 / 39 (unfiltered on Fedora Linux and in CI) |
| `portable_update_archive_e2e` (S17d, F-09; the real-archive test is opt-in and reports NOT REQUESTED locally) | 24 / 24 |
| `windows_inno_setup_test` | 18 / 18 |
| `windows_msi_test` | 23 / 23 |
| `inno_user_data_safety_test` | 8 / 8 |
| `msi_user_data_safety_test` | 6 / 6 |
| `cat_native_6a` / `cat_native_6b` / `cat_native_7` | 167 / 99 / 307 registered (297 executed + 10 `#[ignore]` HIL) |
| `i18n_guard` | 35 / 35 |
| `theme_guard` | 3 / 3 |
| `version_order_test` (D-01) | 10 / 10 |
| `perf_v141_baseline` (contract tests; benchmark is opt-in) | 5 / 5 |
| `scale_v140_data_layer` / `scp_correction_perf` | 1 / 1, 1 / 1 |

## 4. Static checks

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | EXIT 0 |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | EXIT 0 |
| `cargo doc --workspace --no-deps` | EXIT 0 (22 pre-existing rustdoc warnings, none new) |
| `cargo tree -d` | 47 duplicate dependency versions (no `jiff` entry; `chrono` absent) |
| `git diff --check` | EXIT 0 |

## 5. Dependency audit

| Metric | Value |
|---|---|
| `cargo audit` | **EXIT 0 — no known vulnerability** |
| Advisory database size at measurement | 1722 advisories (fetched live 2027-01-01 on Fedora Linux, `v1.6.0` gate `#7`, order `7B`) |
| Packages scanned | 681 crate dependencies (680 crates.io + `splogbook`) |
| Command | `cargo audit --deny warnings --no-yanked --ignore …` (the explicit baseline in `.github/workflows/ci.yml`) |
| Approved ignores | 5 (`RUSTSEC-2024-0436`, `RUSTSEC-2025-0141`, `RUSTSEC-2026-0370`, `RUSTSEC-2026-0371`, `RUSTSEC-2026-0372` for `unmaintained` transitive crates; all recorded in `docs/SECURITY_PROCESS.md`) |
| New `--ignore` entries in this measurement | none |
| Offline re-check | `cargo audit --no-fetch …` reuses the cached advisory database and is useful when the environment forbids writing the advisory-db lock file; CI always fetches |

Resolved advisories (do not reintroduce):

| Advisory | Crate | Resolution |
|---|---|---|
| `RUSTSEC-2026-0459` (CVE-2026-119375) | `libsqlite3-sys` | `rusqlite 0.41.1`, `libsqlite3-sys 0.39.1`, bundled SQLite 3.54.1 |
| `RUSTSEC-2026-0486` | `rustix` | `rustix 1.1.6` |
| `RUSTSEC-2026-0523`, `RUSTSEC-2026-0524` | `quinn-proto` | `quinn-proto 0.11.19` |
| `RUSTSEC-2026-0538` | `quinn-udp` | `quinn-udp 0.5.16` |
| `RUSTSEC-2026-0724`, `RUSTSEC-2026-0740`, `RUSTSEC-2026-0752` | `zbus` | `zbus 5.19.3`, `zbus_macros 5.19.3` |
| `RUSTSEC-2026-0741` | `zvariant` | `zvariant 5.15.2`, `zvariant_utils 4.2.1` |
| `RUSTSEC-2026-0543` | `chrono` | `chrono` removed; time handling on `jiff 1.0.1` (see §16) |

If a new advisory appears, the procedure in
[`SECURITY_PROCESS.md`](SECURITY_PROCESS.md) §2 applies: stop, record the ID, and fix it only
in a dedicated dependency-security change.

## 6. Environment-determinism verification (2026-11-14)

Process-environment isolation was audited and repaired after CI run `43571747469` attempt 1
failed on `tests/linux_xdg_data_preservation_test.rs:47` (see
[`KNOWN_ISSUES.md`](KNOWN_ISSUES.md) §5). The measurement below is a real local run of the
final tree.

| Item | Value |
|---|---|
| Shared test guard | `tests/support/process_env.rs` (one process-wide `Mutex`, RAII, poison recovery, nested-guard rejection) |
| Tests migrated to the guard | `tests/linux_xdg_data_preservation_test.rs` (7 tests, including 2 moved from `src/core/xdg.rs`) |
| Helper contract + negative tests | `process_environment_isolation_test` — 12 / 12 |
| Security guard for the rule | `qa_process_environment_mutation_is_serialized_and_guarded` (part of `security_guard` 127 / 127) |
| Iterations of the XDG failure test (both `test_xdg_relative_paths_are_rejected_and_fallback_to_home` and `test_xdg_base_directory_resolution_enforces_absolute_paths`) | 100 + 100 — all passed |
| Iterations of the whole `linux_xdg_data_preservation_test` binary (default parallelism) | 50 — all passed |
| Iterations of the helper suite | 100 — all passed |
| Iterations of the mixed HOME/XDG set (both binaries, concurrent) | 100 — all passed |
| Iterations with `RUST_TEST_THREADS` = 1 / 2 / 8 | 20 + 20 + 20 per binary — all passed |
| Iterations with varied `HOME` / `XDG_*` (absolute, relative, empty, missing) | 5 variants × 20 — all passed |
| Liczba iteracji stresowych | 670 — 0 failures |
| Full workspace runs on the final tree | 3 consecutive runs, all EXIT 0 |
| New dependencies for test serialization | none (`Cargo.toml`/`Cargo.lock` unchanged) |
| `--test-threads=1`, `#[ignore]`, filtering, retry, sleep as synchronization | none |

The only test code that still mutates process environment outside the shared guard is the
already serialized HIL block in `tests/cat_native_7.rs`: it uses its own `tokio::sync::Mutex`
for the disjoint `SPLOG_HIL_*` namespace in a separate test process. `security_guard` pins and
documents that exception.

## 7. Non-counters that must stay true

| Invariant | Value |
|---|---|
| `Cargo.toml` / `Cargo.lock` | unchanged by documentation, cleanup or test-determinism work |
| Test environment isolation | all `HOME`/`XDG_*` mutations go through `tests/support/process_env.rs` |
| Pinned CI toolchain | `1.99.0` |
| Package version | `1.5.0` |
| Public stable | `1.5.0` (tag `v1.5.0`; previous stable `1.4.1`, `1.4.0` and `1.3.0`, immutable `v1.2.0`) |
| Hardware-in-the-loop tests executed | 0 |
| PTT / RF operations | 0 / 0 |
| Flatpak (`M3-J`) | delivered and verified in CI: pinned `org.freedesktop` 26.08 runtime/SDK, exact minimal sandbox, offline locked Cargo build from 680 pinned crates, 48 negative fixtures, full lifecycle and payload-reproducible builds (see `installer/linux/flatpak/README.md`) |

## 8. P0-F14 software verification (2026-11-15)

Measured on the P0-F14 tree with the canonical command from section 1 (local -j 1, one host
filter as documented above).

| Item | Value |
|---|---|
| Registered / executed / passed | 2845 / 2834 / 2834 |
| Failed | 0 |
| Ignored (all hardware-in-the-loop) | 10 |
| Filtered locally | 1 (windows_helper_test::powershell_real_execution_full_cycle_success) |
| Test binaries | 26 |
| New F-14 suite | cat_f14_fail_safe 28 / 28 |
| Protocol conformance suite | protocol_conformance 11 / 11 |
| Security guard (incl. 5 p0_f14_* rules) | 133 / 133 |
| F-14 reproduction before the fix | reproduced: assertion failed: min <= max after PTT ON |
| F-14 after the fix | controlled Result::Err, zero PTT ON, zero panic |
| SOFTWARE_ONLY_VERIFICATION | true |
| HARDWARE_CONNECTED / REAL_TRANSCEIVER_CONNECTED | false / false |
| REAL_PTT_EXECUTED / RF_TRANSMISSION_EXECUTED | false / false |
| HIL_EXECUTED | false (10 #[ignore = "hardware-in-the-loop"] unchanged) |
| TEST_DOUBLE_PRODUCTION_EXCLUSION_VERIFIED | true (release binary scanned: no test-double symbols) |
| Cargo.toml / Cargo.lock | unchanged |

The P0-F14 tests drive the real production HilHardwareSession against test-only protocol
doubles in tests/support/protocol_double.rs; they never open a port, a device or a real
rigctld, never key a transmitter and never emit RF.

## 9. CAT-018 / CAT-019 protocol conformance (2026-11-15)

Measured on the CAT-018 / CAT-019 protocol conformance tree (`ADR-75`–`ADR-80`) with the canonical command from section 1.
Software-only verification: no transceiver, serial port, real FLRig, PTT or RF was used.

| Item | Value |
|---|---|
| Registered / executed / passed | 2894 / 2883 / 2883 |
| Failed | 0 |
| Ignored (all hardware-in-the-loop) | 10 |
| Filtered locally | 1 (`windows_helper_test::powershell_real_execution_full_cycle_success`) |
| Test binaries | 28 |
| Kenwood conformance suite | `cat_018_kenwood_conformance` 22 / 22 |
| FLRig conformance suite | `cat_019_flrig_conformance` 19 / 19 |
| Protocol conformance suite | `protocol_conformance` 11 / 11 |
| Security guard (incl. 6 `cat018_*`/`cat019_*` rules) | 139 / 139 |
| F-14 fail-safe suite (unchanged) | `cat_f14_fail_safe` 28 / 28 |
| CAT-018 reproduction before the fix | `TX0;` parsed as RX, disconnect fail-safe skipped, `IF;` sent to TS-890S — 3 tests failed |
| CAT-019 reproduction before the fix | `<boolean>1</boolean>` on the wire, nil response rejected, `<int>0</int>` treated as success — 4 tests failed |
| Kenwood PTT stress | 1000 ON + 1000 OFF per profile (4 profiles), 500 rejections + 500 timeouts + 500 transport losses per profile |
| FLRig PTT stress | 1000 ON + 1000 OFF, 1000 faults, 1000 malformed responses, 1000 HTTP 500, 5 HTTP statuses × 200, 1000 client timeouts + 1000 peer disconnects |
| `Cargo.toml` / `Cargo.lock` | unchanged |
| `SOFTWARE_ONLY_VERIFICATION` | true |
| `HARDWARE_CONNECTED` / `REAL_TRANSCEIVER_CONNECTED` | false / false |
| `REAL_PTT_EXECUTED` / `RF_TRANSMISSION_EXECUTED` / `HIL_EXECUTED` | false / false / false |
| `PROTOCOL_CONFORMANCE_SOFTWARE_VERIFIED` | true |
| `HARDWARE_BEHAVIOUR_NOT_VERIFIED` | true |
| `TEST_DOUBLE_PRODUCTION_EXCLUSION_VERIFIED` | true (release binary scanned: no test-double symbols) |

The new suites drive the real production codecs/clients through test-only doubles
(`tests/support/kenwood_wire.rs` in-memory `tokio::io::duplex`, `tests/support/flrig_wire.rs`
loopback `127.0.0.1:0` XML-RPC daemon). They never open a serial port, never connect to a real
FLRig, never key a transmitter and never emit RF.

## 10. P1-F15 HIL readiness independent-evidence remediation (2026-11-15)

Measured on the F-15 HIL readiness tree (`ADR-81`–`ADR-87`) with the canonical command from section 1 and
`cargo test --workspace --all-targets -j 1 -- --list` for the registered count. Software-only
verification: no transceiver, serial port, dummy load, real PTT or RF was used, and no evidence
provider exists in the production code.

| Item | Value |
|---|---|
| Registered / executed / passed | 2961 / 2950 / 2950 |
| Failed | 0 |
| Ignored (all hardware-in-the-loop) | 10 |
| Filtered locally | 1 (`windows_helper_test::powershell_real_execution_full_cycle_success`) |
| Test binaries | 29 |
| New F-15 integration suite | `cat_f15_independent_evidence` 9 / 9 |
| F-14 fail-safe suite (fail-closed contract) | `cat_f14_fail_safe` 21 / 21 |
| F-14/F-15 mechanical, stress and canonical-matrix tests under `cfg(test)` | 59 / 59 (`cargo test --lib hil::`) |
| Native CAT offline suite | `cat_native_7` 297 executed + 10 `#[ignore]` |
| Security guard (incl. 7 `p1_f15_*` rules and 15 `p1_f17_*` rules) | 161 / 161 |
| Deserialisation matrix | 24 mandatory cases (empty, missing, false, true-without-evidence, null, wrong types, duplicate, unknown, alias/case, empty/partial object, legacy schema, future schema, malformed JSON, missing nested objects, partial attestations, `serde(default)`, `Default::default()`, custom defaults, migration) |
| Self-certification reproduction before the fix | manifest with default-true booleans produced `overall_status = Passed` and reachable PTT |
| Self-certification after the fix | every self-certified case → controlled denial, `PTT_ON_COUNT = 0` |
| Evidence matrix (test scope only) | valid, missing, malformed, expired, not-yet-valid, wrong scope/digest/test/rig/session/attempt, replay, unsupported schema/issuer, provider error/timeout/cancellation |
| Combinatorial matrix | 48 deterministic combinations, every one denied |
| Stress | 2000 missing-evidence PTT attempts, 2000 missing fields, 2000 self-certification, 2000 all-booleans-true, 2000 missing evidence, 1000 malformed/expired/wrong-scope/wrong-digest/replay/provider-timeout/provider-error/cancellation/migration, 500 test-only-provider issuances, 1000 malformed manifests; deterministic, no sleep |
| `SOFTWARE_ONLY_VERIFICATION` | true |
| `PRODUCTION_HIL_DEFAULT_DENIED` | true |
| `HARDWARE_READINESS_NOT_VERIFIED` | true |
| `HARDWARE_CONNECTED` / `REAL_TRANSCEIVER_CONNECTED` | false / false |
| `REAL_PTT_EXECUTED` / `RF_TRANSMISSION_EXECUTED` / `HIL_EXECUTED` | false / false / false |
| `HIL_TESTS_REMAIN_IGNORED` | true (10 `#[ignore = "hardware-in-the-loop"]`) |
| `TEST_EVIDENCE_PROVIDER_TEST_SCOPE_ONLY` | true (`#[cfg(test)]` only) |
| `TEST_EVIDENCE_PROVIDER_COMPILED_IN_PRODUCTION` | false |
| `Cargo.toml` / `Cargo.lock` | unchanged |
| `F-14` / `CAT-018` / `CAT-019` | remain CLOSED |
| `F-17` / `NATIVE-7B` | OPEN (at this measurement) / NOT_STARTED |

The F-15 suites drive the **production** authorization chain. Without an independent evidence
document every entry point (controlled PTT, TX guard, explicit arbiter, verification APIs) is a
controlled denial with `SetPtt(true)` count 0; the mechanical F-14 invariants are additionally
verified in `src/cat/hil/session.rs` under `#[cfg(test)]`, where a test-scope evidence document is
available. The ten hardware-in-the-loop tests stay ignored and are never run by CI.

## 11. P1-F17 safe PTT interaction (2026-11-16)

Measured on the F-17 PTT interaction tree (`ADR-88`–`ADR-96`) with the canonical command from section 1 (`-j 1`,
`--skip powershell_real_execution_full_cycle_success`). Software-only verification: no
transceiver, CAT transport, PTT line or RF was used.

| Item | Value |
|---|---|
| `p1_f17_ptt_gating` | 30 / 30 |
| `security_guard` (incl. 15 `p1_f17_*` rules) | 161 / 161 |
| Unsafe bare-`F7` contract reproduced before the fix | yes — the production resolver returned `AppAction::TogglePtt` for a bare `F7` press while a text field had focus |
| Unsafe bare-`F7` after the fix | 0 PTT requests (`PTT_REQUEST_COUNT = 0`, `PTT_ON_COUNT = 0`, `BACKEND_CALL_COUNT = 0`) |
| `F17_ROOT_CAUSE_CONFIRMED` | true |
| `F17_SINGLE_KEY_PTT_REMOVED` / `F17_NO_OTHER_SINGLE_KEY_PTT` | true / true |
| `F17_TEXT_FOCUS_BLOCKS_PTT` / `F17_IME_BLOCKS_PTT` | true / true |
| `F17_WINDOW_UNFOCUSED_BLOCKS_PTT` / `F17_MODAL_BLOCKS_PTT` | true / true |
| `F17_REPEAT_BLOCKS_PTT` / `F17_RELEASE_DOES_NOT_TRIGGER_ON` | true / true |
| `F17_EVENT_CONSUMED_ONCE` / `F17_CENTRAL_DISPATCHER_USED` | true / true |
| `F17_GUI_DIRECT_SET_PTT_REMOVED` | true (no `toggle_ptt`, no `RigCommand::SetPtt`, no `SetPtt(true)` in `src/gui`) |
| `F17_F15_AUTHORIZATION_REQUIRED` / `F17_DRY_RUN_BLOCKS_PTT` / `F17_DENIED_BLOCKS_PTT` | true / true / true |
| `F17_GUI_STATE_NOT_OPTIMISTIC` | true (single telemetry-derived write of `cat.ptt_active`) |
| `PTT_ON_COUNT_WITHOUT_AUTHORIZATION` | 0 |
| Deterministic combinatorial matrix | 26 880 combinations, every safety invariant held |
| Stress (deterministic, sleep-free) | 5 000 bare-key, 5 000 text-focus, 5 000 repeat, 5 005 unauthorized, 2 000 focus-loss, 2 000 IME, 2 000 modal, 2 000 multi-event frames, 1 000 cancellation, 1 000 OFF error, 500 test-double port, plus a 1 920-case panic-free sweep |
| Fault injection | port failure on ON and OFF, closed gates, every arbitration state, every authorization outcome — all controlled denials, no panic |
| `TEST_INPUT_PROVIDER_TEST_SCOPE_ONLY` | true (`#[cfg(test)]` and `tests/` only) |
| `TEST_INPUT_PROVIDER_COMPILED_IN_PRODUCTION` | false (release binary scanned: no test-double symbols or strings) |
| `TEST_INPUT_PROVIDER_PRESENT_IN_RELEASE_ARTIFACTS` | false |
| `SOFTWARE_ONLY_VERIFICATION` | true |
| `HARDWARE_PTT_NOT_VERIFIED` | true |
| `HARDWARE_CONNECTED` / `REAL_TRANSCEIVER_CONNECTED` | false / false |
| `REAL_PTT_EXECUTED` / `RF_TRANSMISSION_EXECUTED` / `HIL_EXECUTED` | false / false / false |
| `HIL_TESTS_REMAIN_IGNORED` | true (10 `#[ignore = "hardware-in-the-loop"]`) |
| `Cargo.toml` / `Cargo.lock` | unchanged |
| `F-14` / `CAT-018` / `CAT-019` / `F-15` | remain CLOSED |
| `F-17` | CLOSED (software) |
| `NATIVE-7B` | NOT_STARTED |

The F-17 suites drive the **production** GUI input path
(`egui::Context::run_ui` → `SpLogApp::handle_input_and_shortcuts` → `ShortcutRegistry::resolve` →
`SpLogApp::dispatch_ptt` → `gui::ptt_input::dispatch`) and the production arbitration path is left
unchanged. Without an F-15 authorization decision every PTT ON is a controlled denial with
`SetPtt(true)` count 0; PTT OFF never requires authorization and remains available while the
arbiter confirms local transmission. The recording port double exists only in test scope and is
absent from the release binary. Hardware behaviour remains **NOT_VERIFIED**.
## 12. P1-F16 panic-free logbook pagination (2026-11-16)

Measured on the F-16 logbook pagination tree (`ADR-97`–`ADR-102`) with the canonical command from section 1
(`-j 1`, `--skip powershell_real_execution_full_cycle_success`) and
`cargo test --workspace --all-targets -j 1 -- --list` for the registered count. Software-only
verification: the suite uses an in-memory database and synthetic `TST…` records; no real user
log, callsign, journal, production profile, hardware, PTT or RF was used.

| Item | Value |
|---|---|
| `p1_f16_logbook_pagination` | 55 / 55 |
| Pagination model unit tests (`gui::pagination`, lib) | 23 / 23 |
| Logbook pagination state tests (`gui::state::log_view`, lib) | 6 / 6 |
| `security_guard` (incl. 6 `p1_f16_*` rules) | 167 / 167 |
| Panic reproduced before the fix | 3 / 3 controlled reproductions: `range start index 100 out of range for slice of length 1` and `range start index 50 out of range for slice of length 0` at `src/gui/logbook_table.rs:442`; `attempt to multiply with overflow` at `src/gui/logbook_table.rs:724` |
| Panic after the fix | 0 panic; every window satisfies `start <= end <= total` |
| Deterministic combinatorial matrix | 162 408 model combinations + 1 000 transition combinations, all invariants held |
| Stress (deterministic, sleep-free) | 5 000 stale-page, 5 000 empty-dataset, 5 000 page-size, 3 000 deletion-on-last-page, 3 000 rapid-filter, 3 000 filter+sort, 2 000 journal-switch, 2 000 selection-stabilization, 5 000 arithmetic-boundary iterations and 200 GUI frames |
| Coverage proof | page ranges partition the filtered result: no duplicates, no omitted rows, no overlapping ranges |
| Selection | stable QSO `id` (`AUTOINCREMENT`); deleting a record removes exactly that ID |
| `SOFTWARE_ONLY_VERIFICATION` | true |
| `REAL_USER_DATA_USED` | false |
| `HARDWARE_CONNECTED` / `REAL_TRANSCEIVER_CONNECTED` | false / false |
| `REAL_PTT_EXECUTED` / `RF_TRANSMISSION_EXECUTED` / `HIL_EXECUTED` | false / false / false |
| `HIL_TESTS_REMAIN_IGNORED` | true (10 `#[ignore = "hardware-in-the-loop"]`) |
| `CARGO_TOML_UNCHANGED` / `CARGO_LOCK_UNCHANGED` | true / true |
| `F-14` / `CAT-018` / `CAT-019` / `F-15` / `F-17` | remain CLOSED |
| `F-16` | Resolved (Verified) |
| `NATIVE-7B` | NOT_STARTED |

Logbook pagination is `PANIC_FREE_SOFTWARE_VERIFIED` under the tested synthetic conditions:
stale page normalization, filter transitions, selection stability and the documented
`F-16 = CLOSED` status are verified. This does **not** verify any real user database or any
corrupted production database.

## 13. P1-F19 SOTA/POTA role-aware award references (2026-11-16)

Measured on the F-19 SOTA/POTA reference tree (`ADR-103`–`ADR-112`) with the canonical command from section 1 (`-j 1`,
`--skip powershell_real_execution_full_cycle_success`) and
`cargo test --workspace --all-targets -j 1 -- --list` for the registered count. Software-only
verification: the suites use in-memory databases, synthetic `TST…` callsigns and synthetic award
references only; no real user log, callsign, journal, profile or account was read, and nothing was
uploaded to SOTA or POTA.

| Item | Value |
|---|---|
| TOTAL REGISTERED TESTS | 3243 |
| TOTAL EXECUTED / PASSED TESTS | 3232 / 3232 |
| TOTAL FAILED / IGNORED / FILTERED TESTS | 0 / 10 / 1 |
| `p1_f19_award_references` (integration suite) | 51 / 51 |
| `core::award_refs` unit tests (lib) | 23 / 23 |
| `gui::state::entry` unit tests (lib) | 4 / 4 |
| `security_guard` (incl. 12 `p1_f19_*` rules) | 179 / 179 |
| Inversion reproduced before the fix | yes — the station profile's own summit/park was persisted into `sota_ref`/`pota_ref` and exported as `SOTA_REF`/`POTA_REF` while `MY_SOTA_REF`/`MY_POTA_REF` stayed empty; the official POTA `MY_SIG`/`SIG` representation was dropped on import and never emitted |
| Inversion after the fix | 0 inversion; each side maps to its own field |
| SOTA local → `MY_SOTA_REF` / remote → `SOTA_REF` | VERIFIED |
| POTA local → `MY_SIG`+`MY_SIG_INFO` / remote → `SIG`+`SIG_INFO` | VERIFIED |
| S2S / P2P preserve both sides | VERIFIED / VERIFIED |
| One POTA representation per record | VERIFIED (direct `POTARefList` only for a multi-park side) |
| Conflicting POTA representations | explicit per-record rejection, both values named |
| Consistent POTA representations | merged without loss |
| Round-trip (`export → import → export`) | fixed point, `SOFTWARE_VERIFIED` |
| Deterministic combinatorial matrix | 100 000 combinations, every role invariant held |
| Stress (deterministic, sleep-free) | 5 000 activator / 5 000 chaser / 5 000 S2S / 5 000 POTA activator / 5 000 hunter / 5 000 P2P / 5 000 round-trip / 2 000 conflicts / 3 000 spot-activation / 3 000 malformed / 3 000 missing |
| Fault injection | malformed lengths, truncated record, duplicate and case-variant field names, Unicode and 2 000-character values, partial file without `EOR`, unknown/orphan `SIG`, incomplete pairs — no panic, no side swap, no silent loss |
| Database migration | none required; one column per role already existed |
| Historical records rewritten | none |
| `SOFTWARE_ONLY_VERIFICATION` | true |
| `REAL_USER_DATA_USED` | false |
| `EXTERNAL_SOTA_UPLOAD_EXECUTED` / `EXTERNAL_POTA_UPLOAD_EXECUTED` | false / false |
| `HARDWARE_CONNECTED` / `REAL_TRANSCEIVER_CONNECTED` | false / false |
| `REAL_PTT_EXECUTED` / `RF_TRANSMISSION_EXECUTED` / `HIL_EXECUTED` | false / false / false |
| `HIL_TESTS_REMAIN_IGNORED` | true (10 `#[ignore = "hardware-in-the-loop"]`) |
| `CARGO_TOML_UNCHANGED` / `CARGO_LOCK_UNCHANGED` | true / true |
| `F-14` / `CAT-018` / `CAT-019` / `F-15` / `F-16` / `F-17` | remain CLOSED |
| `F-19` | Resolved (Verified) |
| `NATIVE-7B` | NOT_STARTED |

The mapping is `SOFTWARE_VERIFIED` under the tested synthetic conditions: SOTA local/remote,
POTA local/remote, S2S, P2P, import, export, round-trip, spot perspective, activation perspective
and conflict handling. This does **not** verify any upload to SOTA or POTA, any real user database,
or any historical record written before this change. The contract is documented in
[`ADIF_AWARD_REFERENCES.md`](ADIF_AWARD_REFERENCES.md).
## 14. P1-F20 journal-scoped, lossless LoTW/eQSL upload selection (2026-11-17)

| Property | Value |
|---|---|
| `F-20` | Resolved (Verified) |
| `LoTW selection` | `JOURNAL_SCOPED` |
| `eQSL selection` | `JOURNAL_SCOPED` |
| `Silent truncation` | `REMOVED` |
| `Batching` | `LOSSLESS_SOFTWARE_VERIFIED` |
| `Partial success` | `MODELED` |
| `Real LOTW upload executed` | false — NOT_EXECUTED |
| `Real EQSL upload executed` | false — NOT_EXECUTED |
| `REAL_CREDENTIALS_USED` / `REAL_USER_DATA_USED` | false / false |
| `REAL_TQSL_CERTIFICATE_USED` | false |
| `NETWORK_MUTATION_EXECUTED` | false |
| `TEST_UPLOAD_TRANSPORT_TEST_SCOPE_ONLY` | true |
| `CARGO_TOML_UNCHANGED` / `CARGO_LOCK_UNCHANGED` | true / true |
| `DB_SCHEMA_MIGRATION_REQUIRED` | false |
| `F-14` / `CAT-018` / `CAT-019` / `F-15` / `F-16` / `F-17` / `F-19` | remain CLOSED |
| `F-21` | **Resolved (Verified)** (closed subsequently) |
| `NATIVE-7B` | NOT_STARTED |

Measured counters for F-20 (canonical command of §1, measurement 2026-11-17):
3362 registered / 3351 executed / 3351 passed / 0 failed / 10 ignored (`#[ignore]` HIL) /
1 host-filtered (`windows_helper_test::powershell_real_execution_full_cycle_success`) / 33 binaries.
`security_guard` = 191 / 191 (12 new `p1_f20_*` rules). `cargo audit` = EXIT 0. `cargo tree -d` = 47.
`cargo fmt --check` = EXIT 0. `cargo clippy --all-targets -D warnings` = EXIT 0.

New suite: `tests/p1_f20_upload_selection.rs` (29 tests). New unit tests inside
`src/cloud/upload_plan.rs`, `src/cloud/eqsl.rs`, `src/cloud/lotw.rs` and
`src/gui/online_sync_upload.rs`. `tests/security_guard.rs` gained twelve `p1_f20_*` guards.
The contract is documented in [`UPLOAD_SELECTION.md`](UPLOAD_SELECTION.md).

The verification is software-only. Selection completeness, batching invariants, per-QSO status
scoping, partial/timeout/cancellation handling, credential redaction and production exclusion are
verified programmatically against official documentation and synthetic data. Nothing here verifies
a real service response, a real account, a real certificate or hardware behaviour.

## 15. P1-F20R persistent upload checkpoints, ADIF sent dates and download-credential confinement (2026-11-17)

Measured on the F-20 residual hardening tree with the canonical command of §1 (`-j 1`,
`--skip powershell_real_execution_full_cycle_success`) and
`cargo test --workspace --all-targets -j 1 -- --list` for the registered count. Software-only
verification: in-memory and temporary-directory databases, synthetic `TST…` callsigns, injected
test clocks, a loopback `127.0.0.1:0` HTTP double. No real account, credential, certificate,
upload, download or login was used.

| Item | Value |
|---|---|
| TOTAL REGISTERED TESTS | **3468** |
| TOTAL EXECUTED TESTS | **3457** |
| TOTAL PASSED TESTS | **3457** |
| TOTAL FAILED TESTS | **0** |
| TOTAL IGNORED TESTS | 10 (`#[ignore = "hardware-in-the-loop"]`, unchanged) |
| TOTAL FILTERED TESTS | 1 (`windows_helper_test::powershell_real_execution_full_cycle_success`, host limitation) |
| Test binaries | **36** (was 33) |
| Doc-tests | 0 |
| `p1_f20r_recovery` | **31 / 31** |
| `p1_f20r_sent_dates` | **21 / 21** |
| `p1_f20r_credential_safety` | **13 / 13** |
| `p1_f20_upload_selection` (F-20 regression, unmodified) | **29 / 29** |
| `security_guard` | **203 / 203** (12 unchanged `p1_f20_*` rules + 12 new `p1_f20r_*` rules) |
| `core::database` unit tests (incl. migration 8/9, rollback, interrupted, idempotent) | **127 / 127** |
| `cloud::upload_checkpoint` unit tests | **19 / 19** |
| `SOFTWARE_ONLY_VERIFICATION` | true |
| `REAL_USER_DATA_USED` | false |
| `REAL_CREDENTIALS_USED` | false |
| `REAL_LOTW_UPLOAD_EXECUTED` / `REAL_EQSL_UPLOAD_EXECUTED` | false / false |
| `REAL_LOTW_DOWNLOAD_EXECUTED` / `REAL_EQSL_DOWNLOAD_EXECUTED` | false / false |
| `EXTERNAL_ACCOUNT_LOGIN_EXECUTED` | false |
| `POSTHOC_ACCEPTANCE_QUERY_EXECUTED` | false |
| `NETWORK_MUTATION_EXECUTED` | false |
| `HIL_EXECUTED` | false |
| `HIL_TESTS_REMAIN_IGNORED` | true (10) |
| `HARDWARE_CONNECTED` / `REAL_TRANSCEIVER_CONNECTED` | false / false |
| `REAL_PTT_EXECUTED` / `RF_TRANSMISSION_EXECUTED` | false / false |
| `CARGO_TOML_UNCHANGED` / `CARGO_LOCK_UNCHANGED` | true / true (no dependency change) |
| `DB_SCHEMA_VERSION` | 9 (was 7) |
| `DB_SCHEMA_MIGRATION_REQUIRED` | true — schema 8 (checkpoint tables) and 9 (sent-date columns) |
| `F20R_PERSISTENT_CHECKPOINT_IMPLEMENTED` | true |
| `F20R_PLAN_RECOVERY_VERIFIED` / `F20R_BATCH_RECOVERY_VERIFIED` | true / true |
| `F20R_INFLIGHT_RESTART_IS_UNKNOWN` | true |
| `F20R_UNKNOWN_NOT_AUTO_RETRIED` / `F20R_COMPLETED_NOT_RESENT` | true / true |
| `F20R_STATUS_DATE_ATOMIC` | true |
| `F20R_LOTW_QSLSDATE_IMPLEMENTED` / `F20R_EQSL_QSLSDATE_IMPLEMENTED` | true / true |
| `F20R_LEGACY_DATES_NOT_INVENTED` | true |
| `F20R_DOWNLOAD_PATHS_INVENTORIED` / `F20R_OFFICIAL_AUTH_CONTRACTS_VERIFIED` | true / true |
| `OFFICIAL_ENDPOINT_REQUIRES_QUERY_CREDENTIALS` | true (LoTW `lotwreport.adi`, eQSL `DownloadInBox.cfm`) |
| `QUERY_CREDENTIALS_NOT_LOGGED` / `_NOT_PERSISTED` / `_NOT_EXPOSED_IN_ERRORS` | true / true / true |
| `CREDENTIALS_NOT_IN_QUERY` | **false** — never claimed |
| `F-20` | remains **Resolved (Verified)** |
| `F-14` / `CAT-018` / `CAT-019` / `F-15` / `F-16` / `F-17` / `F-19` | remain CLOSED |
| `F-21` | **F-21 = Resolved (Verified)** (2026-11-18) |
| `F20R` | **F20R = CLOSED** (unblocked by `jiff 1.0.1` migration in §16; verified on `8169c97`: `CI` `44348963039` = `success`, `Build and Release` `44348972587` = `success`) |
| `NATIVE-7B` | remains **NOT_STARTED** |

Static checks on this tree: `cargo fmt --all -- --check` = EXIT 0, `cargo clippy --workspace
--all-targets --all-features -j 1 -- -D warnings` = EXIT 0, `cargo doc --no-deps` = EXIT 0 with
**23** pre-existing rustdoc warnings (baseline 25; two `SecretUrl` links introduced and fixed by this
gate), `cargo tree -d` = **47** duplicate dependency versions (unchanged), `git diff --check` = EXIT 0,
`Cargo.toml` / `Cargo.lock` unchanged.

### `cargo audit` — BLOCKED by a new external advisory

| Item | Value |
|---|---|
| Local `cargo audit --no-fetch` (cached DB, 1509 advisories) | EXIT 0 |
| CI `cargo audit --deny warnings` (fetched DB, **1527** advisories) | **EXIT 1** |
| Advisory | **`RUSTSEC-2026-0543`** — "chrono is unmaintained", INFO/Unmaintained, **no patched versions** |
| Crate | `chrono 0.4.45` — already a dependency, `Cargo.lock` byte-identical to the F-20 baseline |
| Approved `--ignore` list | does **not** contain `RUSTSEC-2026-0543` |
| Consequence | F-20 residual hardening could not claim a green CI until `chrono` was replaced |

The advisory was added to the RustSec database between the F-20 baseline CI run
(`44050035949`, 2026-11-17T08:49Z, `success`) and the subsequent CI run (`44102699075`,
2026-11-17T14:36Z). It is an external database change, not a code change: `Cargo.lock` is unchanged,
and `chrono` is used across the existing code base (not introduced by F-20R).

The two remedies were out of scope for the F-20 hardening change: adding a RustSec exception requires an explicit ADR (`ADR-65`),
decision, and replacing or removing `chrono` is a dependency change (there is no patched version, so
only a migration to another crate would clear it). The gate therefore stops at
`BLOCKED_BY_NEW_RUSTSEC_ADVISORY` — see [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md) §7.

The verification is software-only. Durable checkpointing, crash recovery, UNKNOWN semantics, sent-date
atomicity, migration/rollback and credential confinement are verified programmatically against
official documentation and synthetic data. Nothing here verifies a real service response, a real
account, a real certificate, real idempotency or hardware behaviour.

## 16. RUSTSEC-2026-0543 chrono replacement and F20-R4 (2026-11-18)

full migration from `chrono` to `jiff 1.0.1` (`RUSTSEC-2026-0543`, completed 2026-11-18).

| Item | Status |
|---|---|
| `RUSTSEC-2026-0543` (`chrono` unmaintained) | **RESOLVED** — `chrono` removed from `Cargo.toml`, `Cargo.lock` and all sources; never added to the ignore list |
| Time crate | `jiff 1.0.1` (feature `serde`), the only jiff in the graph |
| `env_logger` | `default-features = false`, features `auto-color`, `regex`; `humantime` (jiff 0.2) off; log header timestamp formatted by jiff |
| F20-R4 invented LoTW / eQSL received date | **F20-R4 = CLOSED** — LoTW: `LOTW_QSLRDATE` → `APP_LoTW_RXQSL` date → `QSLRDATE` (`QSL_RCVD=Y`) → `None`; eQSL: `EQSL_QSLRDATE` → `QSLRDATE` (`EQSL_QSL_RCVD=Y` / `QSL_RCVD=Y`) → `None`; `COALESCE` keeps a stored date |
| `F20R` / `F-21` / `F-18` | **F20R = Resolved**, **F-21 = Resolved**, **F-18 = Resolved** (UTF-8 safe `redact_sensitive_info`), `F-06` atomic reference downloads (`BoundedBuffer` + `write_file_atomic_sync`) |
| Cloud CI verification (`8169c97`) | `CI` run `44348963039` (attempt 1) = `success`, `Build and Release` run `44348972587` (attempt 1) = `success` (23/23 jobs green, `Publish Release Assets` = `skipped`) |
| Updater JSON timestamps | RFC 3339 with `Z` (`jiff::Timestamp` serde), pinned by `updater_timestamps_serialize_as_rfc3339_zulu_and_round_trip` |
| HIL timestamps | RFC 3339 with `Z`; inputs parsed by `cat::hil::parse_rfc3339`, which keeps the RFC 3339 shape strict |
| Hardware | no HIL, PTT or RF; the 10 `#[ignore = "hardware-in-the-loop"]` tests stay ignored |

Measurements (Windows, `rustc 1.99.0`, `-j 1`, `TEMP`/`TMP` inside `target\test-tmp`):

| Check | Result |
|---|---|
| `cargo test --workspace --all-targets -j 1 --no-fail-fast -- --skip powershell_real_execution_full_cycle_success` | EXIT 0 — 36 binaries, 3599 registered, 3588 passed, 0 failed, 10 ignored (HIL), 1 filtered |
| `cargo fmt --all -- --check` | EXIT 0 |
| `cargo clippy --workspace --all-targets --all-features -j 1 -- -D warnings` | EXIT 0 |
| `cargo doc --workspace --no-deps` | EXIT 0, 22 pre-existing warnings |
| `cargo audit --deny warnings --no-yanked` + the seven CI ignores | EXIT 0 (1533 advisories, 663 crate dependencies) |
| `cargo tree -i chrono` | no package matches (`chrono` is not in the graph) |
| `cargo tree -i jiff --all-targets --all-features` | `jiff v1.0.1` ← `splogbook` only |
| `cargo tree -d` | 47, as on the pre-gate `ed8234b`. The transient jiff 0.2 / 1.x pair of the intermediate commits (51) is gone. With `--target all`, `jiff-core v1.0.1` is listed twice: the same version built for the host proc-macro and for the target, not a second version |
| `scripts/generate_flatpak_cargo_sources.sh --check` | PASS, 662 crates |

The verification is software-only: no real LoTW report was downloaded and no hardware was used.

## 17. UI/UX, world map and waterfall upgrade (2026-11-20)

Measured on branch `feat/ui-ux-polish` (HEAD `6d1648e` before this documentation commit). The counters in
section 2 and the `--lib` line in section 3 reflect this measurement; all other suites are unchanged.

| Check | Result |
|---|---|
| `cargo test -j 1 --workspace --no-fail-fast -- --skip powershell_real_execution_full_cycle_success` | EXIT 0 — 37 binaries, 3716 registered, 3705 passed, 0 failed, 10 ignored (HIL), 1 filtered, 0 doc-tests |
| `cargo fmt --all -- --check` | EXIT 0 |
| `cargo clippy -j 1 --workspace --all-targets --all-features -- -D warnings` | EXIT 0 |
| `security_guard` / `i18n_guard` / `theme_guard` | 214 / 214, 15 / 15, 1 / 1 |
| Library unit tests (`--lib`) | 2386 / 2386 (was 2291; new GUI, theme, DSP and map tests) |

Measured with `TEMP`/`TMP`/`TMPDIR` inside `target\test-tmp`. The verification is software-only: no HIL, PTT or RF.
