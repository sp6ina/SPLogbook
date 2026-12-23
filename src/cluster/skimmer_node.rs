// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Włączanie i wyłączanie spotów skimmerów RBN na węźle DX Clustera (opt-in).
//!
//! Każde oprogramowanie węzła ma inne polecenie, więc przed wysłaniem trzeba je znać: wybiera
//! je operator albo (`Auto`) rozpoznaje [`SkimmerControl`] z linii powitalnych węzła. Gdy
//! rozpoznanie się nie uda, nic nie jest wysyłane, a operator dostaje prośbę o wybór.
//!
//! Moduł jest czysty: bez sieci i zegara; zwraca działanie ([`SkimmerAction`]), które wykonuje
//! wywołujący.

use crate::cluster::aggregator::strip_control_sequences;

/// Po tylu sekundach od połączenia powitanie węzła uznaje się za zakończone.
pub const WELCOME_TIMEOUT_SECS: i64 = 20;

/// Oprogramowanie węzła DX Clustera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeSoftware {
    DxSpider,
    CcCluster,
    ArCluster,
}

impl NodeSoftware {
    pub const ALL: [Self; 3] = [Self::DxSpider, Self::CcCluster, Self::ArCluster];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DxSpider => "DX Spider",
            Self::CcCluster => "CC Cluster",
            Self::ArCluster => "AR Cluster",
        }
    }

    /// Polecenie włączające spoty skimmerów.
    pub const fn enable_command(self) -> &'static str {
        match self {
            Self::DxSpider | Self::CcCluster => "SET/SKIMMER",
            Self::ArCluster => "SET DX FILTER",
        }
    }

    /// Polecenie wyłączające spoty skimmerów.
    pub const fn disable_command(self) -> &'static str {
        match self {
            Self::DxSpider => "UNSET/SKIMMER",
            Self::CcCluster => "SET/NOSKIMMER",
            Self::ArCluster => "SET DX FILTER NOT SKIMMER",
        }
    }

    /// Nazwy, którymi węzeł przedstawia się w powitaniu.
    const fn names(self) -> &'static [&'static str] {
        match self {
            Self::DxSpider => &["dxspider", "dx spider", "dx-spider"],
            Self::CcCluster => &["cc cluster", "cc-cluster", "cccluster"],
            Self::ArCluster => &["ar cluster", "ar-cluster", "arcluster"],
        }
    }
}

/// Styl poleceń węzła w ustawieniach spotów.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkimmerCommandStyle {
    /// Rozpoznanie z linii powitalnych węzła.
    #[default]
    Auto,
    DxSpider,
    CcCluster,
    ArCluster,
}

impl SkimmerCommandStyle {
    pub const ALL: [Self; 4] = [Self::Auto, Self::DxSpider, Self::CcCluster, Self::ArCluster];

    /// Oprogramowanie wybrane przez operatora; `None` dla `Auto`.
    pub const fn software(self) -> Option<NodeSoftware> {
        match self {
            Self::Auto => None,
            Self::DxSpider => Some(NodeSoftware::DxSpider),
            Self::CcCluster => Some(NodeSoftware::CcCluster),
            Self::ArCluster => Some(NodeSoftware::ArCluster),
        }
    }
}

/// Działanie do wykonania przez wywołującego.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkimmerAction {
    /// Wyślij polecenie kanałem poleceń węzła.
    Send(&'static str),
    /// Nie rozpoznano oprogramowania węzła: poproś operatora o wybór stylu.
    AskForStyle,
}

/// Jedno połączenie z węzłem.
#[derive(Debug, Clone, Default)]
struct Session {
    started_at: i64,
    /// Oprogramowanie z linii zachęty węzła (pewne).
    prompt: Option<NodeSoftware>,
    /// Oprogramowanie z tekstu powitania; `None` przy sprzecznych nazwach.
    named: Option<NodeSoftware>,
    conflicting_names: bool,
    /// Węzeł przyjął logowanie (linia zachęty albo spot).
    logged_in: bool,
    /// Powitanie się skończyło: dalsze linie nie zmieniają rozpoznania.
    welcome_over: bool,
    /// Oprogramowanie, dla którego wysłano polecenie włączające w tym połączeniu.
    enabled_for: Option<NodeSoftware>,
    asked: bool,
}

/// Uzgadnia ustawienie operatora ze stanem węzła: decyduje, kiedy i jakie polecenie wysłać.
#[derive(Debug, Clone, Default)]
pub struct SkimmerControl {
    session: Option<Session>,
    last_enabled: Option<bool>,
}

impl Session {
    fn detected(&self) -> Option<NodeSoftware> {
        self.prompt.or(self.named)
    }

    fn read(&mut self, line: &str) {
        let clean = strip_control_sequences(line);
        let line = clean.trim();
        let is_spot = crate::cluster::telnet::parse_dx_spot(line).is_some();
        if !is_spot && let Some(software) = prompt_software(line) {
            self.prompt = Some(software);
            self.logged_in = true;
            self.welcome_over = true;
            return;
        }
        if is_spot || is_prompt(line) {
            // Po zalogowaniu wystarcza jednoznaczna nazwa z powitania; bez niej czekamy
            // jeszcze na linię zachęty.
            self.logged_in = true;
            self.welcome_over = self.named.is_some();
            return;
        }
        for software in NodeSoftware::ALL {
            if software.names().iter().any(|name| names_node(line, name)) {
                self.conflicting_names |= self.named.is_some_and(|known| known != software);
                self.named = (!self.conflicting_names).then_some(software);
            }
        }
    }
}

/// Linia zachęty `ZNAK de WĘZEŁ data czas … >`.
fn is_prompt(line: &str) -> bool {
    line.ends_with('>')
        && line
            .split_whitespace()
            .nth(1)
            .is_some_and(|word| word.eq_ignore_ascii_case("de"))
}

/// Oprogramowanie z końcówki linii zachęty: `dxspider >`, `CCC >`, `arc>` / `arc6>`.
fn prompt_software(line: &str) -> Option<NodeSoftware> {
    if !is_prompt(line) {
        return None;
    }
    let last = line
        .trim_end_matches('>')
        .split_whitespace()
        .next_back()?
        .to_ascii_lowercase();
    match last.as_str() {
        "dxspider" => Some(NodeSoftware::DxSpider),
        "ccc" => Some(NodeSoftware::CcCluster),
        other => other
            .strip_prefix("arc")
            .is_some_and(|version| version.bytes().all(|b| b.is_ascii_digit()))
            .then_some(NodeSoftware::ArCluster),
    }
}

/// Czy linia zawiera nazwę jako osobne słowo (`regular cluster` to nie `AR Cluster`, a adres
/// `www.dxspider.net` niczego nie mówi o tym węźle).
fn names_node(line: &str, name: &str) -> bool {
    let line = line.to_ascii_lowercase();
    line.match_indices(name).any(|(start, found)| {
        let before = line[..start].chars().next_back();
        let after = line[start + found.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '/' | '@' | '-'))
            && !after.is_some_and(char::is_alphanumeric)
    })
}

impl SkimmerControl {
    /// Nowe połączenie: rozpoznanie zaczyna się od początku.
    pub fn connected(&mut self, now: i64) {
        self.session = Some(Session {
            started_at: now,
            ..Session::default()
        });
    }

    pub fn disconnected(&mut self) {
        self.session = None;
    }

    /// Linia odebrana z węzła.
    pub fn line(&mut self, line: &str) {
        if let Some(session) = self.session.as_mut()
            && !session.welcome_over
        {
            session.read(line);
        }
    }

    /// Czy operator właśnie wyłączył opcję (jednorazowo `true`). Opcja wyłączona od początku
    /// nie jest wyłączeniem.
    pub fn switched_off(&mut self, enabled: bool) -> bool {
        self.last_enabled.replace(enabled) == Some(true) && !enabled
    }

    /// Porównuje ustawienie ze stanem połączenia; wywoływane cyklicznie. Polecenie jest
    /// wysyłane raz na połączenie i po każdej zmianie ustawienia.
    pub fn poll(
        &mut self,
        enabled: bool,
        style: SkimmerCommandStyle,
        now: i64,
    ) -> Option<SkimmerAction> {
        let session = self.session.as_mut()?;
        if !(0..WELCOME_TIMEOUT_SECS).contains(&(now - session.started_at)) {
            session.welcome_over = true;
        }
        if !enabled {
            session.asked = false;
            return session
                .enabled_for
                .take()
                .map(|software| SkimmerAction::Send(software.disable_command()));
        }
        let ready = session.welcome_over || (session.logged_in && style.software().is_some());
        if !ready {
            return None;
        }
        let Some(software) = style.software().or_else(|| session.detected()) else {
            let ask = !session.asked;
            session.asked = true;
            return ask.then_some(SkimmerAction::AskForStyle);
        };
        (session.enabled_for.replace(software) != Some(software))
            .then_some(SkimmerAction::Send(software.enable_command()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use SkimmerCommandStyle::Auto;

    const NOW: i64 = 1_800_000_000;
    const DX_SPIDER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/banner_dx_spider.txt"
    ));
    const CC_CLUSTER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/banner_cc_cluster.txt"
    ));
    const AR_CLUSTER: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/banner_ar_cluster.txt"
    ));
    const UNKNOWN: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rbn/banner_unknown.txt"
    ));

    fn banner(fixture: &str) -> Vec<String> {
        assert!(fixture.starts_with("# SYNTHETIC"), "the origin is stated");
        fixture
            .lines()
            .filter(|line| !line.starts_with("# ") && !line.trim().is_empty())
            .map(|line| line.replace("<ESC>", "\u{1b}"))
            .collect()
    }

    fn connected(lines: &[String]) -> SkimmerControl {
        let mut control = SkimmerControl::default();
        control.connected(NOW);
        for line in lines {
            control.line(line);
        }
        control
    }

    #[test]
    fn auto_recognises_the_node_from_its_greeting_and_picks_the_command() {
        for (fixture, enable, disable) in [
            (DX_SPIDER, "SET/SKIMMER", "UNSET/SKIMMER"),
            (CC_CLUSTER, "SET/SKIMMER", "SET/NOSKIMMER"),
            (AR_CLUSTER, "SET DX FILTER", "SET DX FILTER NOT SKIMMER"),
        ] {
            let mut control = connected(&banner(fixture));
            assert_eq!(
                control.poll(true, Auto, NOW + 1),
                Some(SkimmerAction::Send(enable))
            );
            assert_eq!(control.poll(true, Auto, NOW + 2), None, "sent once");
            assert_eq!(
                control.poll(false, Auto, NOW + 3),
                Some(SkimmerAction::Send(disable))
            );
            assert_eq!(control.poll(false, Auto, NOW + 4), None, "sent once");
        }
    }

    /// Bez linii zachęty (operator może ją wyłączyć na węźle) wystarcza nazwa z powitania
    /// i pierwszy spot.
    #[test]
    fn auto_works_without_a_prompt_line() {
        for (fixture, enable) in [(DX_SPIDER, "SET/SKIMMER"), (AR_CLUSTER, "SET DX FILTER")] {
            let mut lines = banner(fixture);
            assert!(lines.pop().unwrap().ends_with('>'));
            let mut control = connected(&lines);
            assert_eq!(control.poll(true, Auto, NOW + 1), None, "still greeting");
            control.line("DX de W0TST: 14025.0 K0TST CQ 1415Z");
            assert_eq!(
                control.poll(true, Auto, NOW + 2),
                Some(SkimmerAction::Send(enable))
            );
        }
    }

    #[test]
    fn an_unknown_node_gets_no_command_and_the_operator_is_asked_once() {
        let mut control = connected(&banner(UNKNOWN));
        assert_eq!(control.poll(true, Auto, NOW + 1), None);
        assert_eq!(
            control.poll(true, Auto, NOW + WELCOME_TIMEOUT_SECS),
            Some(SkimmerAction::AskForStyle)
        );
        // Nazwa oprogramowania w późniejszym komunikacie niczego już nie zmienia.
        control.line("To ALL de W0TST: my DXSpider node is back");
        control.line("SP0TST de W0TST-6 23-Dec-2026 1200Z dxspider >");
        for later in [21, 60, 3600] {
            assert_eq!(control.poll(true, Auto, NOW + later), None);
        }
        assert_eq!(
            control.poll(false, Auto, NOW + 3601),
            None,
            "nothing to undo"
        );
        // Wybór stylu przez operatora wysyła polecenie w tym samym połączeniu.
        assert_eq!(
            control.poll(true, SkimmerCommandStyle::CcCluster, NOW + 3602),
            Some(SkimmerAction::Send("SET/SKIMMER"))
        );
    }

    #[test]
    fn conflicting_names_are_unknown_unless_the_prompt_decides() {
        let lines = [
            "Welcome to the W0TST AR-Cluster node".to_string(),
            "Linked with DXSpider and CC Cluster nodes".to_string(),
        ];
        let mut control = connected(&lines);
        assert_eq!(
            control.poll(true, Auto, NOW + 60),
            Some(SkimmerAction::AskForStyle)
        );
        let mut control = connected(&lines);
        control.line("SP0TST de W0TST 23-Dec-2026 1200Z arc6>");
        assert_eq!(
            control.poll(true, Auto, NOW + 1),
            Some(SkimmerAction::Send("SET DX FILTER"))
        );
    }

    #[test]
    fn similar_words_addresses_and_spots_do_not_name_the_node() {
        let lines = [
            "Regular cluster maintenance on Sunday",
            "Help: www.dxspider.net and mail@arcluster.org",
            "DX de W0TST: 14025.0 K0TST running DXSpider 1415Z",
            "The arc is over there >",
        ]
        .map(String::from);
        let mut control = connected(&lines);
        assert_eq!(
            control.poll(true, Auto, NOW + 60),
            Some(SkimmerAction::AskForStyle)
        );
    }

    /// Styl wybrany przez operatora czeka tylko na zalogowanie, a bez jego śladu — na koniec
    /// czasu powitania.
    #[test]
    fn a_chosen_style_is_sent_after_the_login() {
        for (style, enable) in [
            (SkimmerCommandStyle::DxSpider, "SET/SKIMMER"),
            (SkimmerCommandStyle::CcCluster, "SET/SKIMMER"),
            (SkimmerCommandStyle::ArCluster, "SET DX FILTER"),
        ] {
            let mut control = connected(&["Please enter your call:".to_string()]);
            assert_eq!(
                control.poll(true, style, NOW + 1),
                None,
                "not logged in yet"
            );
            control.line("DX de W0TST: 14025.0 K0TST CQ 1415Z");
            let send = Some(SkimmerAction::Send(enable));
            assert_eq!(control.poll(true, style, NOW + 2), send);

            let mut silent = connected(&[]);
            assert_eq!(
                silent.poll(true, style, NOW + WELCOME_TIMEOUT_SECS - 1),
                None
            );
            assert_eq!(silent.poll(true, style, NOW + WELCOME_TIMEOUT_SECS), send);
        }
    }

    #[test]
    fn every_connection_gets_the_command_again_and_no_connection_gets_none() {
        let mut control = SkimmerControl::default();
        assert_eq!(control.poll(true, Auto, NOW), None);
        control.line("SP0TST de W0TST-6 23-Dec-2026 1200Z dxspider >");
        assert_eq!(control.poll(true, Auto, NOW), None, "not connected");
        for start in [NOW, NOW + 1000] {
            control.connected(start);
            assert_eq!(control.poll(true, Auto, start), None, "a new greeting");
            control.line("SP0TST de W0TST-6 23-Dec-2026 1200Z dxspider >");
            assert_eq!(
                control.poll(true, Auto, start + 1),
                Some(SkimmerAction::Send("SET/SKIMMER"))
            );
            control.disconnected();
            assert_eq!(control.poll(false, Auto, start + 2), None);
        }
    }

    #[test]
    fn switching_off_is_reported_once_and_never_for_an_option_that_was_off() {
        let mut control = SkimmerControl::default();
        assert!(!control.switched_off(false));
        assert!(!control.switched_off(false));
        assert!(!control.switched_off(true));
        assert!(control.switched_off(false));
        assert!(!control.switched_off(false));
    }

    #[test]
    fn the_commands_are_single_telnet_lines() {
        for software in NodeSoftware::ALL {
            for command in [software.enable_command(), software.disable_command()] {
                assert!(!command.chars().any(char::is_control), "{command:?}");
                assert_eq!(
                    crate::cluster::telnet::telnet_line(command),
                    format!("{command}\r\n")
                );
            }
        }
    }
}
