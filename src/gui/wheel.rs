// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Kółko myszy dla kontrolek, które same na nie reagują (cyfry VFO, mapa świata).
//!
//! Domyślnie kółko przewija kafelek. Kontrolka z tego modułu przejmuje je, gdy kursor stoi nad
//! nią **na początku gestu**: do końca gestu nadrzędna `ScrollArea` nie dostaje delty pionowej,
//! także wtedy, gdy kontrolka stoi już na granicy zakresu. Ruch poziomy (`Shift` + kółko,
//! touchpad) zawsze przewija kafelek. Okno, które zasłoni kontrolkę, odbiera jej gest. Gest zaczęty nad kafelkiem pozostaje
//! przewijaniem, więc cyfra VFO, która wjedzie pod kursor, nie przestroi radia.
//!
//! `ScrollArea` (egui 0.36) czyta wyłącznie `InputState::smooth_scroll_delta`, po narysowaniu
//! swojej zawartości, i zeruje ją po użyciu. Moduł robi to samo wcześniej. To jedyne miejsce w
//! programie, które czyta deltę kółka (strażnik `v150_mouse_wheel_is_read_in_one_module`).

use eframe::egui;

/// Przerwa w ruchu kółka, po której zaczyna się nowy gest.
const GESTURE_GAP: f64 = 0.3;
/// Przewinięcie touchpada (w punktach) odpowiadające jednemu krokowi; tyle samo, ile egui
/// przypisuje jednemu ząbkowi kółka (`InputOptions::line_scroll_speed`).
const POINTS_PER_STEP: f32 = 40.0;
/// Zapas na zaokrąglenia przy ząbku podzielonym na ułamki (kółka wysokiej rozdzielczości).
const ROUNDING: f32 = 1e-3;

/// Bieżący gest kółka w jednym oknie systemowym.
#[derive(Debug, Clone, Copy)]
struct Gesture {
    /// Numer klatki, dla której ten stan policzono.
    pass: u64,
    /// Klatka, w której gest się zaczął; tylko w niej kontrolka może go przejąć.
    started: u64,
    /// Czas ostatniego ruchu kółka.
    last_motion: f64,
    /// Czy w tej klatce jest pionowy ruch kółka bez modyfikatorów.
    turned: bool,
    /// Czy ostatni ruch kółka był poziomy albo z modyfikatorem; delta `x` należy do kafelka.
    sideways: bool,
    /// Kontrolka, która przejęła gest, i jej położenie. Brak oznacza przewijanie kafelka.
    owner: Option<(egui::Id, egui::Rect)>,
    /// Niepełny krok, w ząbkach.
    rest: f32,
}

impl Default for Gesture {
    fn default() -> Self {
        Self {
            pass: u64::MAX,
            started: u64::MAX,
            last_motion: f64::NEG_INFINITY,
            turned: false,
            sideways: false,
            owner: None,
            rest: 0.0,
        }
    }
}

/// Pionowy ruch kółka w ząbkach; `None` dla innych zdarzeń, ruchu poziomego i kółka z `Ctrl`
/// (zoom) lub `Shift` (poziom).
fn vertical_notches(event: &egui::Event) -> Option<f32> {
    match event {
        egui::Event::MouseWheel {
            unit,
            delta,
            modifiers,
            ..
        } if delta.y.is_finite()
            && delta.y != 0.0
            && !(modifiers.ctrl || modifiers.command || modifiers.shift) =>
        {
            Some(match unit {
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
                egui::MouseWheelUnit::Point => delta.y / POINTS_PER_STEP,
            })
        }
        _ => None,
    }
}

/// Czy gest należy do kontrolki `id`. Wołane w każdej klatce, także bez kursora nad kontrolką.
fn own_gesture(ui: &egui::Ui, id: egui::Id, response: &egui::Response) -> Option<Gesture> {
    let ctx = ui.ctx();
    let key = egui::Id::new(("wheel_gesture", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    let mut gesture: Gesture = ctx.data_mut(|d| d.get_temp(key)).unwrap_or_default();
    if gesture.pass != pass {
        gesture.pass = pass;
        let (now, turned, sideways, moving, pointer) = ui.input(|i| {
            let mut wheel = i
                .events
                .iter()
                .filter(|e| matches!(e, egui::Event::MouseWheel { .. }));
            let turned = wheel.clone().any(|e| vertical_notches(e).is_some());
            let sideways = wheel.next_back().map(|e| vertical_notches(e).is_none());
            let moving = turned || i.smooth_scroll_delta.y != 0.0;
            (i.time, turned, sideways, moving, i.pointer.latest_pos())
        });
        // Kursor zszedł z kontrolki i kółko kręci się dalej: to już inny gest.
        let left_owner = gesture
            .owner
            .is_some_and(|(_, rect)| !pointer.is_some_and(|pos| rect.contains(pos)));
        if turned && (now - gesture.last_motion > GESTURE_GAP || left_owner) {
            gesture = Gesture {
                pass,
                started: pass,
                ..Gesture::default()
            };
        }
        gesture.turned = turned;
        gesture.sideways = sideways.unwrap_or(gesture.sideways);
        if moving {
            gesture.last_motion = now;
        }
    }
    if gesture.turned && gesture.owner.is_some_and(|(owner, _)| owner == id) {
        // Kursor jest w prostokącie kontrolki, ale zasłoniło ją okno: kółko należy do okna.
        gesture.owner = response.hovered().then_some((id, response.rect));
        if gesture.owner.is_none() {
            gesture.rest = 0.0;
        }
    }
    if gesture.owner.is_none() && gesture.started == pass && response.hovered() {
        gesture.owner = Some((id, response.rect));
    }
    ctx.data_mut(|d| d.insert_temp(key, gesture));
    gesture
        .owner
        .is_some_and(|(owner, _)| owner == id)
        .then_some(gesture)
}

/// Zabiera pionową deltę kółka z tej klatki, aby żadna nadrzędna `ScrollArea` jej nie użyła.
/// Dryf `x` gestu pionowego też znika; delta gestu poziomego zostaje dla kafelka.
fn take_scroll(ui: &egui::Ui, gesture: &Gesture) -> f32 {
    ui.input_mut(|i| {
        if !gesture.sideways {
            i.smooth_scroll_delta.x = 0.0;
        }
        let delta = std::mem::take(&mut i.smooth_scroll_delta.y);
        if delta.is_finite() { delta } else { 0.0 }
    })
}

/// Płynne przewijanie w pionie (w punktach) przejęte przez kontrolkę, np. zoom mapy.
pub fn smooth_scroll(ui: &egui::Ui, id: egui::Id, response: &egui::Response) -> f32 {
    own_gesture(ui, id, response).map_or(0.0, |gesture| take_scroll(ui, &gesture))
}

/// Kroki przejęte przez kontrolkę: jeden ząbek kółka to dokładnie jeden krok, niezależnie od
/// wygładzania i częstotliwości odświeżania. Touchpad daje krok co [`POINTS_PER_STEP`].
/// Dodatni wynik oznacza obrót w górę. Kółko z `Ctrl` (zoom) lub `Shift` (poziom) nie stroi.
pub fn steps(ui: &egui::Ui, id: egui::Id, response: &egui::Response) -> i64 {
    let Some(mut gesture) = own_gesture(ui, id, response) else {
        return 0;
    };
    take_scroll(ui, &gesture);
    let notches: f32 = ui.input(|i| i.events.iter().filter_map(vertical_notches).sum());
    let whole = whole_steps(&mut gesture.rest, notches);
    let key = egui::Id::new(("wheel_gesture", ui.ctx().viewport_id()));
    ui.data_mut(|d| d.insert_temp(key, gesture));
    whole
}

/// Całe kroki z reszty poprzednich klatek i ząbków tej klatki; nowa reszta zostaje w `rest`.
/// Uszkodzona delta (`NaN`, nieskończoność) nie daje kroku i nie zmienia reszty.
fn whole_steps(rest: &mut f32, notches: f32) -> i64 {
    if !notches.is_finite() || notches == 0.0 {
        return 0;
    }
    // Zmiana kierunku zaczyna liczenie od nowa, żeby reszta nie zjadła pierwszego kroku.
    if *rest * notches < 0.0 {
        *rest = 0.0;
    }
    let total = *rest + notches;
    let whole = (total + ROUNDING.copysign(total)).trunc();
    *rest = total - whole;
    whole as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, MouseWheelUnit, TouchPhase, pos2, vec2};

    const KNOB: egui::Rect = egui::Rect {
        min: pos2(20.0, 20.0),
        max: pos2(60.0, 60.0),
    };
    const DT: f64 = 1.0 / 60.0;

    /// Kafelek 200×200 z przewijaną zawartością 200×1000 i jedną kontrolką na jej początku.
    struct Bench {
        ctx: egui::Context,
        time: f64,
        steps: Vec<i64>,
        smooth: f32,
        offset: f32,
        use_smooth: bool,
        /// Położenie kontrolki w zawartości.
        knob_y: f32,
        /// Przewijanie kafelka w poziomie; zawartość jest wtedy szersza od kafelka.
        wide: bool,
        offset_x: f32,
        /// Okno zasłaniające kontrolkę.
        covered: bool,
    }

    impl Bench {
        fn new() -> Self {
            let mut bench = Self {
                ctx: egui::Context::default(),
                time: 10.0,
                steps: Vec::new(),
                smooth: 0.0,
                offset: 0.0,
                use_smooth: false,
                knob_y: KNOB.min.y,
                wide: false,
                offset_x: 0.0,
                covered: false,
            };
            bench.frame(vec![]);
            bench.frame(vec![]);
            bench
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += DT;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    pos2(0.0, 0.0),
                    vec2(200.0, 200.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let mut output = ctx.run_ui(input, |ui| {
                if self.covered {
                    egui::Area::new(egui::Id::new("cover"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(pos2(0.0, 0.0))
                        .show(ui.ctx(), |ui| {
                            ui.allocate_response(vec2(100.0, 100.0), egui::Sense::click())
                        });
                }
                let area = egui::ScrollArea::new([self.wide, true])
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let origin = ui.min_rect().min;
                        let width = if self.wide { 1000.0 } else { 150.0 };
                        ui.allocate_space(vec2(width, 1000.0));
                        let rect = egui::Rect::from_min_size(
                            origin + vec2(KNOB.min.x, self.knob_y),
                            KNOB.size(),
                        );
                        let id = egui::Id::new("knob");
                        let response = ui.interact(rect, id, egui::Sense::click());
                        if self.use_smooth {
                            self.smooth += smooth_scroll(ui, id, &response);
                        } else {
                            let n = steps(ui, id, &response);
                            if n != 0 {
                                self.steps.push(n);
                            }
                        }
                    });
                self.offset = area.state.offset.y;
                self.offset_x = area.state.offset.x;
            });
            output.textures_delta.clear();
        }

        fn idle(&mut self, seconds: f64) {
            for _ in 0..(seconds / DT).ceil() as usize {
                self.frame(vec![]);
            }
        }

        fn point_at(&mut self, pos: egui::Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![]);
        }
    }

    fn wheel(unit: MouseWheelUnit, y: f32) -> Event {
        Event::MouseWheel {
            unit,
            delta: vec2(0.0, y),
            phase: TouchPhase::Move,
            modifiers: Modifiers::NONE,
        }
    }

    const OVER_KNOB: egui::Pos2 = pos2(45.0, 45.0);
    const OFF_KNOB: egui::Pos2 = pos2(100.0, 150.0);

    /// `R3-LOW-09`: uszkodzony ruch (`NaN`) nie zjada prawdziwego ząbka z tej samej klatki i nie
    /// dostaje się do zoomu mapy.
    #[test]
    fn v160_5b_a_broken_delta_does_not_spoil_the_next_one() {
        let events = [f32::NAN, 1.0, f32::INFINITY].map(|y| wheel(MouseWheelUnit::Line, y));
        let sum: f32 = events.iter().filter_map(vertical_notches).sum();
        assert_eq!(sum, 1.0);
        assert_eq!(
            vertical_notches(&wheel(MouseWheelUnit::Point, f32::NAN)),
            None
        );

        // Sama biblioteka przepuszcza `NaN` do płynnego przewijania.
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.input_mut(|i| i.smooth_scroll_delta.y = f32::NAN);
            assert_eq!(take_scroll(ui, &Gesture::default()), 0.0);
            assert_eq!(ui.input(|i| i.smooth_scroll_delta.y), 0.0);
        });
        output.textures_delta.clear();
    }

    /// Jeden ząbek = jeden krok, choć egui rozkłada go na wiele klatek, a kafelek stoi w
    /// miejscu we wszystkich tych klatkach.
    #[test]
    fn one_notch_is_one_step_and_never_scrolls_the_parent() {
        for unit in [MouseWheelUnit::Line, MouseWheelUnit::Page] {
            let mut bench = Bench::new();
            bench.point_at(OVER_KNOB);
            for (y, expected) in [(-1.0, -1), (1.0, 1), (-1.0, -1)] {
                bench.steps.clear();
                bench.frame(vec![wheel(unit, y)]);
                assert_eq!(bench.steps, [expected], "{unit:?}");
                for _ in 0..30 {
                    bench.frame(vec![]);
                    assert_eq!(bench.offset, 0.0, "{unit:?}: the tile must not move");
                }
                assert_eq!(bench.steps, [expected], "{unit:?}: smoothing adds no steps");
            }
        }
    }

    /// Kilka ząbków w jednej klatce to tyle samo kroków; ułamki ząbka sumują się do całości.
    #[test]
    fn notches_add_up_exactly() {
        let mut bench = Bench::new();
        bench.point_at(OVER_KNOB);
        let notch = || wheel(MouseWheelUnit::Line, 1.0);
        bench.frame(vec![notch(), notch(), notch()]);
        assert_eq!(bench.steps, [3]);
        bench.steps.clear();
        for _ in 0..16 {
            bench.frame(vec![wheel(MouseWheelUnit::Line, 0.125)]);
        }
        assert_eq!(bench.steps, [1, 1]);
        bench.steps.clear();
        for _ in 0..30 {
            bench.frame(vec![wheel(MouseWheelUnit::Line, 0.1)]);
        }
        assert_eq!(bench.steps, [1, 1, 1]);
    }

    /// Touchpad: krok dopiero po progu, reszta przechodzi dalej, zmiana kierunku ją kasuje.
    #[test]
    fn touchpad_points_need_a_threshold() {
        let mut bench = Bench::new();
        bench.point_at(OVER_KNOB);
        let mut slide = |y: f32, frames: usize| {
            bench.steps.clear();
            for _ in 0..frames {
                bench.frame(vec![wheel(MouseWheelUnit::Point, y)]);
            }
            assert_eq!(bench.offset, 0.0);
            bench.steps.clone()
        };
        assert_eq!(slide(-5.0, 7), [] as [i64; 0]);
        assert_eq!(slide(-5.0, 1), [-1]);
        assert_eq!(slide(-5.0, 4), [] as [i64; 0]);
        assert_eq!(
            slide(5.0, 7),
            [] as [i64; 0],
            "the old remainder is dropped"
        );
        assert_eq!(slide(5.0, 1), [1]);
        assert_eq!(slide(5.0, 80).len(), 10);
    }

    /// Gest zaczęty nad kafelkiem przewija go dalej, gdy kontrolka wjedzie pod kursor; po
    /// krótkiej przerwie ta sama kontrolka działa normalnie.
    #[test]
    fn a_scroll_started_on_the_tile_never_moves_the_control() {
        let mut bench = Bench::new();
        bench.knob_y = 260.0;
        bench.point_at(pos2(45.0, 150.0));
        let mut hovered_while_scrolling = false;
        for _ in 0..200 {
            if bench.offset >= 125.0 {
                break;
            }
            bench.frame(vec![wheel(MouseWheelUnit::Line, -0.25)]);
            let knob_top = bench.knob_y - bench.offset;
            hovered_while_scrolling |= (110.0..150.0).contains(&knob_top);
        }
        assert!(bench.offset >= 125.0, "the tile keeps the gesture");
        assert!(hovered_while_scrolling);
        assert_eq!(bench.steps, [] as [i64; 0]);

        bench.idle(0.2);
        bench.frame(vec![wheel(MouseWheelUnit::Line, -0.1)]);
        assert_eq!(bench.steps, [] as [i64; 0], "still the same gesture");

        bench.idle(GESTURE_GAP + 0.3);
        let offset = bench.offset;
        bench.frame(vec![wheel(MouseWheelUnit::Line, -1.0)]);
        bench.idle(0.5);
        assert_eq!(bench.steps, [-1]);
        assert_eq!(bench.offset, offset);
    }

    /// Wygaszanie ząbka po zjechaniu z kontrolki nie przewija kafelka, a nowy ruch kółka poza
    /// kontrolką od razu należy do kafelka.
    #[test]
    fn leaving_the_control_gives_the_wheel_back_to_the_tile() {
        let mut bench = Bench::new();
        bench.point_at(OVER_KNOB);
        bench.frame(vec![wheel(MouseWheelUnit::Line, -1.0)]);
        bench.frame(vec![Event::PointerMoved(OFF_KNOB)]);
        bench.frame(vec![]);
        assert_eq!(bench.offset, 0.0, "the tail still belongs to the control");
        bench.frame(vec![wheel(MouseWheelUnit::Line, -1.0)]);
        bench.idle(0.5);
        assert!(bench.offset > 0.0);
        assert_eq!(bench.steps, [-1]);
    }

    #[test]
    fn zoom_and_horizontal_modifiers_do_not_step() {
        let mut bench = Bench::new();
        bench.point_at(OVER_KNOB);
        for modifiers in [Modifiers::CTRL, Modifiers::COMMAND, Modifiers::SHIFT] {
            bench.frame(vec![Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0.0, 1.0),
                phase: TouchPhase::Move,
                modifiers,
            }]);
            bench.idle(1.0);
        }
        assert_eq!(bench.steps, [] as [i64; 0]);
    }

    /// `10B.1g` (`R1-LOW-01`): `Shift` + kółko i gest poziomy nad cyfrą przewijają kafelek w
    /// poziomie (także w trakcie gestu strojenia), a następny zwykły ząbek od razu stroi.
    #[test]
    fn horizontal_scrolling_over_the_control_moves_the_tile() {
        let shift = Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, -1.0),
            phase: TouchPhase::Move,
            modifiers: Modifiers::SHIFT,
        };
        let sideways = Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(-40.0, 0.0),
            phase: TouchPhase::Move,
            modifiers: Modifiers::NONE,
        };
        for event in [shift, sideways] {
            for tuning_first in [false, true] {
                let mut bench = Bench::new();
                bench.wide = true;
                bench.point_at(OVER_KNOB);
                if tuning_first {
                    bench.frame(vec![wheel(MouseWheelUnit::Line, 1.0)]);
                    bench.idle(0.2);
                    assert_eq!(bench.steps, [1]);
                    assert_eq!(bench.offset_x, 0.0);
                    bench.steps.clear();
                }
                // Kontrolka leży w zawartości, więc mały gest nie zsuwa jej spod kursora.
                for _ in 0..3 {
                    bench.frame(vec![event.clone()]);
                }
                bench.idle(0.2);
                assert!(bench.offset_x > 100.0, "{event:?}: {}", bench.offset_x);
                assert_eq!(bench.offset, 0.0);
                assert_eq!(bench.steps, [] as [i64; 0]);
            }
        }
        // Pionowy ząbek tuż po ruchu w poziomie zaczyna gest kontrolki.
        let mut bench = Bench::new();
        bench.point_at(OVER_KNOB);
        bench.frame(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(1.0, 0.0),
            phase: TouchPhase::Move,
            modifiers: Modifiers::NONE,
        }]);
        bench.frame(vec![wheel(MouseWheelUnit::Line, 1.0)]);
        assert_eq!(bench.steps, [1]);
    }

    /// `10B.1g` (`R1-LOW-01`): okno, które zasłoniło cyfrę w trakcie gestu, odbiera jej kółko.
    #[test]
    fn a_covered_control_gives_up_the_gesture() {
        for use_smooth in [false, true] {
            let mut bench = Bench::new();
            bench.use_smooth = use_smooth;
            bench.point_at(OVER_KNOB);
            bench.frame(vec![wheel(MouseWheelUnit::Line, 1.0)]);
            bench.covered = true;
            bench.frame(vec![]);
            bench.frame(vec![]);
            bench.steps.clear();
            let smooth = bench.smooth;
            bench.frame(vec![wheel(MouseWheelUnit::Line, 1.0)]);
            bench.frame(vec![wheel(MouseWheelUnit::Line, 1.0)]);
            assert_eq!(bench.steps, [] as [i64; 0], "the radio under the window");
            assert_eq!(bench.smooth, smooth, "the map under the window");
        }
    }

    /// `10B.1g` (`R1-LOW-01`): uszkodzona delta nie stroi i nie psuje reszty gestu. Sama
    /// funkcja, bo egui w trybie debug przerywa pracę na `NaN`.
    #[test]
    fn a_non_finite_delta_is_ignored() {
        let mut rest = 0.5;
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(whole_steps(&mut rest, bad), 0, "{bad}");
            assert_eq!(rest, 0.5, "{bad}");
        }
        assert_eq!(whole_steps(&mut rest, 0.5), 1);
    }

    /// Płynny wariant oddaje całe przewinięcie (40 punktów na ząbek), a kafelek stoi.
    #[test]
    fn smooth_scroll_is_complete_and_exclusive() {
        let mut bench = Bench::new();
        bench.use_smooth = true;
        bench.point_at(OVER_KNOB);
        bench.frame(vec![wheel(MouseWheelUnit::Line, -1.0)]);
        bench.idle(0.5);
        assert!((bench.smooth + 40.0).abs() < 0.01, "{}", bench.smooth);
        assert_eq!(bench.offset, 0.0);
    }
}
