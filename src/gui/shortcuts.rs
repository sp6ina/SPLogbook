// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Centralny rejestr skrótów klawiaturowych, zarządzanie kontekstem i ochrona edycji tekstu (GUI-001).

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use std::borrow::Cow;

/// Pomocnik sprawdzający czy wciśnięto klawisz modyfikatora Ctrl (Windows/Linux) lub Command (macOS).
#[inline]
pub fn is_ctrl_modifier(modifiers: &egui::Modifiers) -> bool {
    modifiers.ctrl || modifiers.command
}

/// Błąd walidacji rejestru skrótów klawiaturowych.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutConfigError {
    ConflictingBindings {
        action_a: AppAction,
        action_b: AppAction,
        shortcut: String,
    },
}

impl std::fmt::Display for ShortcutConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConflictingBindings {
                action_a,
                action_b,
                shortcut,
            } => write!(
                f,
                "shortcut binding conflict {shortcut}: {action_a:?} vs {action_b:?}"
            ),
        }
    }
}

impl std::error::Error for ShortcutConfigError {}

/// Unikalne akcje aplikacyjne wyzwalane przez skróty klawiszowe lub polecenia.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppAction {
    Undo,
    Redo,
    OpenStats,
    ToggleShortcutsHelp,
    SaveQso,
    /// Częstotliwość z pola znaku jako nadawanie w splicie (`v1.6.0`, polecenia pola znaku).
    EntrySplit,
    /// Najlepsza podpowiedź stacji do pola znaku (`v1.6.0`).
    BestSuggestion,
    /// „Na żywo” albo „Czas ręczny” w formularzu QSO.
    ToggleManualTime,
    WipeQso,
    LookupQrz,
    RefreshLog,
    SendSpot,
    /// Jawna intencja nadawania (PTT ON) — wyłącznie przez centralny dispatcher PTT (F-17).
    PttOn,
    /// Jawna intencja zakończenia nadawania (PTT OFF) — wyłącznie przez centralny dispatcher (F-17).
    PttOff,
    ToggleVoiceKeyer,
    ToggleFullscreen,
    OpenManual,
    OpenCommandPalette,
    SaveConfig,
    QuitApp,
    FocusFilter,
    NewQso,
    ToggleCluster,
    ToggleBandmap,
    ToggleWorldMap,
    ToggleCwTerminal,
    OpenProfiles,
    ExportCsv,
    ImportAdif,
    CycleTheme,
    FocusLog,
    /// Edycja aktywnej komórki tabeli dziennika (`v1.6.0` `2B`).
    EditCell,
    /// Poprawka ostatnio zapisanego QSO z pola znaku (`v1.6.0` `2B`).
    EditLastQso,
    EscapeCloseContext,
    ContestSaveQso,
    ContestWipeQso,
    /// Makro CW F1..F8 w oknie zawodów (indeks od zera).
    ContestMacro(u8),
    /// Przełączenie trybu pracy zawodów Run ↔ S&P (D-14).
    ToggleContestMode,
    PreviousWorkspacePage,
    NextWorkspacePage,
    /// Skok do potrzebnej stacji na paśmie VFO (`v1.6.0` `1C.2`).
    PreviousNeededSpot,
    NextNeededSpot,
    /// Porównanie anten: stan A ↔ B (`v1.6.0` `3B`), bez wzorcowego klawisza.
    ToggleTxState,
    /// Zatrzymanie nadawania w WSJT-X / JTDX od razu (`v1.6.0` `4A`), bez wzorcowego klawisza.
    HaltDigitalTx,
    /// Wyłączenie nadawania w WSJT-X / JTDX po trwającym komunikacie.
    FinishDigitalTx,
    /// Zawołanie stacji zaznaczonej w kolejce „Do zawołania” (`4A`), bez wzorcowego klawisza.
    CallQueued,
    /// Zawołanie następnej stacji z kolejki, której znak okno już pokazuje.
    CallNextQueued,
    FetchFromFldigi,
}

/// Jawne konteksty fokusu interfejsu użytkownika (GUI-001).
///
/// Gwarantuje, że skróty z jawnym kontraktem (np. Ctrl+W czyszczenie łączności)
/// działają wyłącznie w kontekście formularza QSO (`MainQsoEntry`, `ContestQsoEntry`),
/// a nie przenikają do innych kontrolek edycyjnych (filtry, ustawienia, asystent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActiveFocusContext {
    ModalDialog,
    ContestQsoEntry,
    MainQsoEntry,
    LogFilter,
    SettingsTextEdit,
    OperatorAssistantTextEdit,
    LogTable,
    Global,
}

impl ActiveFocusContext {
    /// Czy kontekst pozwala na wykonanie akcji czyszczenia formularza QSO (Wipe).
    #[must_use]
    pub const fn allows_qso_wipe(&self) -> bool {
        matches!(self, Self::MainQsoEntry | Self::ContestQsoEntry)
    }

    /// Konwertuje kontekst fokusu na odpowiadający kontekst skrótów klawiszowych.
    #[must_use]
    pub const fn to_shortcut_context(&self) -> ShortcutContext {
        match self {
            Self::ModalDialog => ShortcutContext::ModalDialog,
            Self::ContestQsoEntry => ShortcutContext::ContestQsoEntry,
            Self::MainQsoEntry => ShortcutContext::MainQsoEntry,
            Self::LogFilter => ShortcutContext::LogFilter,
            Self::SettingsTextEdit => ShortcutContext::SettingsTextEdit,
            Self::OperatorAssistantTextEdit => ShortcutContext::OperatorAssistantTextEdit,
            Self::LogTable => ShortcutContext::LogTable,
            Self::Global => ShortcutContext::Global,
        }
    }
}

/// Kontekst wykonania skrótu klawiaturowego.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutContext {
    /// Globalny kontekst aplikacji (domyślny).
    Global,
    /// Modalne okno dialogowe lub popup.
    ModalDialog,
    /// Edycja łączności w oknie zawodów.
    ContestQsoEntry,
    /// Edycja w głównym formularzu łączności (QSO Entry).
    MainQsoEntry,
    /// Pole tekstowe filtra dziennika.
    LogFilter,
    /// Edycja tekstu w oknach ustawień i konfiguracji.
    SettingsTextEdit,
    /// Edycja tekstu w terminalu CW lub notatkach asystenta operatora.
    OperatorAssistantTextEdit,
    /// Tabela łączności dziennika.
    LogTable,
    /// Alias wsteczny dla formularza łączności.
    QsoEntry,
    /// Alias wsteczny dla okna zawodów.
    Contest,
    /// Pole edycji tekstu w dowolnym oknie.
    TextEditing,
}

/// Zasady postępowania w przypadku kolizji z aktywną edycją tekstu w `TextEdit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictPolicy {
    /// Skrót jest bezwzględnie blokowany, gdy kursor znajduje się w polu tekstowym
    /// (np. pojedyncze litery, cyfry, spacja, strzałki, Backspace, Delete).
    BlockWhenTextEditing,
    /// Skrót jest dozwolony podczas edycji tekstu, jeśli posiada jawny kontrakt
    /// (np. Ctrl+W czyszczenie formularza, Ctrl+L zapis, klawisze funkcyjne F1–F12).
    AllowInTextEditing,
    /// Standardowe skróty edytora tekstowego delegowane bezpośrednio do widgetu
    /// (np. Ctrl+C kopiuj, Ctrl+V wklej, Ctrl+X wytnij, Ctrl+A zaznacz wszystko).
    PassThroughToWidget,
}

/// Polityka obsługi powtarzania klawisza (repeat events).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatPolicy {
    /// Pojedyncze wyzwolenie — ponawianie klawisza przy przytrzymaniu jest ignorowane
    /// (wymagane dla PTT, Voice Keyer i zapisu QSO).
    SingleTrigger,
    /// Dozwolone powtarzanie akcji (np. przewijanie listy strzałkami).
    AllowRepeat,
}

/// Polityka dopasowania modyfikatorów (F-17).
///
/// Domyślna semantyka egui (`matches_logically`) **ignoruje** dodatkowe `Shift` i `Alt`, więc
/// kombinacja `Ctrl+F7` pasuje również do `Ctrl+Shift+F7` i `Ctrl+Alt+F7`. Dla skrótów
/// wysokiego ryzyka wymagane jest dopasowanie dokładne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierPolicy {
    /// Semantyka egui 0.36.2: dodatkowe `Shift`/`Alt` są ignorowane.
    Logical,
    /// Wymagane dokładnie te modyfikatory (`Modifiers::matches_exact`) i `repeat == false`.
    ExactRequired,
}

/// Polityka wykonywania skrótu przy otwartym oknie modalnym (F-17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalPolicy {
    /// Skrót działa również przy otwartym oknie modalnym (dotychczasowe zachowanie).
    Allow,
    /// Skrót jest bezwzględnie blokowany, gdy aktywne jest okno modalne.
    BlockWhenAnyModal,
}

/// Globalne skróty działające także przy otwartym oknie modalnym (`10B.1g`, `F-HIGH-09`):
/// pełny ekran, wyjście, paleta poleceń oraz okna pomocy (tylko do odczytu; ten sam klawisz je
/// zamyka). `Esc` ma własny kontekst `ModalDialog`. Każdy inny skrót globalny jest blokowany:
/// zmienia dane lub widok schowany za oknem albo otwiera nad nim następne.
pub const MODAL_SAFE_ACTIONS: &[AppAction] = &[
    AppAction::ToggleFullscreen,
    AppAction::QuitApp,
    AppAction::OpenCommandPalette,
    AppAction::ToggleShortcutsHelp,
    AppAction::OpenManual,
];

/// Bramki wejściowe wymagane przez skróty wysokiego ryzyka (F-17).
///
/// Wszystkie pola są wyliczane raz na klatkę z wiarygodnego API egui 0.36.2
/// (`Context::egui_wants_keyboard_input`, `Context::text_edit_focused`, `InputState::focused`)
/// oraz z deterministycznie wykrytego stanu IME i modali.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShortcutGates {
    /// Aktywne pole tekstowe albo framework żąda wejścia klawiatury.
    pub text_editing: bool,
    /// Trwa kompozycja IME (lub w tej klatce wystąpiło jakiekolwiek zdarzenie IME).
    pub ime_composing: bool,
    /// Okno aplikacji ma fokus systemowy.
    pub window_focused: bool,
    /// Otwarte jest okno modalne blokujące akcje globalne.
    pub modal_open: bool,
}

impl ShortcutGates {
    /// Wszystkie bramki zamknięte — używane wyłącznie wtedy, gdy nie da się ich odczytać.
    #[must_use]
    pub const fn fail_closed() -> Self {
        Self {
            text_editing: true,
            ime_composing: true,
            window_focused: false,
            modal_open: true,
        }
    }
}

/// Definicja powiązania klawiaturowego.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutBinding {
    pub action: AppAction,
    pub shortcut: KeyboardShortcut,
    pub context: ShortcutContext,
    pub priority: u8,
    pub conflict_policy: ConflictPolicy,
    pub repeat_policy: RepeatPolicy,
    pub modifier_policy: ModifierPolicy,
    pub modal_policy: ModalPolicy,
    pub enabled: bool,
    pub label: Cow<'static, str>,
    pub description: &'static str,
}

impl ShortcutBinding {
    #[must_use]
    pub const fn new(
        action: AppAction,
        shortcut: KeyboardShortcut,
        context: ShortcutContext,
        priority: u8,
        conflict_policy: ConflictPolicy,
        repeat_policy: RepeatPolicy,
        label: &'static str,
        description: &'static str,
    ) -> Self {
        Self {
            action,
            shortcut,
            context,
            priority,
            conflict_policy,
            repeat_policy,
            modifier_policy: ModifierPolicy::Logical,
            modal_policy: ModalPolicy::Allow,
            enabled: true,
            label: Cow::Borrowed(label),
            description,
        }
    }

    /// Wymaga dokładnego dopasowania modyfikatorów i odrzuca powtórzenia klawisza (F-17).
    #[must_use]
    pub const fn with_exact_modifiers(mut self) -> Self {
        self.modifier_policy = ModifierPolicy::ExactRequired;
        self
    }

    /// Blokuje skrót przy otwartym oknie modalnym (F-17).
    #[must_use]
    pub const fn blocked_when_modal(mut self) -> Self {
        self.modal_policy = ModalPolicy::BlockWhenAnyModal;
        self
    }
}

/// Wykrywa pojedyncze, niepowtórzone naciśnięcie o **dokładnie** podanych modyfikatorach
/// i konsumuje je (F-17).
///
/// Semantyka jest ostrożniejsza od [`egui::InputState::consume_shortcut`]:
/// * `Matches` wyłącznie `Event::Key` z `pressed == true` (release nigdy nie wyzwala akcji),
/// * odrzuca `repeat == true` (autorepeat nie generuje nowych intencji),
/// * wymaga `Modifiers::matches_exact`, więc dodatkowy `Shift`/`Alt`/`Super` nie pasuje,
/// * usuwa dopasowane zdarzenie z buforu klatki, więc to samo zdarzenie nie może zostać
///   obsłużone drugi raz.
fn consume_exact_press(state: &mut egui::InputState, shortcut: KeyboardShortcut) -> bool {
    let expected_modifiers = shortcut.modifiers;
    let expected_key = shortcut.logical_key;
    let mut consumed = false;
    state.events.retain(|event| {
        let is_match = matches!(
            event,
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if *key == expected_key && modifiers.matches_exact(expected_modifiers)
        );
        consumed |= is_match;
        !is_match
    });
    consumed
}

/// Liczba wymaganych modyfikatorów skrótu; Ctrl/Cmd liczy się raz (H-11).
fn required_modifier_count(modifiers: Modifiers) -> u8 {
    u8::from(modifiers.alt)
        + u8::from(modifiers.shift)
        + u8::from(modifiers.ctrl || modifiers.command || modifiers.mac_cmd)
}

/// Centralny rejestr skrótów klawiaturowych aplikacji.
#[derive(Debug, Clone)]
pub struct ShortcutRegistry {
    bindings: Vec<ShortcutBinding>,
}

impl Default for ShortcutRegistry {
    fn default() -> Self {
        Self::new_standard()
    }
}

impl ShortcutRegistry {
    /// Tworzy nowy, pusty rejestr skrótów.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bindings: Vec::new(),
        }
    }

    /// Kanoniczny rejestr budowany raz na proces (STAGE-V141 #2, P-11). Pętla klatki i okno
    /// pomocy korzystają z tej samej instancji zamiast budować rejestr w każdej klatce.
    #[must_use]
    pub fn standard() -> &'static Self {
        static STANDARD: std::sync::LazyLock<ShortcutRegistry> =
            std::sync::LazyLock::new(ShortcutRegistry::new_standard);
        &STANDARD
    }

    /// Tworzy kanoniczny rejestr ze wszystkimi standardowymi powiązaniami SPLogbook.
    #[must_use]
    pub fn new_standard() -> Self {
        let mut r = Self::new();
        r.register_canonical_shortcuts();
        for binding in &mut r.bindings {
            if binding.context == ShortcutContext::Global
                && !MODAL_SAFE_ACTIONS.contains(&binding.action)
            {
                binding.modal_policy = ModalPolicy::BlockWhenAnyModal;
            }
        }
        r
    }

    /// Rejestruje powiązanie w rejestrze.
    pub fn register(&mut self, binding: ShortcutBinding) {
        self.bindings.push(binding);
    }

    /// Zwraca wszystkie zarejestrowane powiązania.
    #[must_use]
    pub fn bindings(&self) -> &[ShortcutBinding] {
        &self.bindings
    }

    /// Wyszukuje czytelną etykietę dla danej akcji w kontekście globalnym lub lokalnym.
    #[must_use]
    pub fn label_for_action(&self, action: AppAction) -> Option<&str> {
        self.bindings
            .iter()
            .find(|b| b.action == action && b.enabled)
            .map(|b| b.label.as_ref())
    }

    /// Sprawdza czy w rejestrze istnieją aktywne zduplikowane powiązania dla tego samego kontekstu i skrótu.
    #[must_use]
    pub fn find_conflicts(&self) -> Vec<(&ShortcutBinding, &ShortcutBinding)> {
        let mut conflicts = Vec::new();
        for i in 0..self.bindings.len() {
            for j in (i + 1)..self.bindings.len() {
                let a = &self.bindings[i];
                let b = &self.bindings[j];
                if a.enabled
                    && b.enabled
                    && a.context == b.context
                    && a.shortcut == b.shortcut
                    && a.priority == b.priority
                {
                    conflicts.push((a, b));
                }
            }
        }
        conflicts
    }

    /// Weryfikuje czy w rejestrze skrótów nie występują konflikty.
    pub fn validate(&self) -> Result<(), ShortcutConfigError> {
        let conflicts = self.find_conflicts();
        if let Some((a, b)) = conflicts.first() {
            return Err(ShortcutConfigError::ConflictingBindings {
                action_a: a.action,
                action_b: b.action,
                shortcut: a.label.to_string(),
            });
        }
        Ok(())
    }

    /// Deterministycznie rozwiązuje akcję klawiaturową na podstawie wejścia egui, aktywnego kontekstu
    /// oraz stanu bramek wejściowych (fokus tekstowy, IME, fokus okna, modal).
    ///
    /// Jeśli znaleziono pasującą regułę, skrót jest konsumowany z bufora egui (aby uniknąć podwójnego
    /// wykonania w innych widokach) i zwracana jest skojarzona [`AppAction`].
    ///
    /// Skróty wysokiego ryzyka (F-17, PTT) wymagają **wszystkich** bramek otwartych, dokładnego
    /// dopasowania modyfikatorów i niepowtórzonego naciśnięcia. Bramka, której nie da się odczytać,
    /// jest traktowana jako zamknięta ([`ShortcutGates::fail_closed`]).
    pub fn resolve(
        &self,
        ctx: &egui::Context,
        current_context: ShortcutContext,
        gates: &ShortcutGates,
    ) -> Option<AppAction> {
        self.resolve_if(ctx, current_context, gates, |_| true)
    }

    /// Czy w tej klatce wciśnięto skrót PTT OFF; klawisz jest wtedy zużyty. Działa mimo otwartego
    /// okna, ale tylko z fokusem okna aplikacji i bez kompozycji IME. Włączyć nadawania nie umie.
    pub fn take_ptt_off(&self, ctx: &egui::Context, gates: &ShortcutGates) -> bool {
        gates.window_focused
            && !gates.ime_composing
            && self
                .bindings
                .iter()
                .filter(|binding| binding.enabled && binding.action == AppAction::PttOff)
                .any(|binding| ctx.input_mut(|i| consume_exact_press(i, binding.shortcut)))
    }

    /// Jak [`Self::resolve`], ale tylko dla akcji, które `allowed` dopuszcza. Klawisz pozostałych
    /// zostaje nieruszony.
    pub fn resolve_if(
        &self,
        ctx: &egui::Context,
        current_context: ShortcutContext,
        gates: &ShortcutGates,
        allowed: impl Fn(AppAction) -> bool,
    ) -> Option<AppAction> {
        // Tabela dziennika ma fokus, ale nie jest polem tekstowym, więc skróty (np. `Ctrl+Z`)
        // w niej działają. Skróty z pełnym zestawem bramek (PTT) zostają zablokowane.
        let in_table = current_context == ShortcutContext::LogTable && !ctx.text_edit_focused();
        // Znajdź wszystkich kandydatów pasujących do bieżącego kontekstu lub kontekstu globalnego.
        let mut candidates: Vec<&ShortcutBinding> = self
            .bindings
            .iter()
            .filter(|b| b.enabled && allowed(b.action))
            .filter(|b| {
                b.context == current_context
                    || b.context == ShortcutContext::Global
                    || (b.context == ShortcutContext::QsoEntry
                        && current_context == ShortcutContext::MainQsoEntry)
                    || (b.context == ShortcutContext::Contest
                        && current_context == ShortcutContext::ContestQsoEntry)
                    || (b.context == ShortcutContext::MainQsoEntry
                        && current_context == ShortcutContext::QsoEntry)
                    || (b.context == ShortcutContext::ContestQsoEntry
                        && current_context == ShortcutContext::Contest)
            })
            .collect();

        // Skrót z dokładnie tymi modyfikatorami wygrywa z dopasowaniem logicznym: `Ctrl+L`
        // o wyższym priorytecie nie przejmuje `Ctrl+Shift+L`, które wybrał operator.
        let pressed: Vec<(Key, Modifiers)> = ctx.input(|input| {
            let keys = input.events.iter().filter_map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            });
            keys.collect()
        });
        if pressed.is_empty() {
            return None;
        }
        let exact = |b: &ShortcutBinding| {
            pressed.iter().any(|(key, modifiers)| {
                *key == b.shortcut.logical_key && modifiers.matches_exact(b.shortcut.modifiers)
            })
        };
        // Sortowanie deterministyczne: najpierw priorytet malejąco, potem więcej wymaganych
        // modyfikatorów (H-11: `Ctrl+S` dopasowuje się logicznie także do `Ctrl+Shift+S`, więc
        // bardziej szczegółowy skrót musi być sprawdzony pierwszy), na końcu kontekst lokalny
        // przed globalnym.
        candidates.sort_by(|a, b| {
            exact(b)
                .cmp(&exact(a))
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| {
                    required_modifier_count(b.shortcut.modifiers)
                        .cmp(&required_modifier_count(a.shortcut.modifiers))
                })
                .then_with(|| {
                    let a_local = a.context == current_context;
                    let b_local = b.context == current_context;
                    b_local.cmp(&a_local)
                })
        });

        for binding in candidates {
            // Ochrona edycji tekstu
            let exact = binding.modifier_policy == ModifierPolicy::ExactRequired;
            if gates.text_editing && (exact || !in_table) {
                match binding.conflict_policy {
                    ConflictPolicy::BlockWhenTextEditing => {
                        // Klawisz nie może być przechwycony podczas wpisywania tekstu
                        continue;
                    }
                    ConflictPolicy::PassThroughToWidget => {
                        // Klawisz powinien trafić do kontrolki tekstowej (np. Ctrl+C/V/Z)
                        continue;
                    }
                    ConflictPolicy::AllowInTextEditing => {
                        // Dopuszczony skrót z jawnym kontraktem
                    }
                }
            }

            // Ochrona okna modalnego (F-17): skrót wysokiego ryzyka nie działa,
            // gdy otwarte jest okno blokujące akcje globalne.
            if gates.modal_open && binding.modal_policy == ModalPolicy::BlockWhenAnyModal {
                continue;
            }

            // Ochrona fokusu okna i kompozycji IME (F-17). Wymagana wyłącznie przez skróty,
            // które jawnie przyjmują pełny zestaw bramek.
            let requires_all_gates = binding.modifier_policy == ModifierPolicy::ExactRequired;
            if requires_all_gates && (!gates.window_focused || gates.ime_composing) {
                continue;
            }

            // Sprawdzenie czy wciśnięto kombinację klawiszy z uwzględnieniem SingleTrigger
            let triggered = ctx.input_mut(|i| match binding.modifier_policy {
                ModifierPolicy::ExactRequired => consume_exact_press(i, binding.shortcut),
                ModifierPolicy::Logical => {
                    if binding.repeat_policy == RepeatPolicy::SingleTrigger {
                        let is_repeat = i.events.iter().any(|e| match e {
                            egui::Event::Key { key, repeat, .. } => {
                                *key == binding.shortcut.logical_key && *repeat
                            }
                            _ => false,
                        });
                        if is_repeat {
                            return false;
                        }
                    }
                    i.consume_shortcut(&binding.shortcut)
                }
            });
            if triggered {
                return Some(binding.action);
            }
        }

        None
    }

    /// Skróty tabeli dziennika w jej osobnym oknie, którego zdarzeń nie widzi [`Self::resolve`]:
    /// edycja komórki, cofnięcie i ponowienie.
    pub fn take_in_table(&self, ctx: &egui::Context) -> Option<AppAction> {
        let wanted = [AppAction::EditCell, AppAction::Undo, AppAction::Redo];
        let mut bindings = self
            .bindings
            .iter()
            .filter(|b| b.enabled && wanted.contains(&b.action));
        bindings
            .find(|b| ctx.input_mut(|i| consume_exact_press(i, b.shortcut)))
            .map(|b| b.action)
    }

    /// Rejestruje kanoniczne skróty klawiaturowe aplikacji SPLogbook.
    fn register_canonical_shortcuts(&mut self) {
        let ctrl = Modifiers::COMMAND;
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let none = Modifiers::NONE;

        // --- KLAWISZE FUNKCYJNE (F1–F12) — Priorytet 5, dozwolone podczas edycji ---
        self.register(ShortcutBinding::new(
            AppAction::ToggleShortcutsHelp,
            KeyboardShortcut::new(none, Key::F1),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F1",
            "Keyboard shortcuts help and list",
        ));
        self.register(ShortcutBinding::new(
            AppAction::SaveQso,
            KeyboardShortcut::new(none, Key::F2),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F2",
            "Save QSO to logbook",
        ));
        self.register(ShortcutBinding::new(
            AppAction::WipeQso,
            KeyboardShortcut::new(none, Key::F3),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F3",
            "Wipe QSO form",
        ));
        self.register(ShortcutBinding::new(
            AppAction::LookupQrz,
            KeyboardShortcut::new(none, Key::F4),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F4",
            "Lookup callsign in QRZ.com / HamQTH",
        ));
        self.register(ShortcutBinding::new(
            AppAction::RefreshLog,
            KeyboardShortcut::new(none, Key::F5),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F5",
            "Refresh logbook table",
        ));
        self.register(ShortcutBinding::new(
            AppAction::SendSpot,
            KeyboardShortcut::new(none, Key::F6),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F6",
            "Send DX spot for current frequency",
        ));
        // --- PTT (F-17): DWIEROZŁĄCZNE, JAWNE INTENCJE Z MODYFIKATOREM ---
        //
        // Pojedynczy klawisz nigdy nie uruchamia PTT. `F7` pozostaje klawiszem mnemonicznym,
        // ale wymaga jawnego modyfikatora, dokładnego dopasowania i wszystkich bramek wejściowych:
        // brak fokusu edycji tekstu, brak aktywnej kompozycji IME, fokus okna, brak modala.
        // `Ctrl+Shift+F7` (TX ON) jest celowo trudniejszy od `Ctrl+F7` (TX OFF): zatrzymanie
        // nadawania nie może być trudniejsze niż jego rozpoczęcie.
        self.register(
            ShortcutBinding::new(
                AppAction::PttOn,
                KeyboardShortcut::new(ctrl_shift, Key::F7),
                ShortcutContext::Global,
                9,
                ConflictPolicy::BlockWhenTextEditing,
                RepeatPolicy::SingleTrigger,
                "Ctrl+Shift+F7",
                "Request PTT ON (transmit) via CAT — explicit TX-intent gate",
            )
            .with_exact_modifiers()
            .blocked_when_modal(),
        );
        self.register(
            ShortcutBinding::new(
                AppAction::PttOff,
                KeyboardShortcut::new(ctrl, Key::F7),
                ShortcutContext::Global,
                8,
                // Zatrzymanie nadawania musi działać także podczas edycji tekstu.
                ConflictPolicy::AllowInTextEditing,
                RepeatPolicy::SingleTrigger,
                "Ctrl+F7",
                "Request PTT OFF (receive) via CAT",
            )
            .with_exact_modifiers()
            .blocked_when_modal(),
        );
        self.register(ShortcutBinding::new(
            AppAction::ToggleVoiceKeyer,
            KeyboardShortcut::new(none, Key::F8),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F8",
            "Open SSB Voice Keyer window",
        ));
        self.register(ShortcutBinding::new(
            AppAction::ToggleFullscreen,
            KeyboardShortcut::new(none, Key::F11),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F11",
            "Full screen",
        ));
        self.register(ShortcutBinding::new(
            AppAction::OpenManual,
            KeyboardShortcut::new(none, Key::F12),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F12",
            "Open user manual",
        ));

        // --- SKRÓTY Z KLAWISZEM CTRL DOSTĘPNE PODCZAS EDYCJI TEKSTU (Jawny kontrakt) ---
        self.register(ShortcutBinding::new(
            AppAction::WipeQso,
            KeyboardShortcut::new(ctrl, Key::W),
            ShortcutContext::MainQsoEntry,
            6,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+W",
            "Wipe QSO entry form",
        ));
        self.register(ShortcutBinding::new(
            AppAction::ContestWipeQso,
            KeyboardShortcut::new(ctrl, Key::W),
            ShortcutContext::ContestQsoEntry,
            6,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+W",
            "Wipe contest QSO entry form",
        ));
        self.register(ShortcutBinding::new(
            AppAction::SaveQso,
            KeyboardShortcut::new(ctrl, Key::L),
            ShortcutContext::Global,
            6,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+L",
            "Save current QSO to logbook",
        ));
        self.register(ShortcutBinding::new(
            AppAction::NewQso,
            KeyboardShortcut::new(ctrl, Key::N),
            ShortcutContext::Global,
            6,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+N",
            "New QSO (focus callsign)",
        ));
        self.register(ShortcutBinding::new(
            AppAction::FocusFilter,
            KeyboardShortcut::new(ctrl, Key::F),
            ShortcutContext::Global,
            6,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+F",
            "Search in logbook / advanced filter",
        ));
        self.register(ShortcutBinding::new(
            AppAction::SaveConfig,
            KeyboardShortcut::new(ctrl, Key::S),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+S",
            "Save station configuration",
        ));
        self.register(ShortcutBinding::new(
            AppAction::OpenCommandPalette,
            KeyboardShortcut::new(ctrl_shift, Key::P),
            ShortcutContext::Global,
            7,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+Shift+P",
            "Open command palette",
        ));
        self.register(ShortcutBinding::new(
            AppAction::OpenStats,
            KeyboardShortcut::new(ctrl_shift, Key::S),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+Shift+S",
            "Logbook statistics",
        ));
        // H-13: zmiana strony pulpitu za otwartym oknem dialogowym jest blokowana.
        self.register(
            ShortcutBinding::new(
                AppAction::PreviousWorkspacePage,
                KeyboardShortcut::new(ctrl, Key::PageUp),
                ShortcutContext::Global,
                5,
                ConflictPolicy::AllowInTextEditing,
                RepeatPolicy::SingleTrigger,
                "Ctrl+PgUp",
                "Previous workspace page",
            )
            .blocked_when_modal(),
        );
        self.register(
            ShortcutBinding::new(
                AppAction::NextWorkspacePage,
                KeyboardShortcut::new(ctrl, Key::PageDown),
                ShortcutContext::Global,
                5,
                ConflictPolicy::AllowInTextEditing,
                RepeatPolicy::SingleTrigger,
                "Ctrl+PgDn",
                "Next workspace page",
            )
            .blocked_when_modal(),
        );
        // `1C.2`: litera zamiast znaku interpunkcyjnego, bo ma stałe miejsce w układach
        // klawiatury; dokładne modyfikatory, bo oba kierunki różni tylko `Shift`. Działa w polu
        // znaku, do którego wraca fokus po każdym dostrojeniu.
        for (action, modifiers, label, description) in [
            (
                AppAction::NextNeededSpot,
                ctrl,
                "Ctrl+J",
                "Tune to the next needed station on the band",
            ),
            (
                AppAction::PreviousNeededSpot,
                ctrl_shift,
                "Ctrl+Shift+J",
                "Tune to the previous needed station on the band",
            ),
        ] {
            self.register(
                ShortcutBinding::new(
                    action,
                    KeyboardShortcut::new(modifiers, Key::J),
                    ShortcutContext::Global,
                    5,
                    ConflictPolicy::AllowInTextEditing,
                    RepeatPolicy::SingleTrigger,
                    label,
                    description,
                )
                .with_exact_modifiers()
                .blocked_when_modal(),
            );
        }
        self.register(ShortcutBinding::new(
            AppAction::OpenManual,
            KeyboardShortcut::new(ctrl, Key::H),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+H",
            "Help and user manual",
        ));
        self.register(ShortcutBinding::new(
            AppAction::QuitApp,
            KeyboardShortcut::new(ctrl, Key::Q),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+Q",
            "Exit SPLogbook",
        ));

        // --- SKRÓTY BLOKOWANE PODCZAS EDYCJI TEKSTU (Ochrona przed przypadkowym wywołaniem) ---
        self.register(ShortcutBinding::new(
            AppAction::ToggleCluster,
            KeyboardShortcut::new(ctrl, Key::D),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+D",
            "Open DX Cluster panel",
        ));
        self.register(ShortcutBinding::new(
            AppAction::ToggleBandmap,
            KeyboardShortcut::new(ctrl, Key::B),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+B",
            "Open Band Map panel",
        ));
        self.register(ShortcutBinding::new(
            AppAction::ToggleWorldMap,
            KeyboardShortcut::new(ctrl, Key::M),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+M",
            "Open world map",
        ));
        self.register(ShortcutBinding::new(
            AppAction::ToggleCwTerminal,
            KeyboardShortcut::new(ctrl, Key::K),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+K",
            "Open CW terminal",
        ));
        self.register(ShortcutBinding::new(
            AppAction::OpenProfiles,
            KeyboardShortcut::new(ctrl, Key::P),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+P",
            "Manage station profiles",
        ));
        self.register(ShortcutBinding::new(
            AppAction::ExportCsv,
            KeyboardShortcut::new(ctrl, Key::E),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+E",
            "Export to CSV file",
        ));
        self.register(ShortcutBinding::new(
            AppAction::ImportAdif,
            KeyboardShortcut::new(ctrl, Key::I),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+I",
            "Import QSOs from ADIF",
        ));
        self.register(ShortcutBinding::new(
            AppAction::CycleTheme,
            KeyboardShortcut::new(ctrl, Key::T),
            ShortcutContext::Global,
            3,
            ConflictPolicy::BlockWhenTextEditing,
            RepeatPolicy::SingleTrigger,
            "Ctrl+T",
            "Toggle color theme",
        ));

        // --- SKRÓTY EDYTORA TEKSTU (PassThrough) ---
        self.register(ShortcutBinding::new(
            AppAction::Undo,
            KeyboardShortcut::new(ctrl, Key::Z),
            ShortcutContext::Global,
            4,
            ConflictPolicy::PassThroughToWidget,
            RepeatPolicy::SingleTrigger,
            "Ctrl+Z",
            "Undo",
        ));
        self.register(ShortcutBinding::new(
            AppAction::Redo,
            KeyboardShortcut::new(ctrl, Key::Y),
            ShortcutContext::Global,
            4,
            ConflictPolicy::PassThroughToWidget,
            RepeatPolicy::SingleTrigger,
            "Ctrl+Y",
            "Redo",
        ));

        // --- TABELA DZIENNIKA (`v1.6.0` `2B`) ---
        self.register(ShortcutBinding::new(
            AppAction::EditCell,
            KeyboardShortcut::new(none, Key::F2),
            ShortcutContext::LogTable,
            10,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F2",
            "Edit the active cell of the log table",
        ));
        self.register(
            ShortcutBinding::new(
                AppAction::FocusLog,
                KeyboardShortcut::new(ctrl_shift, Key::L),
                ShortcutContext::Global,
                7,
                ConflictPolicy::AllowInTextEditing,
                RepeatPolicy::SingleTrigger,
                "Ctrl+Shift+L",
                "Go to the log table",
            )
            .with_exact_modifiers()
            .blocked_when_modal(),
        );
        for context in [
            ShortcutContext::MainQsoEntry,
            ShortcutContext::ContestQsoEntry,
        ] {
            self.register(
                ShortcutBinding::new(
                    AppAction::EditLastQso,
                    KeyboardShortcut::new(ctrl, Key::O),
                    context,
                    11,
                    ConflictPolicy::AllowInTextEditing,
                    RepeatPolicy::SingleTrigger,
                    "Ctrl+O",
                    "Correct the last QSO",
                )
                .with_exact_modifiers()
                .blocked_when_modal(),
            );
        }

        // --- KONTEKST ZAWODÓW (Contest Window) — Priorytet 10 ---
        // D1: Enter z ESM nadaje CW przez klucz — przy otwartym oknie modalnym nie działa.
        self.register(
            ShortcutBinding::new(
                AppAction::ContestSaveQso,
                KeyboardShortcut::new(none, Key::Enter),
                ShortcutContext::Contest,
                10,
                ConflictPolicy::AllowInTextEditing,
                RepeatPolicy::SingleTrigger,
                "Enter",
                "Save contest QSO",
            )
            .blocked_when_modal(),
        );
        self.register(
            ShortcutBinding::new(
                AppAction::ToggleManualTime,
                KeyboardShortcut::new(ctrl | egui::Modifiers::SHIFT, Key::T),
                ShortcutContext::Global,
                6,
                ConflictPolicy::AllowInTextEditing,
                RepeatPolicy::SingleTrigger,
                "Ctrl+Shift+T",
                "Switch the QSO form between live and manual time",
            )
            .with_exact_modifiers()
            .blocked_when_modal(),
        );
        // `Alt+Y` nie jest wolne: na macOS `Option+Y` wpisuje do pola znak `¥`.
        for context in [
            ShortcutContext::MainQsoEntry,
            ShortcutContext::ContestQsoEntry,
        ] {
            self.register(
                ShortcutBinding::new(
                    AppAction::BestSuggestion,
                    KeyboardShortcut::new(ctrl, Key::G),
                    context,
                    11,
                    ConflictPolicy::AllowInTextEditing,
                    RepeatPolicy::SingleTrigger,
                    "Ctrl+G",
                    "Insert the best callsign suggestion",
                )
                .with_exact_modifiers()
                .blocked_when_modal(),
            );
        }
        // Polecenia pola znaku: `Ctrl+Enter` stroi tylko VFO nadawczy, niczego nie nadaje.
        for context in [
            ShortcutContext::MainQsoEntry,
            ShortcutContext::ContestQsoEntry,
        ] {
            self.register(
                ShortcutBinding::new(
                    AppAction::EntrySplit,
                    KeyboardShortcut::new(ctrl, Key::Enter),
                    context,
                    11,
                    ConflictPolicy::AllowInTextEditing,
                    RepeatPolicy::SingleTrigger,
                    "Ctrl+Enter",
                    "Use the typed frequency as the split transmit frequency",
                )
                .with_exact_modifiers()
                .blocked_when_modal(),
            );
        }
        self.register(ShortcutBinding::new(
            AppAction::ContestWipeQso,
            KeyboardShortcut::new(none, Key::Escape),
            ShortcutContext::Contest,
            10,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Esc",
            "Wipe contest fields",
        ));

        // D-14: Ctrl+R przełącza Run ↔ S&P. Zmienia sekwencję ESM (co nadaje Enter), więc
        // przy otwartym oknie modalnym nie działa — jak Enter i makra zawodów.
        self.register(
            ShortcutBinding::new(
                AppAction::ToggleContestMode,
                KeyboardShortcut::new(ctrl, Key::R),
                ShortcutContext::Contest,
                10,
                ConflictPolicy::AllowInTextEditing,
                RepeatPolicy::SingleTrigger,
                "Ctrl+R",
                "Toggle contest Run / S&P",
            )
            .blocked_when_modal(),
        );

        // F1..F8 w oknie zawodów nadają makra CW (jak w loggerach zawodniczych);
        // priorytet 10 wyprzedza globalne znaczenie tych klawiszy. F7 jest zarezerwowany
        // dla intencji PTT (F-17), więc makro F7 jest dostępne tylko przyciskiem.
        let macro_keys = [
            (Key::F1, "F1", "Send contest macro F1 (CQ)"),
            (Key::F2, "F2", "Send contest macro F2 (exchange)"),
            (Key::F3, "F3", "Send contest macro F3 (TU)"),
            (Key::F4, "F4", "Send contest macro F4 (my call)"),
            (Key::F5, "F5", "Send contest macro F5"),
            (Key::F6, "F6", "Send contest macro F6"),
            (Key::F8, "F8", "Send contest macro F8"),
        ];
        for (key, label, description) in macro_keys {
            let index = label[1..].parse::<u8>().unwrap_or(1) - 1;
            // D1: makro nadaje CW przez klucz — przy otwartym oknie modalnym nic nie nadaje.
            self.register(
                ShortcutBinding::new(
                    AppAction::ContestMacro(index),
                    KeyboardShortcut::new(none, key),
                    ShortcutContext::Contest,
                    10,
                    ConflictPolicy::AllowInTextEditing,
                    RepeatPolicy::SingleTrigger,
                    label,
                    description,
                )
                .blocked_when_modal(),
            );
        }

        // --- KONTEKST MODALNY I ESCAPE ZAMYKAJĄCY ---
        self.register(ShortcutBinding::new(
            AppAction::EscapeCloseContext,
            KeyboardShortcut::new(none, Key::Escape),
            ShortcutContext::ModalDialog,
            10,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "Esc",
            "Close active modal dialog",
        ));
    }
}

/// Grupa skrótów w oknie pomocy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HelpSection {
    Logging,
    Transceiver,
    Contest,
    Tools,
}

impl HelpSection {
    pub const ALL: [Self; 4] = [Self::Logging, Self::Transceiver, Self::Contest, Self::Tools];
}

impl AppAction {
    /// Grupa, w której okno pomocy pokazuje skrót tej akcji.
    pub const fn help_section(self) -> HelpSection {
        match self {
            Self::SaveQso
            | Self::WipeQso
            | Self::NewQso
            | Self::LookupQrz
            | Self::RefreshLog
            | Self::FocusFilter
            | Self::FocusLog
            | Self::EditCell
            | Self::EditLastQso
            | Self::ToggleManualTime
            | Self::Undo
            | Self::Redo
            | Self::SaveConfig
            | Self::ImportAdif
            | Self::ExportCsv => HelpSection::Logging,
            Self::SendSpot
            | Self::EntrySplit
            | Self::BestSuggestion
            | Self::PttOn
            | Self::PttOff
            | Self::ToggleVoiceKeyer
            | Self::ToggleCwTerminal
            | Self::ToggleCluster
            | Self::ToggleBandmap
            | Self::ToggleWorldMap
            | Self::PreviousNeededSpot
            | Self::NextNeededSpot
            | Self::ToggleTxState
            | Self::HaltDigitalTx
            | Self::FinishDigitalTx
            | Self::CallQueued
            | Self::CallNextQueued
            | Self::FetchFromFldigi => HelpSection::Transceiver,
            Self::ContestSaveQso
            | Self::ContestWipeQso
            | Self::ContestMacro(_)
            | Self::ToggleContestMode => HelpSection::Contest,
            _ => HelpSection::Tools,
        }
    }
}

/// Wiersze okna pomocy wyliczone z zarejestrowanych skrótów, więc pomoc nie rozjeżdża
/// się z działaniem klawiszy. Każda akcja ma jeden wiersz ze wszystkimi swoimi klawiszami;
/// makra zawodów F1–F8 tworzą jeden wiersz.
pub fn help_rows(registry: &ShortcutRegistry) -> Vec<(HelpSection, AppAction, String)> {
    let mut rows: Vec<(HelpSection, AppAction, Vec<&str>)> = Vec::new();
    for binding in registry.bindings().iter().filter(|b| b.enabled) {
        let action = match binding.action {
            AppAction::ContestMacro(_) => AppAction::ContestMacro(0),
            other => other,
        };
        if let Some(row) = rows.iter_mut().find(|(_, a, _)| *a == action) {
            if !row.2.contains(&binding.label.as_ref()) {
                row.2.push(binding.label.as_ref());
            }
        } else {
            rows.push((action.help_section(), action, vec![binding.label.as_ref()]));
        }
    }
    rows.into_iter()
        .map(|(section, action, labels)| (section, action, labels.join(" / ")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// STAGE-V141 #2 (P-11): one shared standard registry, identical to a freshly built one.
    #[test]
    fn v141_standard_registry_is_built_once_and_matches_new_standard() {
        let first = ShortcutRegistry::standard();
        assert!(std::ptr::eq(first, ShortcutRegistry::standard()));
        assert_eq!(
            help_rows(first),
            help_rows(&ShortcutRegistry::new_standard()),
            "the shared registry has the standard bindings"
        );
        assert_eq!(
            first.bindings().len(),
            ShortcutRegistry::new_standard().bindings().len()
        );
    }

    #[test]
    fn shortcut_registry_has_no_duplicate_active_bindings() {
        let registry = ShortcutRegistry::default();
        let conflicts = registry.find_conflicts();
        assert!(
            conflicts.is_empty(),
            "Found conflicting active shortcut bindings: {conflicts:?}"
        );
    }

    #[test]
    fn shortcut_resolution_is_deterministic() {
        let registry = ShortcutRegistry::default();
        let label1 = registry.label_for_action(AppAction::SaveQso);
        let label2 = registry.label_for_action(AppAction::SaveQso);
        assert_eq!(label1, label2);
        assert_eq!(label1, Some("F2"));
    }

    #[test]
    fn local_shortcut_precedes_global_when_documented() {
        let registry = ShortcutRegistry::default();
        let contest_bindings: Vec<&ShortcutBinding> = registry
            .bindings()
            .iter()
            .filter(|b| b.context == ShortcutContext::Contest)
            .collect();
        assert!(
            !contest_bindings.is_empty(),
            "Contest bindings must be registered"
        );
        for b in contest_bindings {
            assert!(
                b.priority > 5,
                "Local contest binding priority must exceed global priority"
            );
        }
    }

    #[test]
    fn disabled_action_does_not_consume_shortcut() {
        let mut registry = ShortcutRegistry::new();
        let mut binding = ShortcutBinding::new(
            AppAction::SaveQso,
            KeyboardShortcut::new(Modifiers::NONE, Key::F2),
            ShortcutContext::Global,
            5,
            ConflictPolicy::AllowInTextEditing,
            RepeatPolicy::SingleTrigger,
            "F2",
            "Save QSO",
        );
        binding.enabled = false;
        registry.register(binding);

        let ctx = egui::Context::default();
        let gates = ShortcutGates {
            window_focused: true,
            ..ShortcutGates::fail_closed()
        };
        let action = registry.resolve(&ctx, ShortcutContext::Global, &gates);
        assert_eq!(action, None);
    }

    /// Bramki w pełni otwarte, bez modala, bez edycji tekstu i bez IME, z fokusem okna.
    fn open_gates() -> ShortcutGates {
        ShortcutGates {
            text_editing: false,
            ime_composing: false,
            window_focused: true,
            modal_open: false,
        }
    }

    /// Buduje wejście egui z jednym zdarzeniem klawiatury.
    ///
    /// Uwaga: egui 0.36.2 sam wylicza flagę `repeat` z `keys_down`
    /// (`egui-0.36.2/src/input_state/mod.rs:400-414`), więc podana wartość jest tylko
    /// wartością wejściową — powtórzenie klawisza odtwarza się dwiema klatkami.
    fn raw_with_key(key: Key, modifiers: Modifiers, pressed: bool, repeat: bool) -> egui::RawInput {
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers,
        });
        raw
    }

    /// Buduje kontekst egui z jedną rozpoczętą klatką i jednym zdarzeniem klawiatury.
    fn ctx_with_key(key: Key, modifiers: Modifiers, pressed: bool, repeat: bool) -> egui::Context {
        let ctx = egui::Context::default();
        ctx.begin_pass(raw_with_key(key, modifiers, pressed, repeat));
        ctx
    }

    #[test]
    fn shortcut_label_matches_registered_binding() {
        let registry = ShortcutRegistry::default();
        assert_eq!(registry.label_for_action(AppAction::WipeQso), Some("F3"));
        assert_eq!(
            registry.label_for_action(AppAction::SaveConfig),
            Some("Ctrl+S")
        );
        assert_eq!(
            registry.label_for_action(AppAction::OpenManual),
            Some("F12")
        );
        assert_eq!(
            registry.label_for_action(AppAction::PttOn),
            Some("Ctrl+Shift+F7")
        );
        assert_eq!(
            registry.label_for_action(AppAction::PttOff),
            Some("Ctrl+F7")
        );
    }

    #[test]
    fn help_rows_follow_the_registered_shortcuts() {
        let registry = ShortcutRegistry::default();
        let rows = help_rows(&registry);
        let keys_of = |action: AppAction| {
            rows.iter()
                .find(|(_, a, _)| *a == action)
                .map(|(_, _, keys)| keys.clone())
                .unwrap_or_default()
        };
        assert_eq!(keys_of(AppAction::SaveQso), "F2 / Ctrl+L");
        assert_eq!(keys_of(AppAction::NextWorkspacePage), "Ctrl+PgDn");
        assert_eq!(keys_of(AppAction::OpenProfiles), "Ctrl+P");
        assert!(keys_of(AppAction::ContestMacro(0)).starts_with("F1 / F2"));
        // Każdy aktywny skrót ma swój wiersz.
        for binding in registry.bindings().iter().filter(|b| b.enabled) {
            let action = match binding.action {
                AppAction::ContestMacro(_) => AppAction::ContestMacro(0),
                other => other,
            };
            assert!(
                keys_of(action).split(" / ").any(|k| k == binding.label),
                "{:?} {}",
                binding.action,
                binding.label
            );
        }
        let actions: Vec<AppAction> = rows.iter().map(|(_, a, _)| *a).collect();
        let mut unique = actions.clone();
        unique.dedup();
        assert_eq!(unique.len(), actions.len(), "akcja tylko raz");
    }

    #[test]
    fn typing_callsign_does_not_trigger_global_shortcuts() {
        let registry = ShortcutRegistry::default();
        let binding = registry
            .bindings()
            .iter()
            .find(|b| b.action == AppAction::ToggleCluster)
            .expect("Ctrl+D binding must exist");
        assert_eq!(
            binding.conflict_policy,
            ConflictPolicy::BlockWhenTextEditing
        );
    }

    #[test]
    fn typing_exchange_does_not_switch_active_rig() {
        let registry = ShortcutRegistry::default();
        // Number keys (1, 2) have no global shortcut registered
        let has_digit_shortcuts = registry.bindings().iter().any(|b| {
            matches!(
                b.shortcut.logical_key,
                Key::Num1 | Key::Num2 | Key::Num3 | Key::Num4 | Key::Num5
            )
        });
        assert!(
            !has_digit_shortcuts,
            "Digits must never be registered as global shortcuts"
        );
    }

    #[test]
    fn space_in_text_field_does_not_trigger_ptt() {
        let registry = ShortcutRegistry::default();
        let ptt_binding = registry
            .bindings()
            .iter()
            .find(|b| b.action == AppAction::PttOn)
            .expect("PTT binding must exist");
        // PTT uses a modified F7, never Space
        assert_eq!(ptt_binding.shortcut.logical_key, Key::F7);
        assert_ne!(ptt_binding.shortcut.logical_key, Key::Space);
    }

    #[test]
    fn backspace_in_text_field_does_not_navigate() {
        let registry = ShortcutRegistry::default();
        let has_backspace = registry
            .bindings()
            .iter()
            .any(|b| b.shortcut.logical_key == Key::Backspace);
        assert!(
            !has_backspace,
            "Backspace must never be captured by shortcut registry"
        );
    }

    #[test]
    fn arrow_keys_edit_text_without_changing_radio() {
        let registry = ShortcutRegistry::default();
        let has_arrows = registry.bindings().iter().any(|b| {
            matches!(
                b.shortcut.logical_key,
                Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
            )
        });
        assert!(
            !has_arrows,
            "Arrow keys must not be captured globally as radio change shortcuts"
        );
    }

    #[test]
    fn ctrl_c_remains_copy_in_text_field() {
        let registry = ShortcutRegistry::default();
        let has_ctrl_c = registry
            .bindings()
            .iter()
            .any(|b| b.shortcut.modifiers.command && b.shortcut.logical_key == Key::C);
        assert!(
            !has_ctrl_c,
            "Ctrl+C must never be overridden by application shortcut registry"
        );
    }

    #[test]
    fn ctrl_v_remains_paste_in_text_field() {
        let registry = ShortcutRegistry::default();
        let has_ctrl_v = registry
            .bindings()
            .iter()
            .any(|b| b.shortcut.modifiers.command && b.shortcut.logical_key == Key::V);
        assert!(
            !has_ctrl_v,
            "Ctrl+V must never be overridden by application shortcut registry"
        );
    }

    #[test]
    fn escape_closes_nearest_context_only() {
        let registry = ShortcutRegistry::default();
        let modal_escape = registry
            .bindings()
            .iter()
            .find(|b| b.action == AppAction::EscapeCloseContext);
        assert!(modal_escape.is_some());
        assert_eq!(modal_escape.unwrap().context, ShortcutContext::ModalDialog);

        let contest_escape = registry.bindings().iter().find(|b| {
            b.action == AppAction::ContestWipeQso && b.shortcut.logical_key == Key::Escape
        });
        assert!(contest_escape.is_some());
        assert_eq!(contest_escape.unwrap().context, ShortcutContext::Contest);
    }

    // ======================================================================================
    // F-17 — PTT interaction, keyboard gating and release control
    // ======================================================================================

    /// Zwraca powiązanie PTT dla wskazanej akcji.
    fn ptt_binding(registry: &ShortcutRegistry, action: AppAction) -> &ShortcutBinding {
        registry
            .bindings()
            .iter()
            .find(|b| b.action == action)
            .expect("PTT binding must exist")
    }

    /// Wszystkie akcje PTT (dokładnie dwie: ON i OFF).
    fn ptt_actions() -> [AppAction; 2] {
        [AppAction::PttOn, AppAction::PttOff]
    }

    #[test]
    fn f17_ptt_is_never_a_single_key() {
        let registry = ShortcutRegistry::default();
        let ctrl = Modifiers::COMMAND;
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);

        let on = ptt_binding(&registry, AppAction::PttOn);
        assert_eq!(
            on.shortcut.modifiers, ctrl_shift,
            "PTT ON must require Ctrl+Shift — a single key is forbidden"
        );

        let off = ptt_binding(&registry, AppAction::PttOff);
        assert_eq!(
            off.shortcut.modifiers, ctrl,
            "PTT OFF must require Ctrl — a single key is forbidden"
        );

        for action in ptt_actions() {
            let modifiers = ptt_binding(&registry, action).shortcut.modifiers;
            assert!(
                modifiers != Modifiers::NONE,
                "{action:?} must never be bound without a modifier"
            );
            assert!(
                !modifiers.ctrl || modifiers.command,
                "{action:?} must use the portable COMMAND modifier"
            );
        }
    }

    #[test]
    fn f17_no_single_key_binding_triggers_any_ptt_action() {
        let registry = ShortcutRegistry::default();
        for binding in registry.bindings() {
            if ptt_actions().contains(&binding.action) {
                continue;
            }
            assert!(
                binding.shortcut.logical_key != Key::F7,
                "no binding other than the two explicit PTT intents may use F7: {binding:?}"
            );
        }
    }

    #[test]
    fn f17_ptt_bindings_require_text_focus_gating() {
        let registry = ShortcutRegistry::default();
        assert_eq!(
            ptt_binding(&registry, AppAction::PttOn).conflict_policy,
            ConflictPolicy::BlockWhenTextEditing,
            "PttOn must stay blocked while a text field has focus"
        );
        assert_eq!(
            ptt_binding(&registry, AppAction::PttOff).conflict_policy,
            ConflictPolicy::AllowInTextEditing,
            "PttOff must work while a text field has focus"
        );
    }

    #[test]
    fn f_high_09_every_global_shortcut_outside_the_safe_list_is_blocked_by_a_modal() {
        let registry = ShortcutRegistry::default();
        let allowed: std::collections::HashSet<AppAction> = registry
            .bindings()
            .iter()
            .filter(|b| b.enabled && b.context == ShortcutContext::Global)
            .filter(|b| b.modal_policy == ModalPolicy::Allow)
            .map(|b| b.action)
            .collect();
        assert_eq!(allowed, MODAL_SAFE_ACTIONS.iter().copied().collect());
        for mutating in [AppAction::SaveQso, AppAction::WipeQso, AppAction::Undo] {
            assert!(!MODAL_SAFE_ACTIONS.contains(&mutating));
        }
    }

    #[test]
    fn f17_ptt_bindings_require_modal_gating() {
        let registry = ShortcutRegistry::default();
        for action in ptt_actions() {
            let binding = ptt_binding(&registry, action);
            assert_eq!(
                binding.modal_policy,
                ModalPolicy::BlockWhenAnyModal,
                "{action:?} must be blocked while a modal window is open"
            );
        }
    }

    /// D1: skróty, które nadają CW przez klucz (makra F1..F8, Enter z ESM), mają tę samą
    /// bramkę modalną F-17 co PTT.
    #[test]
    fn cw_transmitting_contest_bindings_are_blocked_while_a_modal_is_open() {
        let registry = ShortcutRegistry::default();
        let cw_bindings: Vec<&ShortcutBinding> = registry
            .bindings()
            .iter()
            .filter(|b| {
                matches!(
                    b.action,
                    AppAction::ContestMacro(_) | AppAction::ContestSaveQso
                )
            })
            .collect();
        assert!(cw_bindings.len() >= 8, "{cw_bindings:?}");
        for binding in cw_bindings {
            assert_eq!(
                binding.modal_policy,
                ModalPolicy::BlockWhenAnyModal,
                "{:?} transmits CW and must be blocked while a modal window is open",
                binding.action
            );
        }
    }

    #[test]
    fn f17_ptt_bindings_require_exact_modifiers_and_single_trigger() {
        let registry = ShortcutRegistry::default();
        for action in ptt_actions() {
            let binding = ptt_binding(&registry, action);
            assert_eq!(
                binding.modifier_policy,
                ModifierPolicy::ExactRequired,
                "{action:?} must reject extra modifiers"
            );
            assert_eq!(
                binding.repeat_policy,
                RepeatPolicy::SingleTrigger,
                "{action:?} must ignore key repeat"
            );
        }
    }

    #[test]
    fn f17_bare_f7_does_not_resolve_to_ptt() {
        let registry = ShortcutRegistry::default();
        let ctx = ctx_with_key(Key::F7, Modifiers::NONE, true, false);
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &open_gates()),
            None,
            "a bare F7 press must never produce a PTT intent"
        );
    }

    #[test]
    fn f17_modified_f7_resolves_to_the_matching_direction() {
        let registry = ShortcutRegistry::default();
        let ctrl = Modifiers::COMMAND;
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);

        let ctx_on = ctx_with_key(Key::F7, ctrl_shift, true, false);
        assert_eq!(
            registry.resolve(&ctx_on, ShortcutContext::Global, &open_gates()),
            Some(AppAction::PttOn)
        );

        let ctx_off = ctx_with_key(Key::F7, ctrl, true, false);
        assert_eq!(
            registry.resolve(&ctx_off, ShortcutContext::Global, &open_gates()),
            Some(AppAction::PttOff)
        );
    }

    #[test]
    fn f17_unexpected_extra_modifier_is_an_explicit_mismatch() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctrl_alt = Modifiers::COMMAND.plus(Modifiers::ALT);
        let ctrl_shift_alt = ctrl_shift.plus(Modifiers::ALT);
        let shift_only = Modifiers::SHIFT;

        for modifiers in [ctrl_alt, ctrl_shift_alt, shift_only] {
            let ctx = ctx_with_key(Key::F7, modifiers, true, false);
            assert_eq!(
                registry.resolve(&ctx, ShortcutContext::Global, &open_gates()),
                None,
                "extra or insufficient modifiers must be an explicit mismatch: {modifiers:?}"
            );
        }
    }

    #[test]
    fn f17_ptt_is_blocked_while_text_editing() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = ctx_with_key(Key::F7, ctrl_shift, true, false);
        let gates = ShortcutGates {
            text_editing: true,
            ..open_gates()
        };
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &gates),
            None
        );
    }

    #[test]
    fn f17_ptt_is_blocked_while_ime_is_composing() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = ctx_with_key(Key::F7, ctrl_shift, true, false);
        let gates = ShortcutGates {
            ime_composing: true,
            ..open_gates()
        };
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &gates),
            None
        );
    }

    #[test]
    fn f17_ptt_is_blocked_when_window_is_unfocused() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = ctx_with_key(Key::F7, ctrl_shift, true, false);
        let gates = ShortcutGates {
            window_focused: false,
            ..open_gates()
        };
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &gates),
            None
        );
    }

    #[test]
    fn f17_ptt_is_blocked_when_a_modal_is_open() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = ctx_with_key(Key::F7, ctrl_shift, true, false);
        let gates = ShortcutGates {
            modal_open: true,
            ..open_gates()
        };
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::ModalDialog, &gates),
            None
        );
    }

    #[test]
    fn f17_ptt_repeat_does_not_retrigger() {
        // Realistyczne powtórzenie: pierwsza klatka rejestruje naciśnięcie (egui dodaje klawisz
        // do `keys_down`), druga klatka jest przez egui oznaczana jako `repeat = true`.
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = egui::Context::default();

        ctx.begin_pass(raw_with_key(Key::F7, ctrl_shift, true, false));
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &open_gates()),
            Some(AppAction::PttOn)
        );

        ctx.begin_pass(raw_with_key(Key::F7, ctrl_shift, true, false));
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &open_gates()),
            None,
            "a key-repeat event must never produce a second PTT intent"
        );
    }

    #[test]
    fn f17_ptt_release_does_not_trigger_on() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = ctx_with_key(Key::F7, ctrl_shift, false, false);
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &open_gates()),
            None,
            "a release event must never produce a PTT intent"
        );
    }

    #[test]
    fn f17_ptt_shortcut_is_consumed_exactly_once() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = ctx_with_key(Key::F7, ctrl_shift, true, false);
        let first = registry.resolve(&ctx, ShortcutContext::Global, &open_gates());
        let second = registry.resolve(&ctx, ShortcutContext::Global, &open_gates());
        assert_eq!(first, Some(AppAction::PttOn));
        assert_eq!(second, None, "the same event must never be consumed twice");
    }

    #[test]
    fn f17_several_f7_events_in_one_frame_produce_one_intent() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        for _ in 0..5 {
            raw.events.push(egui::Event::Key {
                key: Key::F7,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: ctrl_shift,
            });
        }
        ctx.begin_pass(raw);

        let mut intents = 0;
        for _ in 0..5 {
            if registry.resolve(&ctx, ShortcutContext::Global, &open_gates())
                == Some(AppAction::PttOn)
            {
                intents += 1;
            }
        }
        assert_eq!(
            intents, 1,
            "a frame with several F7 presses yields one intent"
        );
    }

    #[test]
    fn f17_pressed_and_released_in_one_frame_produce_one_intent() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: Key::F7,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl_shift,
        });
        raw.events.push(egui::Event::Key {
            key: Key::F7,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: ctrl_shift,
        });
        ctx.begin_pass(raw);

        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &open_gates()),
            Some(AppAction::PttOn)
        );
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &open_gates()),
            None
        );
    }

    #[test]
    fn f17_fail_closed_gates_block_ptt_entirely() {
        let registry = ShortcutRegistry::default();
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let ctx = ctx_with_key(Key::F7, ctrl_shift, true, false);
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &ShortcutGates::fail_closed()),
            None,
            "unreadable gates must fail closed"
        );
    }

    #[test]
    fn f17_ptt_does_not_break_unrelated_global_shortcuts() {
        // Regresja: skróty bez PTT zachowują dotychczasową semantykę (AllowInTextEditing działa).
        let registry = ShortcutRegistry::default();
        let ctx = ctx_with_key(Key::F2, Modifiers::NONE, true, false);
        let gates = ShortcutGates {
            text_editing: true,
            ..open_gates()
        };
        assert_eq!(
            registry.resolve(&ctx, ShortcutContext::Global, &gates),
            Some(AppAction::SaveQso)
        );
    }

    #[test]
    fn shortcut_repeat_does_not_duplicate_voice_playback() {
        let registry = ShortcutRegistry::default();
        let vk = registry
            .bindings()
            .iter()
            .find(|b| b.action == AppAction::ToggleVoiceKeyer)
            .unwrap();
        assert_eq!(vk.repeat_policy, RepeatPolicy::SingleTrigger);
    }

    /// STAGE-V140-S17G: jedno naciśnięcie przy otwartych bramkach w podanym kontekście.
    fn s17g_resolve(
        registry: &ShortcutRegistry,
        context: ShortcutContext,
        shortcut: KeyboardShortcut,
    ) -> Option<AppAction> {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: shortcut.logical_key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: shortcut.modifiers,
        });
        let gates = ShortcutGates {
            text_editing: false,
            ime_composing: false,
            window_focused: true,
            modal_open: false,
        };
        let mut action = None;
        let mut output = ctx.run_ui(raw, |ui| {
            action = registry.resolve(ui.ctx(), context, &gates);
        });
        output.textures_delta.clear();
        action
    }

    /// H-11: Ctrl+Shift+S otwiera statystyki, a Ctrl+S nadal zapisuje konfigurację.
    #[test]
    fn s17g_h11_ctrl_shift_s_is_not_shadowed_by_ctrl_s() {
        let registry = ShortcutRegistry::default();
        let ctrl = Modifiers::COMMAND;
        let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        assert_eq!(
            s17g_resolve(
                &registry,
                ShortcutContext::Global,
                KeyboardShortcut::new(ctrl_shift, Key::S)
            ),
            Some(AppAction::OpenStats)
        );
        assert_eq!(
            s17g_resolve(
                &registry,
                ShortcutContext::Global,
                KeyboardShortcut::new(ctrl, Key::S)
            ),
            Some(AppAction::SaveConfig)
        );
    }

    /// H-11: żaden globalny skrót z większą liczbą modyfikatorów nie jest przesłonięty przez
    /// skrót z tym samym klawiszem i podzbiorem modyfikatorów (dopasowanie logiczne egui).
    #[test]
    fn s17g_h11_more_specific_global_shortcuts_are_reachable() {
        let registry = ShortcutRegistry::default();
        let globals: Vec<&ShortcutBinding> = registry
            .bindings()
            .iter()
            .filter(|b| b.enabled && b.context == ShortcutContext::Global)
            .collect();
        let mut checked = 0;
        for specific in &globals {
            let shadowed_by_subset = globals.iter().any(|general| {
                general.action != specific.action
                    && general.shortcut.logical_key == specific.shortcut.logical_key
                    && general.modifier_policy == ModifierPolicy::Logical
                    && specific
                        .shortcut
                        .modifiers
                        .contains(general.shortcut.modifiers)
                    && specific.shortcut.modifiers != general.shortcut.modifiers
            });
            if !shadowed_by_subset {
                continue;
            }
            checked += 1;
            assert_eq!(
                s17g_resolve(&registry, ShortcutContext::Global, specific.shortcut),
                Some(specific.action),
                "{} is reachable",
                specific.label
            );
        }
        assert!(checked >= 2, "Ctrl+Shift+S and Ctrl+Shift+P are covered");
    }

    /// H-13: przełączanie stron pulpitu nie działa przy otwartym oknie modalnym.
    #[test]
    fn s17g_h13_workspace_page_shortcuts_are_blocked_when_modal() {
        let registry = ShortcutRegistry::default();
        for action in [
            AppAction::PreviousWorkspacePage,
            AppAction::NextWorkspacePage,
        ] {
            let binding = registry
                .bindings()
                .iter()
                .find(|b| b.action == action)
                .expect("page binding");
            assert_eq!(
                binding.modal_policy,
                ModalPolicy::BlockWhenAnyModal,
                "{action:?}"
            );
        }
    }
}
