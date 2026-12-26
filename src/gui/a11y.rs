// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Dostępność dla czytników ekranu (AccessKit, D-07, `v1.5.0` #8).
//!
//! Pomocniki zmieniają **wyłącznie** drzewo AccessKit (nazwy kontrolek, powiązania z
//! etykietami, regiony `live`); wygląd, układ, fokus i kolejność `Tab` pozostają bez zmian.
//! Gdy żaden czytnik ekranu nie aktywował adaptera (`Context::enable_accesskit` nie było
//! wywołane), egui nie buduje drzewa, a `accesskit_node_builder` zwraca `None` — pomocniki
//! są wtedy praktycznie bezkosztowe (jedno sprawdzenie flagi na wywołanie).

use crate::core::i18n::{Language, key, tr};
use crate::gui::state::ToastSeverity;
use eframe::egui;
use egui::accesskit::{Live, Role};

/// Jawna nazwa dostępności kontrolki — dla pól, których widoczna etykieta zawiera ikonę
/// lub dwukropek, oraz dla przycisków z samą ikoną (nazwa z klucza podpowiedzi).
///
/// Nazwa nadpisuje w drzewie AccessKit etykietę z widżetu (np. „✏”); zwraca tę samą
/// odpowiedź, więc można dalej łączyć `.on_hover_text(…)` / `.clicked()`.
pub fn named(response: egui::Response, name: &str) -> egui::Response {
    let name = clean_name(name);
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    response
}

/// Kliknięcie przycisku, po którym inny program może nadać. Enter i spacja na przycisku z
/// fokusem też są kliknięciem, ale powtórzenia trzymanego klawisza już nie: jedno działanie
/// operatora to jedno polecenie.
#[must_use]
pub fn clicked_once(response: &egui::Response) -> bool {
    let repeated = |event: &egui::Event| {
        matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Enter | egui::Key::Space,
                pressed: true,
                repeat: true,
                ..
            }
        )
    };
    response.clicked() && !response.ctx.input(|i| i.events.iter().any(repeated))
}

/// Nazwa bez otaczających spacji i końcowego dwukropka etykiety („Baud Rate:”, FR „Nom :”).
#[must_use]
pub fn clean_name(name: &str) -> &str {
    name.trim().trim_end_matches(':').trim_end()
}

/// Jak [`named`], ale nazwę składa domknięcie wywoływane **wyłącznie** przy aktywnym
/// AccessKit — dla powtarzanych wierszy (tabela dziennika, paski panoramy): bez czytnika
/// ekranu nie ma żadnej alokacji w klatce.
pub fn named_with(response: egui::Response, name: impl FnOnce() -> String) -> egui::Response {
    response.ctx.accesskit_node_builder(response.id, |node| {
        let name = name();
        node.set_label(clean_name(&name));
    });
    response
}

/// Zbiorcza nazwa obszaru rysowanego (płótno bez kontrolek, np. pasek panoramy): węzeł
/// `Image` z opisem treści, budowany leniwie jak [`named_with`].
pub fn canvas_summary(response: &egui::Response, summary: impl FnOnce() -> String) {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_role(Role::Image);
        let summary = summary();
        node.set_label(summary.trim());
    });
}

/// Pasek tytułu `egui::Window` (klik / przeciąganie) jest w egui 0.36 przystankiem `Tab`
/// bez opisu (`interact` bez `WidgetInfo`, id `<id okna>.with("__title_click")`). Nadaje mu
/// rolę `TitleBar` i nazwę okna. Zmianę wewnętrznego id w nowszym egui wykryje test
/// `v150_a11y_cw_terminal_is_named_and_tabbable` (przystanek `Tab` bez nazwy).
pub fn name_window_title_bar(ctx: &egui::Context, window_id: egui::Id, title: &str) {
    ctx.accesskit_node_builder(window_id.with("__title_click"), |node| {
        node.set_role(Role::TitleBar);
        node.set_label(clean_name(title));
    });
}

/// Wiąże kontrolkę z widoczną etykietą (`labelled_by`): czytnik ekranu odczyta jako nazwę
/// tekst etykiety. Używane, gdy etykieta to dokładnie nazwa pola (bez ikon i dwukropka).
pub fn labelled(response: egui::Response, label: &egui::Response) -> egui::Response {
    link_label(&response, label);
    response
}

/// Jak [`labelled`], ale bez przekazywania odpowiedzi dalej (np. `ComboBox::show_ui`).
pub fn link_label(response: &egui::Response, label: &egui::Response) {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.push_labelled_by(label.id.accesskit_id());
    });
}

/// Region `live` przypięty do widocznego elementu (np. etykiety ostrzeżenia): czytnik
/// ekranu ogłasza `text`, gdy treść się zmieni. `Assertive` przerywa bieżącą mowę.
pub fn live_text(response: &egui::Response, live: Live, text: &str) {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_live(live);
        node.set_value(text.trim());
    });
}

/// Jak [`live_text`], ale treść jest składana dopiero wtedy, gdy adapter AccessKit jest aktywny
/// (`10B.1b`, `B-13`: toast nie alokuje ogłoszenia w każdej klatce przy wyłączonym czytniku).
pub fn live_text_with(response: &egui::Response, live: Live, text: impl FnOnce() -> String) {
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_live(live);
        node.set_value(text().trim());
    });
}

/// Jak [`status_region`], z treścią składaną leniwie (tylko przy aktywnym adapterze, `B-13`).
pub fn status_region_with(
    ctx: &egui::Context,
    id: egui::Id,
    live: Live,
    text: impl FnOnce() -> String,
) {
    ctx.accesskit_node_builder(id, |node| {
        node.set_role(Role::Status);
        node.set_live(live);
        node.set_value(text().trim());
    });
}

/// Stały węzeł statusu (rola `Status`) z regionem `live`, rysowany w każdej klatce — także
/// z pustą treścią. Platformy ogłaszają zmianę treści istniejącego regionu pewniej niż
/// pojawienie się nowego węzła, dlatego komunikaty (toasty, DUPE) trafiają tutaj.
pub fn status_region(ctx: &egui::Context, id: egui::Id, live: Live, text: &str) {
    ctx.accesskit_node_builder(id, |node| {
        node.set_role(Role::Status);
        node.set_live(live);
        node.set_value(text.trim());
    });
}

/// Pilność ogłoszenia toastu: informacja i sukces czekają na przerwę w mowie, ostrzeżenie
/// i błąd przerywają ją (decyzja OWNER `O7`).
#[must_use]
pub fn toast_live(severity: ToastSeverity) -> Live {
    match severity {
        ToastSeverity::Info | ToastSeverity::Success => Live::Polite,
        ToastSeverity::Warning | ToastSeverity::Error => Live::Assertive,
    }
}

/// Ważność toastu słownie (ikona i kolor nie są jedynym nośnikiem informacji).
#[must_use]
pub fn severity_name(severity: ToastSeverity, lang: Language) -> &'static str {
    tr(
        match severity {
            ToastSeverity::Info => key::TOAST_SEVERITY_INFO,
            ToastSeverity::Success => key::TOAST_SEVERITY_SUCCESS,
            ToastSeverity::Warning => key::TOAST_SEVERITY_WARNING,
            ToastSeverity::Error => key::TOAST_SEVERITY_ERROR,
        },
        lang,
    )
}

/// Tekst ogłoszenia toastu: ważność słownie + treść bez wiodących ikon.
#[must_use]
pub fn toast_announcement(severity: ToastSeverity, message: &str, lang: Language) -> String {
    format!(
        "{}: {}",
        severity_name(severity, lang),
        crate::gui::state::toast::strip_leading_icons(message)
    )
}

/// Testowy kontroler drzewa AccessKit (headless, bez adaptera platformowego).
#[cfg(test)]
pub(crate) mod audit {
    use eframe::egui;
    use egui::accesskit::{Live, Node, NodeId, Role, TreeUpdate};
    use std::collections::HashMap;

    /// Role, które czytnik ekranu traktuje jako kontrolki: każda musi mieć nazwę.
    pub(crate) const INTERACTIVE_ROLES: &[Role] = &[
        Role::Button,
        Role::DefaultButton,
        Role::CheckBox,
        Role::RadioButton,
        Role::Switch,
        Role::ComboBox,
        Role::TextInput,
        Role::MultilineTextInput,
        Role::PasswordInput,
        Role::SearchInput,
        Role::NumberInput,
        Role::Slider,
        Role::SpinButton,
        Role::Link,
        Role::MenuItem,
        Role::Tab,
        Role::ColorWell,
    ];

    /// Migawka drzewa z jednej klatki.
    pub(crate) struct A11yTree {
        nodes: HashMap<NodeId, Node>,
        order: Vec<NodeId>,
    }

    impl A11yTree {
        pub(crate) fn from_update(update: &TreeUpdate) -> Self {
            let mut nodes = HashMap::new();
            let mut order = Vec::new();
            for (id, node) in &update.nodes {
                order.push(*id);
                nodes.insert(*id, node.clone());
            }
            Self { nodes, order }
        }

        /// Węzeł widżetu o podanym `egui::Id`.
        pub(crate) fn node(&self, id: egui::Id) -> Option<&Node> {
            self.nodes.get(&id.accesskit_id())
        }

        /// Nazwa dostępności: `label` węzła albo tekst węzłów z `labelled_by`.
        pub(crate) fn name_of(&self, node: &Node) -> String {
            if let Some(label) = node.label()
                && !label.trim().is_empty()
            {
                return label.trim().to_owned();
            }
            node.labelled_by()
                .iter()
                .filter_map(|target| self.nodes.get(target))
                .filter_map(|target| target.label().or_else(|| target.value()))
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        }

        /// Nazwa widżetu o podanym `egui::Id` (pusta, gdy węzła brak).
        pub(crate) fn name(&self, id: egui::Id) -> String {
            self.node(id).map(|n| self.name_of(n)).unwrap_or_default()
        }

        /// Kontrolki bez nazwy albo z nazwą złożoną z samych ikon/znaków interpunkcji.
        pub(crate) fn unnamed_controls(&self) -> Vec<String> {
            self.order
                .iter()
                .filter_map(|id| self.nodes.get(id).map(|n| (id, n)))
                .filter(|(_, n)| INTERACTIVE_ROLES.contains(&n.role()))
                .filter(|(_, n)| !has_words(&self.name_of(n)))
                .map(|(id, n)| {
                    format!(
                        "{:?} #{} name={:?} value={:?}",
                        n.role(),
                        id.0,
                        self.name_of(n),
                        n.value()
                    )
                })
                .collect()
        }

        /// Węzły z regionem `live`: (pilność, rola, treść).
        pub(crate) fn live_regions(&self) -> Vec<(Live, Role, String)> {
            self.order
                .iter()
                .filter_map(|id| self.nodes.get(id))
                .filter_map(|n| {
                    n.live().map(|live| {
                        (
                            live,
                            n.role(),
                            n.value().unwrap_or_default().trim().to_owned(),
                        )
                    })
                })
                .collect()
        }

        /// Nazwy wszystkich węzłów o danej roli, w kolejności drzewa.
        pub(crate) fn names_with_role(&self, role: Role) -> Vec<String> {
            self.order
                .iter()
                .filter_map(|id| self.nodes.get(id))
                .filter(|n| n.role() == role)
                .map(|n| self.name_of(n))
                .collect()
        }

        /// Teksty etykiet, w kolejności drzewa. `egui` trzyma je w wartości, a nie w nazwie.
        pub(crate) fn label_texts(&self) -> Vec<String> {
            let nodes = self.order.iter().filter_map(|id| self.nodes.get(id));
            let labels = nodes.filter(|node| node.role() == Role::Label);
            let texts = labels.filter_map(|node| node.value().or_else(|| node.label()));
            texts.map(str::to_owned).collect()
        }

        /// Nazwa węzła, który `id` wskazuje jako aktywny (np. komórka tabeli).
        pub(crate) fn active_descendant(&self, id: egui::Id) -> Option<String> {
            let target = self.node(id)?.active_descendant()?;
            self.nodes.get(&target).map(|node| self.name_of(node))
        }

        /// Węzły o podanej nazwie albo treści.
        fn called<'a>(&'a self, text: &'a str) -> impl Iterator<Item = &'a Node> {
            let nodes = self.order.iter().filter_map(|id| self.nodes.get(id));
            nodes.filter(move |node| self.name_of(node) == text || node.value() == Some(text))
        }

        pub(crate) fn has_label(&self, text: &str) -> bool {
            self.called(text).next().is_some()
        }

        pub(crate) fn is_disabled(&self, text: &str) -> bool {
            self.called(text).any(Node::is_disabled)
        }

        /// Liczba kontrolek (ról interaktywnych) w drzewie.
        pub(crate) fn control_count(&self) -> usize {
            self.nodes
                .values()
                .filter(|n| INTERACTIVE_ROLES.contains(&n.role()))
                .count()
        }
    }

    impl A11yTree {
        /// Położenie pierwszego węzła o danej nazwie.
        pub(crate) fn rect_of(&self, name: &str) -> egui::Rect {
            let nodes = self.order.iter().filter_map(|id| self.nodes.get(id));
            let node = nodes
                .into_iter()
                .find(|n| self.name_of(n) == name)
                .unwrap_or_else(|| panic!("brak węzła o nazwie {name:?}"));
            let r = node.bounds().expect("węzeł bez granic");
            egui::Rect::from_min_max(
                egui::pos2(r.x0 as f32, r.y0 as f32),
                egui::pos2(r.x1 as f32, r.y1 as f32),
            )
        }

        /// Zdarzenia kliknięcia środka pierwszego węzła o danej nazwie (np. nagłówek
        /// zwijanej sekcji, wybór backendu) — do przejścia testem do ukrytych widoków.
        pub(crate) fn click_events(&self, name: &str) -> Vec<egui::Event> {
            let node = self
                .order
                .iter()
                .filter_map(|id| self.nodes.get(id))
                .find(|n| self.name_of(n) == name)
                .unwrap_or_else(|| panic!("brak węzła o nazwie {name:?}"));
            let r = node.bounds().expect("węzeł bez granic");
            let pos = egui::pos2(
                f64::midpoint(r.x0, r.x1) as f32,
                f64::midpoint(r.y0, r.y1) as f32,
            );
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            vec![egui::Event::PointerMoved(pos), button(true), button(false)]
        }
    }

    /// Nazwa zawiera choć jedną literę lub cyfrę (sama ikona „✏” to nie nazwa).
    pub(crate) fn has_words(name: &str) -> bool {
        name.chars().any(char::is_alphanumeric)
    }

    /// Renderuje jedną klatkę z włączonym AccessKit i zwraca drzewo tej klatki.
    pub(crate) fn capture(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        mut render: impl FnMut(&mut egui::Ui),
    ) -> A11yTree {
        ctx.enable_accesskit();
        let raw_input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw_input, |ui| render(ui));
        output.textures_delta.clear();
        let update = output
            .platform_output
            .accesskit_update
            .expect("po enable_accesskit egui musi zwrócić drzewo AccessKit");
        A11yTree::from_update(&update)
    }
}

#[cfg(test)]
mod tests {
    use super::audit::{capture, has_words};
    use super::*;

    #[test]
    fn v150_a11y_checker_rejects_unnamed_controls_and_accepts_named_ones() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut checked = false;
        // Kontrola negatywna: pole bez etykiety, przycisk z samą ikoną i pole wyboru
        // z pustą etykietą muszą zostać wykryte.
        let tree = capture(&ctx, Vec::new(), |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id(egui::Id::new("bare_field")));
            let _ = ui.button("✏");
            ui.checkbox(&mut checked, "");
        });
        let issues = tree.unnamed_controls();
        assert_eq!(
            issues.len(),
            3,
            "kontroler musi wykryć 3 kontrolki bez nazwy: {issues:?}"
        );
        assert!(issues.iter().any(|i| i.starts_with("TextInput")));
        assert!(issues.iter().any(|i| i.starts_with("Button")));
        assert!(issues.iter().any(|i| i.starts_with("CheckBox")));

        // Te same kontrolki z nazwami (jawna nazwa i powiązanie z etykietą) przechodzą.
        let tree = capture(&ctx, Vec::new(), |ui| {
            let label = ui.label("Callsign");
            labelled(
                ui.add(egui::TextEdit::singleline(&mut text).id(egui::Id::new("bare_field"))),
                &label,
            );
            named(ui.button("✏"), "Edit QSO");
            named(ui.checkbox(&mut checked, ""), "Select QSO");
        });
        assert!(
            tree.unnamed_controls().is_empty(),
            "{:?}",
            tree.unnamed_controls()
        );
        assert_eq!(tree.name(egui::Id::new("bare_field")), "Callsign");
        assert_eq!(tree.control_count(), 3);
    }

    #[test]
    fn v150_a11y_names_drop_the_label_colon() {
        assert_eq!(clean_name(" Baud Rate: "), "Baud Rate");
        assert_eq!(clean_name("Nom :"), "Nom");
        assert_eq!(clean_name("Host TCP"), "Host TCP");
    }

    #[test]
    fn v150_a11y_icon_only_names_are_not_names() {
        assert!(!has_words("✏"));
        assert!(!has_words(" 🔍 "));
        assert!(!has_words("⬆"));
        assert!(has_words("RST"));
        assert!(has_words("◀ -1k"));
    }

    #[test]
    fn v150_a11y_toast_politeness_and_severity_text() {
        assert_eq!(toast_live(ToastSeverity::Info), Live::Polite);
        assert_eq!(toast_live(ToastSeverity::Success), Live::Polite);
        assert_eq!(toast_live(ToastSeverity::Warning), Live::Assertive);
        assert_eq!(toast_live(ToastSeverity::Error), Live::Assertive);
        for lang in &Language::ALL {
            for severity in [
                ToastSeverity::Info,
                ToastSeverity::Success,
                ToastSeverity::Warning,
                ToastSeverity::Error,
            ] {
                let text = toast_announcement(severity, "⚠ Port COM3 busy", *lang);
                assert!(
                    text.starts_with(severity_name(severity, *lang)),
                    "{lang:?}: {text}"
                );
                assert!(text.ends_with("Port COM3 busy"), "{lang:?}: {text}");
                assert!(
                    !text.contains('⚠'),
                    "ikona nie należy do ogłoszenia: {text}"
                );
            }
        }
    }

    #[test]
    fn v150_a11y_lazy_names_are_built_only_with_accesskit() {
        let calls = std::cell::Cell::new(0);
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = named_with(ui.button("✏"), || {
                calls.set(calls.get() + 1);
                "Edit QSO SP9A".to_owned()
            });
            canvas_summary(&ui.label("~"), || {
                calls.set(calls.get() + 1);
                "20m: 3 spots".to_owned()
            });
        });
        output.textures_delta.clear();
        assert_eq!(calls.get(), 0, "bez AccessKit nazwy nie są budowane");

        let tree = capture(&ctx, Vec::new(), |ui| {
            let _ = named_with(ui.button("✏"), || {
                calls.set(calls.get() + 1);
                "Edit QSO SP9A".to_owned()
            });
            let canvas = ui.label("~");
            canvas_summary(&canvas, || {
                calls.set(calls.get() + 1);
                "20m: 3 spots".to_owned()
            });
        });
        assert_eq!(calls.get(), 2);
        assert_eq!(tree.names_with_role(Role::Button), vec!["Edit QSO SP9A"]);
        assert_eq!(tree.names_with_role(Role::Image), vec!["20m: 3 spots"]);
    }

    #[test]
    fn v150_a11y_helpers_cost_nothing_without_accesskit() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = named(ui.button("✏"), "Edit QSO");
            live_text(&response, Live::Assertive, "DUPE");
            status_region(ui.ctx(), egui::Id::new("status"), Live::Polite, "");
        });
        output.textures_delta.clear();
        assert!(
            output.platform_output.accesskit_update.is_none(),
            "bez aktywacji adaptera egui nie buduje drzewa AccessKit"
        );
    }

    /// `10B.1b` (`B-13`): leniwe regiony `live` składają treść wyłącznie przy aktywnym
    /// AccessKit — bez czytnika ekranu toast nie alokuje ogłoszeń w każdej klatce.
    #[test]
    fn b_13_lazy_live_regions_are_built_only_with_accesskit() {
        let calls = std::cell::Cell::new(0);
        let render = |ui: &mut egui::Ui| {
            let label = ui.label("toast");
            live_text_with(&label, Live::Polite, || {
                calls.set(calls.get() + 1);
                "Info: saved".to_owned()
            });
            status_region_with(ui.ctx(), egui::Id::new("b13"), Live::Assertive, || {
                calls.set(calls.get() + 1);
                "Error: failed".to_owned()
            });
        };
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), render);
        output.textures_delta.clear();
        assert_eq!(calls.get(), 0, "no announcement text without AccessKit");
        let _tree = capture(&ctx, Vec::new(), render);
        assert_eq!(calls.get(), 2, "built once each with AccessKit");
    }
}
