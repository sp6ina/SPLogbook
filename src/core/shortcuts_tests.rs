// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use super::*;

fn combo(text: &str) -> Option<KeyCombo> {
    (!text.is_empty()).then(|| KeyCombo::parse(text).unwrap())
}

fn def(id: &'static str, keys: [&str; 2], scope: Scope) -> ActionDef {
    ActionDef {
        id,
        keys: keys.map(combo),
        scopes: [vec![scope], vec![scope]],
        locked: false,
        transmits: false,
    }
}

/// Mały program: zapis, pomoc, edycja komórki, makro zawodów i nadawanie.
fn defs() -> Vec<ActionDef> {
    let mut ptt = def("ptt_on", ["Ctrl+Shift+F7", ""], Scope::Global);
    ptt.locked = true;
    ptt.transmits = true;
    let mut cq = def("macro_1", ["F1", ""], Scope::Contest);
    cq.transmits = true;
    vec![
        def("save", ["F2", "Ctrl+L"], Scope::Global),
        def("help", ["F1", ""], Scope::Global),
        def("edit_cell", ["F2", ""], Scope::Table),
        def("redo", ["Ctrl+Y", ""], Scope::Global),
        def("suggest", ["Ctrl+G", ""], Scope::Entry),
        def("mode", ["Ctrl+R", ""], Scope::Contest),
        cq,
        ptt,
    ]
}

fn prefs(changes: &[(&str, &[&str])]) -> ShortcutPrefs {
    ShortcutPrefs {
        changes: changes
            .iter()
            .map(|(id, keys)| {
                let keys = keys.iter().map(|key| (*key).to_string());
                ((*id).to_string(), keys.collect())
            })
            .collect(),
        transmit_confirmed: BTreeSet::new(),
    }
}

fn shown(map: &Keymap, id: &str) -> Vec<String> {
    let keys = map.keys(id).iter().flatten();
    keys.map(ToString::to_string).collect()
}

#[test]
fn v160_2b_a_combination_reads_back_the_same() {
    for text in ["F5", "Ctrl+Shift+L", "Alt+F9", "Ctrl+PgUp", "Esc", "Ctrl+7"] {
        assert_eq!(KeyCombo::parse(text).unwrap().to_string(), text);
    }
    let same = KeyCombo::parse(" shift + ctrl + pageup ").unwrap();
    assert_eq!(same.to_string(), "Ctrl+Shift+PgUp");
    for text in ["", "Ctrl+", "Hyper+A", "Ctrl+ł", "+", "Ctrl++"] {
        assert_eq!(KeyCombo::parse(text), None, "{text}");
    }
}

#[test]
fn v160_2b_reserved_keys_are_refused() {
    let issue = |text| check_key(&KeyCombo::parse(text).unwrap()).err();
    for text in ["F7", "Ctrl+F7", "Shift+F7", "Alt+F7", "Ctrl+Alt+Shift+F7"] {
        assert_eq!(issue(text), Some(KeyIssue::Ptt), "{text}");
    }
    for text in ["Q", "7", "Shift+Q", "Alt+Y", "Ctrl+Alt+E", "Alt+Shift+Z"] {
        assert_eq!(issue(text), Some(KeyIssue::TypesText), "{text}");
    }
    for text in [
        "Ctrl+C",
        "Ctrl+V",
        "Ctrl+X",
        "Ctrl+A",
        "Ctrl+Shift+V",
        "Ctrl+Z",
        "Ctrl+0",
        "Tab",
        "Ctrl+Tab",
        "Esc",
        "Enter",
        "PgUp",
        "Alt+F4",
        "Ctrl+Alt+F2",
        "Delete",
        "Ctrl+Home",
        "Ctrl+Space",
    ] {
        assert_eq!(issue(text), Some(KeyIssue::Reserved), "{text}");
    }
    for text in [
        "F5",
        "Shift+F1",
        "Ctrl+Q",
        "Ctrl+Shift+9",
        "Ctrl+Enter",
        "Ctrl+PgDn",
    ] {
        assert_eq!(issue(text), None, "{text}");
    }
}

/// Zapis to tylko różnice od wzoru, a zły wpis nie psuje reszty.
#[test]
fn v160_2b_only_differences_are_stored_and_bad_entries_are_reported() {
    let defs = defs();
    assert_eq!(
        Keymap::standard(&defs).prefs(&defs),
        ShortcutPrefs::default()
    );
    let stored = prefs(&[
        ("from_newer_version", &["Ctrl+5"]),
        ("help", &["F9", "Ctrl+Hyper"]),
        ("mode", &["F7"]),
        ("ptt_on", &["F9"]),
        ("save", &["", "Ctrl+U", "Ctrl+Q"]),
        ("suggest", &[]),
    ]);
    let (map, rejected) = Keymap::load(&defs, &stored);
    assert_eq!(shown(&map, "help"), ["F9"]);
    assert_eq!(map.keys("save")[1], combo("Ctrl+U"));
    assert!(shown(&map, "suggest").is_empty(), "switched off");
    assert_eq!(
        shown(&map, "mode"),
        ["Ctrl+R"],
        "a bad key switches nothing off"
    );
    assert_eq!(shown(&map, "ptt_on"), ["Ctrl+Shift+F7"]);
    let reasons: Vec<_> = rejected
        .iter()
        .map(|r| (r.action.as_str(), r.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            ("from_newer_version", RejectReason::UnknownAction),
            ("help", RejectReason::Key(KeyIssue::Unknown)),
            ("mode", RejectReason::Key(KeyIssue::Ptt)),
            ("ptt_on", RejectReason::Locked),
            ("save", RejectReason::TooMany),
        ]
    );
    let written = map.prefs(&defs);
    assert_eq!(written.changes["from_newer_version"], ["Ctrl+5"]);
    assert_eq!(written.changes["save"], ["", "Ctrl+U"]);
    assert!(!written.changes.contains_key("ptt_on"));
    let (again, _) = Keymap::load(&defs, &written);
    assert_eq!(again, map);
}

/// Wpis z klawiszem zajętym przez inną akcję wraca do wzoru; pary ze wzoru zostają.
#[test]
fn v160_2b_a_stored_conflict_falls_back_to_the_standard() {
    let defs = defs();
    let (map, rejected) = Keymap::load(&defs, &prefs(&[("suggest", &["Ctrl+L"])]));
    assert_eq!(map, Keymap::standard(&defs));
    assert_eq!(rejected[0].reason, RejectReason::Conflict("save"));
    // Zamiana dwóch klawiszy nie jest konfliktem.
    let swap = prefs(&[("suggest", &["Ctrl+R"]), ("mode", &["Ctrl+G"])]);
    let (map, rejected) = Keymap::load(&defs, &swap);
    assert_eq!(rejected, []);
    assert_eq!(shown(&map, "suggest"), ["Ctrl+R"]);
}

#[test]
fn v160_2b_a_conflict_offers_take_and_swap() {
    let defs = defs();
    let map = Keymap::standard(&defs);
    let free = map
        .propose(&defs, "suggest", [combo("Ctrl+U"), None])
        .unwrap();
    assert_eq!(free.conflicts, []);
    assert_eq!(shown(&free.taken.unwrap(), "suggest"), ["Ctrl+U"]);

    // Skrót globalny przesłoniłby ten z tabeli i makro zawodów.
    let shadow = map.propose(&defs, "redo", [combo("F1"), None]).unwrap();
    let with: Vec<_> = shadow.conflicts.iter().map(|c| c.action).collect();
    assert_eq!(with, ["help", "macro_1"]);
    assert!(shadow.swapped.is_none(), "one key cannot go to two actions");
    let taken = shadow.taken.unwrap();
    assert!(shown(&taken, "help").is_empty() && shown(&taken, "macro_1").is_empty());

    let one = map
        .propose(&defs, "suggest", [combo("Ctrl+L"), None])
        .unwrap();
    assert_eq!(one.conflicts[0].action, "save");
    assert_eq!(shown(&one.taken.unwrap(), "save"), ["F2"]);
    let swapped = one.swapped.unwrap();
    assert_eq!(shown(&swapped, "save"), ["F2", "Ctrl+G"]);
    assert_eq!(shown(&swapped, "suggest"), ["Ctrl+L"]);
    let (loaded, rejected) = Keymap::load(&defs, &swapped.prefs(&defs));
    assert_eq!(rejected, []);
    assert_eq!(loaded, swapped);

    let wrong = map.propose(&defs, "suggest", [combo("Ctrl+F7"), None]);
    assert_eq!(wrong.unwrap_err(), KeyIssue::Ptt);
    assert!(map.propose(&defs, "ptt_on", [combo("F9"), None]).is_err());
}

/// Klawisz, który nadaje, wymaga zgody; zgoda jest zapisana, a plik jej nie przenosi.
#[test]
fn v160_2b_a_transmitting_key_needs_consent() {
    let defs = defs();
    let map = Keymap::standard(&defs);
    let stored = prefs(&[("macro_1", &["F9"])]);
    let (loaded, rejected) = Keymap::load(&defs, &stored);
    assert_eq!(loaded, map);
    assert_eq!(rejected[0].reason, RejectReason::NotConfirmed);

    let proposal = map.propose(&defs, "macro_1", [combo("F9"), None]).unwrap();
    let mut new = proposal.taken.unwrap();
    assert_eq!(map.transmit_changes(&defs, &new), ["macro_1"]);
    new.confirm_transmit(&["macro_1"]);
    let written = new.prefs(&defs);
    assert_eq!(Keymap::load(&defs, &written), (new.clone(), Vec::new()));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys.json");
    write_file(&path, &written).unwrap();
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("confirmed")
    );
    let (from_file, _) = Keymap::load(&defs, &read_file(&path).unwrap());
    assert_eq!(map.transmit_changes(&defs, &from_file), ["macro_1"]);
    // Wyłączenie klawisza nadającego nie wymaga zgody.
    let off = map.propose(&defs, "macro_1", [None, None]).unwrap();
    assert_eq!(
        map.transmit_changes(&defs, &off.taken.unwrap()),
        [] as [&str; 0]
    );
}

#[test]
fn v160_2b_a_foreign_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys.json");
    for (text, expected) in [
        ("{}", "missing field"),
        ("not json", "expected"),
        (
            r#"{"format":"x","version":1,"changes":{}}"#,
            "not a shortcut",
        ),
        (
            r#"{"format":"splogbook-shortcuts","version":9,"changes":{}}"#,
            "version 9",
        ),
    ] {
        std::fs::write(&path, text).unwrap();
        let error = read_file(&path).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    }
    std::fs::write(&path, vec![b' '; 300 * 1024]).unwrap();
    assert!(matches!(read_file(&path), Err(ShortcutFileError::TooLarge)));
}
