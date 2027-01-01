# Przewodnik Tłumacza SPLogbook (locales/)

Niniejszy katalog zawiera kompletne pliki lokalizacyjne interfejsu użytkownika oraz podręcznika użytkownika aplikacji SPLogbook.

## 1. Obsługiwane języki

Program ma dziesięć języków. Ich lista jest w jednym miejscu: makro `languages!` w `src/core/i18n.rs` (`Language::ALL`).
- `pl.json` — Język polski (język źródłowy/referencyjny)
- `en.json` — Angielski (English)
- `de.json` — Niemiecki (Deutsch)
- `fr.json` — Francuski (Français)
- `es.json` — Hiszpański (Español)
- `it.json` — Włoski (Italiano)
- `ru.json` — Rosyjski (Русский)
- `cs.json` — Czeski (Čeština), `beta`
- `sk.json` — Słowacki (Slovenčina), `beta`
- `uk.json` — Ukraiński (Українська), `beta`

Te same języki mają pełne wersje w podkatalogu `locales/manual/`.

`beta` oznacza, że tłumaczenia nie sprawdziła jeszcze osoba mówiąca tym językiem. Program pokazuje ten znak w menu i w kreatorze. Terminy krótkofalarskie we wszystkich językach są w [`docs/TRANSLATION_GLOSSARY.md`](../docs/TRANSLATION_GLOSSARY.md).

### Dodanie języka

1. Dodaj `locales/<kod>.json` i `locales/manual/<kod>.json`.
2. Dopisz język do makra `languages!` w `src/core/i18n.rs` i do `LANGUAGES` w `build.rs`. Kompilator wskaże brak tablicy tekstów (`tr`) i reguły liczby mnogiej (`plural_category`).
3. Uruchom testy: wskażą teksty wtyczek w `src/plugins/marketplace.rs`, tabelę liczby mnogiej, wyjątki `IDENTICAL_ALLOWED` i dozwolone litery.

## 2. Format plików katalogu głównego (`locales/*.json`)

- Płaski format JSON: mapa klucz-wartość (`string -> string`).
- Kodowanie: **UTF-8**.
- Sortowanie kluczy: leksykograficzne.
- Dozwolony wzorzec klucza: `^[a-z0-9_]+(\.[a-z0-9_]+)+$`.
- Klucze muszą być unikalne po przekształceniu na stałą w Rust (`replace('.', '_').to_uppercase()`).

## 3. Podręcznik użytkownika (`locales/manual/*.json`)

Katalog `locales/manual/` zawiera zlokalizowane rozdziały wbudowanego podręcznika:
- Każdy plik jest tablicą obiektów o strukturze:
  ```json
  [
    {
      "id": "start",
      "title": "1. Pierwsze kroki",
      "body": "Treść rozdziału..."
    }
  ]
  ```
- Wszystkie pliki muszą posiadać dokładnie identyczny zestaw identyfikatorów `id` w identycznej kolejności.
- Pola `id`, `title` oraz `body` nie mogą być puste.
- Listy punktowane formatowane są za pomocą `- ` oraz `* `.

## 4. Nazwane parametry i nawiasy klamrowe

- Dozwolone są nazwane placeholdery w formacie `{nazwa}`, gdzie nazwa parametru spełnia wzorzec: `^[a-z][a-z0-9_]*$` (np. `{callsign}`, `{band}`, `{mode}`).
- **Wymóg identycznego zbioru parametrów**: Wartości tego samego klucza we wszystkich językach muszą zawierać dokładnie ten sam zestaw nazwanych parametrów.
- **Zakaz pustych wartości**: Każdy klucz w każdym języku musi mieć niepustą wartość tekstową.
- **Zakaz niezbalansowanych lub dowolnych nawiasów**: Nawiasy klamrowe `{` i `}` mogą występować wyłącznie jako poprawne placeholdery parametrów `{nazwa}`.
- **Obsługa liczby mnogiej (CLDR):** Moduł `src/core/i18n.rs` implementuje i testuje klasyfikację kategorii liczby mnogiej CLDR (`PluralCategory`: `One`, `Few`, `Many`, `Other` oraz funkcje `select_plural` i `tr_plural`) dla wszystkich języków programu. Struktura `Msg` obsługuje podstawianie nazwanych parametrów `{nazwa}`; stopniowe wdrażanie form mnogich w licznikach GUI zaplanowano po wydaniu `1.4.0`. Dla prostych etykiet licznikowych dopuszczalne są także sformułowania neutralne gramatycznie, np. `Znaleziono: {count}`.

## 5. Skróty radiowe i terminologia techniczna

- Powszechnie przyjęte skróty krótkofalarskie i radiowe zachowują swoją standardową postać techniczną we wszystkich językach (np. `QSO`, `DXCC`, `CW`, `SSB`, `FT8`, `RST`, `SWR`, `CAT`, `VFO`, `PTT`, `RIT`, `XIT`, `IOTA`, `SOTA`, `POTA`).
- Tłumaczenia nie mogą być kopiami języka angielskiego poza ściśle ograniczoną i uzasadnioną listą `IDENTICAL_ALLOWED` (maks. 40 kluczy, a dla czeskiego i słowackiego 60: nazwy własne, skróty i słowa, które w danym języku pisze się tak samo). Każdy wyjątek podaje języki, w których działa.

## 6. Typowany katalog czasu kompilacji (`build.rs`)

Katalog tłumaczeń nie jest parsowany w czasie działania aplikacji (`runtime`).
Generator `build.rs` podczas kompilacji:
1. Weryfikuje kompletność, format kluczy i spójność parametrów we wszystkich plikach.
2. Weryfikuje strukturę, identyfikatory i kolejność sekcji w `locales/manual/`.
3. Generuje typowane stałe `key::*` typu `Key`, tablice tekstów oraz typed accessor podręcznika `manual(lang: Language) -> &'static [ManualSection]`, gwarantujące dostęp $O(1)$ bez alokacji.

## 7. Typowane komunikaty i błędy domenowe

- Do formatowania komunikatów z parametrami służy bezpieczna struktura `Msg`:
  ```rust
  Msg::new(key::MSG_QSO_SAVED)
      .arg("callsign", "SP6INA")
      .arg("band", "20m")
      .arg("mode", "CW")
      .text(lang)
  ```
- Wszystkie moduły domenowe (core, cloud, cat, sync, digital, api) zwracają silnie typowane enumy błędów implementujące `.msg() -> Msg`.
- **Kontrakt REST API**: Błędy zwracane przez interfejs REST API są lokalizowane w języku polskim (`Language::Pl`) jako stabilna referencja dla integracji lokalnych.

## 8. Weryfikacja strażnicza (Automated Guards)

Zgodność systemu lokalizacji jest bezwarunkowo egzekwowana przez testy strażnicze w `tests/i18n_guard.rs`:
```bash
cargo test --test i18n_guard -j 1
```
Testy weryfikują:
- Równość zbiorów kluczy między językami (`catalog_languages_have_identical_keys`)
- Identyczność zestawów parametrów (`all_locales_have_identical_parameter_sets`)
- Całkowity brak martwych kluczy w kodzie (`catalog_has_no_dead_keys`)
- Brak nieprzetłumaczonych kopii angielskich poza `IDENTICAL_ALLOWED` (`translations_are_not_english_copies`)
- Ograniczenie i pełne wykorzystanie `IDENTICAL_ALLOWED` (`identical_allowed_is_bounded`, `identical_allowed_entries_are_used`)
- Całkowity brak twardo zakodowanych tekstów w `src/gui/` (`gui_has_no_hardcoded_text`)
- Całkowity brak błędów typu `Result<..., String>` w domenach (`no_string_errors_in_domain`)
- Spójność, kolejność i niepustość podręcznika (`manual_languages_have_identical_section_ids`, `manual_languages_have_identical_order`, `manual_has_no_empty_titles_or_bodies`, `manual_returns_every_language`, `user_manual_renderer_has_no_embedded_translatable_sections`)
- Brak jakichkolwiek zapadek/białych list (`guards_have_no_pending_whitelists`)
- Podstawianie wszystkich parametrów przez komunikaty błędów (`domain_errors_substitute_all_parameters`)
- Jedną listę języków w kodzie i testach (`v160_6_there_is_one_list_of_languages`, `v160_6_every_language_file_has_a_language`)
- Brak liter, których dany język nie ma (`v160_6_no_letters_of_another_language`), i brak liter łacińskich w słowach pisanych cyrylicą (`v160_6_no_mixed_alphabets`)
- Te same skróty klawiszy co w `pl.json` (`v160_6_same_key_shortcuts_as_in_polish`)
- Jeden wyraz na dziennik w `cs` i `sk` (`v160_6_1_czech_and_slovak_have_one_word_for_the_log`)
- Grupę portu szeregowego właściwą dla systemu w podręczniku (`v160_6_1_the_manual_gives_the_serial_group_of_each_system`)

Testy okien (`src/gui/glyph_tests.rs`) pilnują też, żeby w tekstach nie było flag emoji, bo większość systemów
rysuje je jako dwie litery (`v160_6_1_no_text_has_a_flag_emoji`), i żeby etykiety adresu i portu były tłumaczone
(`v160_6_1_address_labels_come_from_the_translations`).
