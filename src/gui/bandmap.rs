// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use crate::cluster::telnet::DxSpot;
use crate::core::bandmap_view::{
    BandSource, BandmapPane, MAX_BANDMAP_PANES, marker_visible, resolve_band, step_zoom,
    visible_range,
};
use crate::core::bandplan::{AMATEUR_BANDS, BandDefinition, SegmentMode, get_band_by_freq};
use crate::core::i18n::{Msg, key, tr};
use crate::gui::a11y;
use crate::gui::app::SpLogApp;
use crate::gui::icons;
use crate::gui::theme::ThemeExt;
use eframe::egui;

pub fn render_bandmap_window(app: &mut SpLogApp, ctx: &egui::Context) {
    if !app.views.panel_bandmap.visible {
        return;
    }

    let lang = app.gui.appearance.language;

    if app.views.panel_bandmap.floating {
        let mut still_open = true;
        let mut dock_back = false;
        let ((), captured_geo) = app.show_floating_viewport(
            ctx,
            egui::ViewportId::from_hash_of("bandmap_viewport"),
            format!("📶 {} - SPLogbook", tr(key::BANDMAP_TITLE, lang)),
            [380.0, 360.0],
            [280.0, 220.0],
            app.views.panel_bandmap.saved_pos,
            app.views.panel_bandmap.saved_size,
            |app, ui| {
                egui::Panel::top("bandmap_vp_bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let lang = app.gui.appearance.language;
                        let palette = ui.palette();
                        if crate::gui::theme::dock_button(
                            ui,
                            &palette,
                            tr(key::WINDOW_DOCK, lang),
                            tr(key::WINDOW_DOCK_TOOLTIP, lang),
                        )
                        .clicked()
                        {
                            dock_back = true;
                        }
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    render_bandmap_content(app, ui);
                });
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    still_open = false;
                }
            },
        );

        if let Some((pos, size)) = captured_geo
            && (app.views.panel_bandmap.saved_pos != Some(pos)
                || app.views.panel_bandmap.saved_size != Some(size))
        {
            app.views.panel_bandmap.saved_pos = Some(pos);
            app.views.panel_bandmap.saved_size = Some(size);
            app.save_station_config();
        }
        if dock_back {
            app.dock_tile("bandmap");
            app.save_station_config();
        }
        if !still_open {
            app.views.panel_bandmap.visible = false;
            app.views.panel_bandmap.floating = false;
            app.save_station_config();
        }
        return;
    }

    let mut open = app.views.panel_bandmap.visible;
    let screen = ctx.content_rect();
    let right_w = 360.0_f32.min((screen.width() - 500.0).max(200.0));
    let mid_w = (screen.width() - 488.0 - right_w - 20.0).max(380.0);
    let right_x = screen.min.x + 488.0 + mid_w + 10.0;

    let default_pos = [right_x, screen.min.y + 8.0];
    let default_size = [right_w.max(340.0), 320.0];

    let mut win = egui::Window::new(
        egui::RichText::new(format!("   📶 {}", tr(key::BANDMAP_TITLE, lang)))
            .size(12.0)
            .strong(),
    )
    .open(&mut open)
    .min_size([280.0, 220.0])
    .resizable(true)
    .collapsible(true)
    .constrain_to(screen);

    if app.gui.workspace.reset_layout_requested {
        win = win.current_pos(default_pos).default_size(default_size);
    } else if let Some(pos) = app.views.panel_bandmap.saved_pos {
        let sz = app.views.panel_bandmap.saved_size.unwrap_or(default_size);
        win = win.current_pos(pos).default_size(sz);
    } else {
        win = win.default_pos(default_pos).default_size(default_size);
    }

    let win_res = win.show(ctx, |ui| {
        render_bandmap_content(app, ui);
    });

    if let Some(ref res) = win_res {
        crate::gui::render_titlebar_popout_button_if(
            ctx,
            "bandmap_popout_btn",
            res.response.layer_id,
            res.response.rect,
            &mut app.views.panel_bandmap.floating,
            true,
            app.gui.appearance.language,
        );
        if app.views.panel_bandmap.floating {
            app.save_station_config();
        }
        if res.response.dragged() || res.response.drag_stopped() {
            let rect = res.response.rect;
            let new_pos = [rect.min.x, rect.min.y];
            let new_size = [rect.width(), rect.height()];
            if app.views.panel_bandmap.saved_pos != Some(new_pos)
                || app.views.panel_bandmap.saved_size != Some(new_size)
            {
                app.views.panel_bandmap.saved_pos = Some(new_pos);
                app.views.panel_bandmap.saved_size = Some(new_size);
            }
            if res.response.drag_stopped() {
                app.save_station_config();
            }
        }
    }

    if !open {
        app.views.panel_bandmap.visible = false;
        app.save_station_config();
    }
}

/// Fill and text colour of a band plan segment.
pub fn segment_colors(
    colors: &crate::gui::theme::SegmentColors,
    mode: SegmentMode,
) -> (egui::Color32, egui::Color32) {
    match mode {
        SegmentMode::Cw => (colors.cw, colors.cw_text),
        SegmentMode::Data => (colors.data, colors.data_text),
        SegmentMode::Ssb => (colors.phone, colors.phone_text),
        SegmentMode::Fm => (colors.fm, colors.fm_text),
        SegmentMode::Beacon => (colors.beacon, colors.beacon_text),
    }
}

/// Spoty klastra pogrupowane po paśmie (pozycje w `ClusterState::spots`, rosnąco po
/// częstotliwości). Przebudowa tylko po zmianie listy spotów — `10B.1b` (`B-14`): po zmianie
/// monotonicznej wersji listy (`SpotAggregator::version`; dawny odcisk długości i skrajnych
/// spotów nie widział odświeżenia spotu ze środka listy), więc N pasków nie filtruje całej
/// listy w każdej klatce.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BandSpotIndex {
    stamp: Option<u64>,
    by_band: Vec<(&'static str, Vec<usize>)>,
    /// Liczba przebudów (diagnostyka i testy).
    pub rebuilds: u64,
}

fn spot_hz(spot: &DxSpot) -> u64 {
    (spot.frequency_khz * 1000.0).round().max(0.0) as u64
}

impl BandSpotIndex {
    /// Przebudowuje indeks, gdy wersja listy spotów (`SpotAggregator::version`) się
    /// zmieniła; `true` = przebudowano.
    pub fn refresh(&mut self, spots: &[DxSpot], version: u64) -> bool {
        let stamp = version;
        if self.stamp == Some(stamp) {
            return false;
        }
        self.stamp = Some(stamp);
        self.rebuilds += 1;
        for (_, list) in &mut self.by_band {
            list.clear();
        }
        for (n, spot) in spots.iter().enumerate() {
            let Some(band) = get_band_by_freq(spot_hz(spot)) else {
                continue;
            };
            match self.by_band.iter_mut().find(|(name, _)| *name == band.name) {
                Some((_, list)) => list.push(n),
                None => self.by_band.push((band.name, vec![n])),
            }
        }
        for (_, list) in &mut self.by_band {
            list.sort_by(|a, b| spots[*a].frequency_khz.total_cmp(&spots[*b].frequency_khz));
        }
        true
    }

    /// Pozycje spotów pasma `band` (rosnąco po częstotliwości).
    #[must_use]
    pub fn in_band(&self, band: &str) -> &[usize] {
        self.by_band
            .iter()
            .find(|(name, _)| *name == band)
            .map_or(&[], |(_, list)| list.as_slice())
    }
}

/// Co pokazuje pasek w tej klatce (wspólne dla rysowania i testów).
#[derive(Debug, Clone)]
pub struct PaneView {
    pub band: &'static BandDefinition,
    /// Widoczny zakres skali `[min, max]` w Hz.
    pub range: (u64, u64),
    /// Pozycje spotów pasma (lista stacji pod skalą).
    pub spots: Vec<usize>,
    /// Znacznik VFO — tylko gdy VFO leży w widocznym zakresie tego paska.
    pub vfo_marker: bool,
    /// Znacznik częstotliwości nadawania przy pracy split.
    pub split_marker: Option<u64>,
}

/// Widok paska: pasmo (Auto — VFO albo formularz), zakres z powiększeniem, spoty pasma
/// z indeksu i znaczniki VFO/split tylko na paśmie, w którym leży ich częstotliwość.
#[must_use]
pub fn pane_view(app: &SpLogApp, pane: &BandmapPane) -> PaneView {
    let vfo_hz = app.cat.rig_state.frequency_hz;
    let band = resolve_band(&pane.source, vfo_hz, &app.entry.band);
    let range = visible_range(band, pane.zoom, pane.center_hz, vfo_hz);
    let split_marker = app
        .cat
        .rig_state
        .tx_frequency_hz
        .filter(|hz| app.cat.rig_state.split_enabled && marker_visible(range, *hz));
    PaneView {
        band,
        range,
        spots: app.gui.windows.bandmap_spots.in_band(band.name).to_vec(),
        vfo_marker: marker_visible(range, vfo_hz),
        split_marker,
    }
}

/// Zmiany z paska stosowane po narysowaniu wszystkich pasków.
#[derive(Debug, Clone, PartialEq)]
pub enum BandmapAction {
    /// Nowy pasek przypięty do pasma (domyślnie pasma VFO).
    Add,
    Remove(u32),
    SetSource(u32, BandSource),
    /// Powiększenie: +1 bliżej, −1 dalej.
    Zoom(u32, i8),
    /// Przewinięcie skali; `true` = koniec przeciągania (zapis konfiguracji).
    Pan(u32, u64, bool),
    /// Odpięcie (`true`) albo powrót do widoku głównego (`false`).
    Detach(u32, bool),
    /// Strojenie VFO na częstotliwość klikniętą na skali.
    Tune(u64),
    /// QSY na spot: VFO, znak i referencje w formularzu (pasmo przypiętego paska bez zmian).
    TuneSpot(Box<DxSpot>),
    OpenBandplanEditor,
}

/// Stosuje akcję paska. Strojenie zmienia tylko VFO i formularz — przypięte paski zostają
/// na swoim paśmie, za radiem podążają paski „Auto”.
pub fn apply_bandmap_action(app: &mut SpLogApp, action: BandmapAction) {
    let config = &mut app.config.bandmap;
    let save = match action {
        BandmapAction::Add => {
            let vfo = app.cat.rig_state.frequency_hz;
            let band = resolve_band(&BandSource::Auto, vfo, &app.entry.band);
            config
                .add_pane(BandSource::Fixed(band.name.to_string()))
                .is_some()
        }
        BandmapAction::Remove(id) => config.remove_pane(id),
        BandmapAction::SetSource(id, source) => config.pane_mut(id).is_some_and(|pane| {
            pane.source = source;
            pane.center_hz = None;
            true
        }),
        BandmapAction::Zoom(id, step) => config.pane_mut(id).is_some_and(|pane| {
            pane.zoom = step_zoom(pane.zoom, step);
            if pane.zoom == 1 {
                pane.center_hz = None;
            }
            true
        }),
        BandmapAction::Pan(id, center, finished) => {
            if let Some(pane) = config.pane_mut(id) {
                pane.center_hz = Some(center);
            }
            finished
        }
        BandmapAction::Detach(id, detached) => {
            let allowed = !detached || config.docked_count() > 1;
            allowed
                && config.pane_mut(id).is_some_and(|pane| {
                    pane.detached = detached;
                    true
                })
        }
        BandmapAction::Tune(hz) => {
            app.set_vfo_frequency(hz);
            false
        }
        BandmapAction::TuneSpot(spot) => {
            app.set_vfo_frequency(spot_hz(&spot));
            app.entry.callsign.clone_from(&spot.dx_call);
            app.on_callsign_changed();
            // F-08: referencje POTA/SOTA spotowanej stacji trafiają do pól korespondenta.
            app.apply_spot_award_refs(&spot);
            app.focus_qso_entry();
            false
        }
        BandmapAction::OpenBandplanEditor => {
            app.open_bandplan_editor();
            false
        }
    };
    if save {
        app.save_station_config();
    }
}

/// Panorama pasma: paski obok siebie (do [`MAX_BANDMAP_PANES`]), „+” dodaje pasek, „×”
/// zamyka dodatkowy, „⧉” odpina pasek do pływającego okna.
pub fn render_bandmap_content(app: &mut SpLogApp, ui: &mut egui::Ui) {
    app.gui
        .windows
        .bandmap_spots
        .refresh(&app.cluster.spots, app.cluster.spots.version());
    let lang = app.gui.appearance.language;
    let mut actions: Vec<BandmapAction> = Vec::new();
    {
        let app: &SpLogApp = app;
        let config = &app.config.bandmap;
        let can_close = config.panes.len() > 1;
        let can_detach = config.docked_count() > 1;
        ui.horizontal(|ui| {
            let add = ui
                .add_enabled(
                    config.can_add(),
                    egui::Button::new(format!("➕ {}", tr(key::BANDMAP_ADD_PANE, lang))).small(),
                )
                .on_hover_text(
                    Msg::new(key::BANDMAP_ADD_PANE_HINT)
                        .arg("max", MAX_BANDMAP_PANES)
                        .text(lang),
                );
            if add.clicked() {
                actions.push(BandmapAction::Add);
            }
        });
        let docked: Vec<&BandmapPane> = config.panes.iter().filter(|p| !p.detached).collect();
        ui.columns(docked.len().max(1), |columns| {
            for (column, pane) in columns.iter_mut().zip(&docked) {
                render_pane(app, column, pane, can_close, can_detach, &mut actions);
            }
        });
        for pane in config.panes.iter().filter(|p| p.detached) {
            let view_band = pane_view(app, pane).band.name;
            let mut open = true;
            egui::Window::new(format!("📶 {} — {view_band}", tr(key::BANDMAP_TITLE, lang)))
                .id(egui::Id::new(("bandmap_pane_window", pane.id)))
                .open(&mut open)
                .default_size([360.0, 300.0])
                .min_size([260.0, 200.0])
                .resizable(true)
                .show(ui.ctx(), |ui| {
                    render_pane(app, ui, pane, can_close, false, &mut actions);
                });
            if !open {
                actions.push(BandmapAction::Detach(pane.id, false));
            }
        }
    }
    for action in actions {
        apply_bandmap_action(app, action);
    }
}

/// Środek pierwszej linii etykiet spotów pod górną krawędzią płótna.
const LABEL_TOP: f32 = 32.0;
/// Odstęp kolejnych linii etykiet.
const LABEL_LANE: f32 = 15.0;
/// Najmniejszy poziomy odstęp etykiet w jednej linii.
const LABEL_GAP: f32 = 6.0;
/// Połowa wysokości etykiety (10 pt) i pas osi częstotliwości pod etykietami.
const LABEL_HALF_HEIGHT: f32 = 6.0;
const AXIS_BAND: f32 = 20.0;

/// Liczba linii etykiet, które w całości mieszczą się nad osią płótna o wysokości `height`
/// (co najmniej jedna).
pub(crate) fn label_lanes(height: f32) -> usize {
    let room = height - AXIS_BAND - LABEL_HALF_HEIGHT - LABEL_TOP;
    if room < 0.0 {
        1
    } else {
        (room / LABEL_LANE).floor() as usize + 1
    }
}

/// Etykiety skali po ułożeniu w linie.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LabelStack {
    /// Linia każdej etykiety; `None` — etykieta schowana w znaczniku przepełnienia.
    pub lanes: Vec<Option<usize>>,
    pub overflow: Vec<StackOverflow>,
}

/// Znacznik `+N` w ostatniej linii zamiast etykiet, które się nie zmieściły.
#[derive(Debug, PartialEq)]
pub(crate) struct StackOverflow {
    pub x: f32,
    pub lane: usize,
    /// Indeksy schowanych etykiet (w kolejności wejścia).
    pub members: Vec<usize>,
}

/// Układa etykiety `(x, połowa szerokości)` w linie bez nakładania (pierwsza wolna linia, jak
/// dotąd), ale w najwyżej `max_lanes` liniach. Etykiety spoza zakresu i etykiety ostatniej
/// linii, które na nie nachodzą, chowa w znaczniku `+N` w ostatniej linii, więc żadna nie
/// zostaje ucięta ani nie wychodzi poza płótno (`10B.1i`).
pub(crate) fn stack_labels(labels: &[(f32, f32)], max_lanes: usize, gap: f32) -> LabelStack {
    let last = max_lanes.max(1) - 1;
    let mut lane_ends: Vec<f32> = Vec::new();
    let mut lanes = Vec::with_capacity(labels.len());
    for &(x, half_width) in labels {
        let mut lane = 0;
        while lane < lane_ends.len() && lane_ends[lane] + gap > x - half_width {
            lane += 1;
        }
        if lane == lane_ends.len() {
            lane_ends.push(x + half_width);
        } else {
            lane_ends[lane] = lane_ends[lane].max(x + half_width);
        }
        lanes.push(lane);
    }

    // Grupy schowanych etykiet: przedziały `[x − w, x + w]` scalane przy nakładaniu.
    let span = |n: usize| (labels[n].0 - labels[n].1, labels[n].0 + labels[n].1);
    let mut groups: Vec<(f32, f32, Vec<usize>)> = Vec::new();
    for n in (0..labels.len()).filter(|n| lanes[*n] > last) {
        let (lo, hi) = span(n);
        groups.push((lo, hi, vec![n]));
    }
    if groups.is_empty() {
        return LabelStack {
            lanes: lanes.into_iter().map(Some).collect(),
            overflow: Vec::new(),
        };
    }
    let mut hidden = vec![false; labels.len()];
    loop {
        groups.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f32, f32, Vec<usize>)> = Vec::new();
        for group in groups {
            match merged.last_mut() {
                Some(prev) if prev.1 + gap > group.0 => {
                    prev.1 = prev.1.max(group.1);
                    prev.2.extend(group.2);
                }
                _ => merged.push(group),
            }
        }
        groups = merged;
        for group in &groups {
            for n in &group.2 {
                hidden[*n] = true;
            }
        }
        // Etykieta ostatniej linii pod znacznikiem też idzie do grupy.
        let mut grew = false;
        let candidates: Vec<usize> = (0..labels.len())
            .filter(|n| lanes[*n] == last && !hidden[*n])
            .collect();
        for n in candidates {
            let (lo, hi) = span(n);
            if let Some(group) = groups.iter_mut().find(|g| lo < g.1 + gap && hi + gap > g.0) {
                group.0 = group.0.min(lo);
                group.1 = group.1.max(hi);
                group.2.push(n);
                hidden[n] = true;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let overflow = groups
        .into_iter()
        .map(|(_, _, mut members)| {
            members.sort_unstable();
            let (lo, hi) = members.iter().fold((f32::MAX, f32::MIN), |(lo, hi), n| {
                (lo.min(labels[*n].0), hi.max(labels[*n].0))
            });
            StackOverflow {
                x: f32::midpoint(lo, hi),
                lane: last,
                members,
            }
        })
        .collect();
    LabelStack {
        lanes: lanes
            .into_iter()
            .zip(hidden)
            .map(|(lane, hidden)| (!hidden).then_some(lane))
            .collect(),
        overflow,
    }
}

/// Jeden pasek: wybór źródła pasma, powiększenie, odpięcie/zamknięcie, skala z planem pasm,
/// spotami i znacznikami VFO/split oraz lista stacji pasma z QSY.
fn render_pane(
    app: &SpLogApp,
    ui: &mut egui::Ui,
    pane: &BandmapPane,
    can_close: bool,
    can_detach: bool,
    actions: &mut Vec<BandmapAction>,
) {
    let palette = ui.palette();
    let lang = app.gui.appearance.language;
    let view = pane_view(app, pane);
    let (min_freq, max_freq) = view.range;
    let freq_span = (max_freq - min_freq).max(1) as f32;
    let spots = &app.cluster.spots;

    ui.push_id(("bandmap_pane", pane.id), |ui| {
        // 1. Źródło pasma, powiększenie, odpięcie i zamknięcie paska.
        ui.horizontal_wrapped(|ui| {
            let auto = tr(key::BANDMAP_AUTO_TRACK, lang);
            let shown = match pane.source {
                BandSource::Auto => format!("{auto} ({})", view.band.name),
                BandSource::Fixed(_) => format!("📌 {}", view.band.name),
            };
            a11y::named(
                egui::ComboBox::from_id_salt("source")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(pane.source == BandSource::Auto, auto)
                            .clicked()
                        {
                            actions.push(BandmapAction::SetSource(pane.id, BandSource::Auto));
                        }
                        for band in AMATEUR_BANDS {
                            let fixed =
                                matches!(&pane.source, BandSource::Fixed(b) if b == band.name);
                            if ui.selectable_label(fixed, band.name).clicked() {
                                actions.push(BandmapAction::SetSource(
                                    pane.id,
                                    BandSource::Fixed(band.name.to_string()),
                                ));
                            }
                        }
                    })
                    .response,
                tr(key::A11Y_BANDMAP_SOURCE, lang),
            );
            if a11y::named(ui.small_button("−"), tr(key::BANDMAP_ZOOM_OUT, lang))
                .on_hover_text(tr(key::BANDMAP_ZOOM_OUT, lang))
                .clicked()
            {
                actions.push(BandmapAction::Zoom(pane.id, -1));
            }
            ui.label(format!("{}×", pane.zoom));
            if a11y::named(ui.small_button("+"), tr(key::BANDMAP_ZOOM_IN, lang))
                .on_hover_text(tr(key::BANDMAP_ZOOM_IN, lang))
                .clicked()
            {
                actions.push(BandmapAction::Zoom(pane.id, 1));
            }
            if pane.detached {
                if a11y::named(ui.small_button("⤓"), tr(key::BANDMAP_DOCK_PANE, lang))
                    .on_hover_text(tr(key::BANDMAP_DOCK_PANE, lang))
                    .clicked()
                {
                    actions.push(BandmapAction::Detach(pane.id, false));
                }
            } else if can_detach
                && a11y::named(ui.small_button("⧉"), tr(key::BANDMAP_DETACH_PANE, lang))
                    .on_hover_text(tr(key::BANDMAP_DETACH_PANE, lang))
                    .clicked()
            {
                actions.push(BandmapAction::Detach(pane.id, true));
            }
            if can_close
                && a11y::named(ui.small_button("×"), tr(key::BANDMAP_CLOSE_PANE, lang))
                    .on_hover_text(tr(key::BANDMAP_CLOSE_PANE, lang))
                    .clicked()
            {
                actions.push(BandmapAction::Remove(pane.id));
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{} {}: {:.3} - {:.3} MHz",
                    tr(key::QSO_BAND, lang),
                    view.band.name,
                    (min_freq as f64) / 1_000_000.0,
                    (max_freq as f64) / 1_000_000.0
                ))
                .strong()
                .color(palette.accent),
            );
            if ui
                .small_button(icons::EDIT.label(tr(key::BANDPLAN_MENU, lang)))
                .clicked()
            {
                actions.push(BandmapAction::OpenBandplanEditor);
            }
        });
        ui.label(
            egui::RichText::new(tr(key::BANDMAP_LEGEND_STATUS, lang))
                .size(11.0)
                .color(palette.text_muted),
        );

        // 2. Skala częstotliwości (klik — strojenie, przeciąganie przy powiększeniu — przewijanie).
        let desired_size = egui::vec2(ui.available_width(), 100.0);
        let (rect, response) = ui.allocate_exact_size(desired_size, egui::Sense::click_and_drag());
        // AccessKit: jedna zbiorcza etykieta płótna, składana tylko przy aktywnym czytniku.
        a11y::canvas_summary(&response, || {
            Msg::new(key::A11Y_BANDMAP_CANVAS)
                .arg("band", view.band.name)
                .arg("from", format!("{:.3}", (min_freq as f64) / 1_000_000.0))
                .arg("to", format!("{:.3}", (max_freq as f64) / 1_000_000.0))
                .arg("spots", view.spots.len())
                .text(lang)
        });
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let fraction = ((pos.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
            actions.push(BandmapAction::Tune(
                min_freq + (fraction * freq_span) as u64,
            ));
        }
        if pane.zoom > 1 && (response.dragged() || response.drag_stopped()) {
            let shift = -(response.drag_delta().x / rect.width()) * freq_span;
            let center = (min_freq + (max_freq - min_freq) / 2) as f64 + f64::from(shift);
            actions.push(BandmapAction::Pan(
                pane.id,
                center.max(0.0) as u64,
                response.drag_stopped(),
            ));
        }

        if ui.is_rect_visible(rect) {
            // `10B.1i`: wszystko z płótna (etykiety, linie, znaczniki VFO/split) jest przycinane
            // do jego prostokąta — nic nie wychodzi na listę stacji pod skalą.
            let painter = ui.painter_at(rect);
            let x_of = |hz: u64| {
                rect.min.x
                    + ((hz.saturating_sub(min_freq)) as f32 / freq_span).clamp(0.0, 1.0)
                        * rect.width()
            };
            painter.rect_filled(rect, 4.0, palette.surface_bg);
            painter.rect_stroke(
                rect,
                4.0,
                egui::Stroke::new(1.0_f32, palette.border),
                egui::StrokeKind::Inside,
            );

            // Wycinki pasma wg planu pasm użytkownika.
            if let Some(band) = app.config.active_bandplan().band(view.band.name) {
                for seg in &band.segments {
                    if seg.end_hz < min_freq || seg.start_hz > max_freq {
                        continue;
                    }
                    let seg_rect = egui::Rect::from_min_max(
                        egui::pos2(x_of(seg.start_hz.max(min_freq)), rect.min.y + 4.0),
                        egui::pos2(x_of(seg.end_hz.min(max_freq)), rect.min.y + 24.0),
                    );
                    let (color, text_color) = segment_colors(&palette.segments, seg.mode);
                    painter.rect_filled(seg_rect, 2.0, color);
                    painter.text(
                        seg_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        &seg.label,
                        egui::FontId::monospace(10.0),
                        text_color,
                    );
                }
            }

            // Linie siatki częstotliwości.
            let step_hz = if freq_span > 1_000_000.0 {
                100_000
            } else if freq_span > 300_000.0 {
                50_000
            } else if freq_span > 60_000.0 {
                10_000
            } else {
                5_000
            };
            let mut tick_hz = min_freq.div_ceil(step_hz) * step_hz;
            while tick_hz < max_freq {
                let x_pos = x_of(tick_hz);
                painter.line_segment(
                    [
                        egui::pos2(x_pos, rect.min.y + 26.0),
                        egui::pos2(x_pos, rect.max.y - 18.0),
                    ],
                    egui::Stroke::new(1.0_f32, palette.border_subtle),
                );
                painter.text(
                    egui::pos2(x_pos, rect.max.y - 10.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{:.3}", (tick_hz as f64) / 1_000_000.0),
                    egui::FontId::monospace(9.0),
                    palette.text_muted,
                );
                tick_hz += step_hz;
            }

            // 3. Spoty klastra z indeksu pasma (rosnąco po częstotliwości), etykiety w liniach,
            // żeby się nie nakładały. `10B.1i`: tylko tyle linii, ile mieści się nad osią; stos
            // wyższy niż płótno kończy w ostatniej linii znacznik `+N` (lista znaków w podpowiedzi).
            let visible: Vec<&DxSpot> = view
                .spots
                .iter()
                .map(|n| &spots[*n])
                .filter(|spot| (min_freq..=max_freq).contains(&spot_hz(spot)))
                .collect();
            let placed: Vec<(f32, f32)> = visible
                .iter()
                .map(|spot| {
                    let half_width = (spot.dx_call.len() as f32) * 5.0_f32 + 4.0;
                    (x_of(spot_hz(spot)), half_width)
                })
                .collect();
            let lane_y = |lane: usize| rect.min.y + LABEL_TOP + (lane as f32) * LABEL_LANE;
            let stack = stack_labels(&placed, label_lanes(rect.height()), LABEL_GAP);
            for ((spot, (x_pos, _)), lane) in visible.iter().zip(&placed).zip(&stack.lanes) {
                painter.line_segment(
                    [
                        egui::pos2(*x_pos, rect.min.y + 24.0),
                        egui::pos2(*x_pos, rect.max.y - 20.0),
                    ],
                    egui::Stroke::new(1.5_f32, palette.warning),
                );
                if let Some(lane) = lane {
                    painter.text(
                        egui::pos2(*x_pos, lane_y(*lane)),
                        egui::Align2::CENTER_CENTER,
                        &spot.dx_call,
                        egui::FontId::proportional(10.0),
                        palette.warning,
                    );
                }
            }
            for overflow in &stack.overflow {
                let marker = painter.text(
                    egui::pos2(overflow.x, lane_y(overflow.lane)),
                    egui::Align2::CENTER_CENTER,
                    format!("+{}", overflow.members.len()),
                    egui::FontId::proportional(10.0),
                    palette.text_primary,
                );
                if response
                    .hover_pos()
                    .is_some_and(|pos| marker.expand(3.0).contains(pos))
                {
                    let calls: Vec<&str> = overflow
                        .members
                        .iter()
                        .map(|n| visible[*n].dx_call.as_str())
                        .collect();
                    response.clone().on_hover_text_at_pointer(calls.join(", "));
                }
            }

            // 4. Znaczniki VFO i split — tylko na paśmie, w którym leżą.
            if view.vfo_marker {
                let vfo_x = x_of(app.cat.rig_state.frequency_hz);
                painter.line_segment(
                    [egui::pos2(vfo_x, rect.min.y), egui::pos2(vfo_x, rect.max.y)],
                    egui::Stroke::new(2.5_f32, palette.vfo_a),
                );
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        egui::pos2(vfo_x - 5.0, rect.min.y),
                        egui::pos2(vfo_x + 5.0, rect.min.y),
                        egui::pos2(vfo_x, rect.min.y + 8.0),
                    ],
                    palette.vfo_a,
                    egui::Stroke::NONE,
                ));
            }
            if let Some(tx_hz) = view.split_marker {
                let tx_x = x_of(tx_hz);
                painter.line_segment(
                    [egui::pos2(tx_x, rect.min.y), egui::pos2(tx_x, rect.max.y)],
                    egui::Stroke::new(1.5_f32, palette.vfo_b),
                );
            }
        }

        // 5. Lista aktywnych stacji pasma z natychmiastowym QSY.
        ui.add_space(8.0);
        ui.label(egui::RichText::new(tr(key::BANDMAP_ACTIVE_STATIONS_HEADING, lang)).strong());
        egui::ScrollArea::vertical()
            .max_height(140.0)
            .show(ui, |ui| {
                egui::Grid::new("band_spots_grid")
                    .striped(true)
                    .num_columns(5)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(tr(key::QSO_CALLSIGN, lang)).strong());
                        ui.label(egui::RichText::new(tr(key::CLUSTER_FREQ, lang)).strong());
                        ui.label(egui::RichText::new(tr(key::CLUSTER_COMMENT, lang)).strong());
                        ui.label(egui::RichText::new(tr(key::CLUSTER_TIME, lang)).strong());
                        ui.label(egui::RichText::new(tr(key::BANDMAP_COL_TUNE, lang)).strong());
                        ui.end_row();
                        for spot in view.spots.iter().map(|n| &spots[*n]) {
                            ui.label(
                                egui::RichText::new(&spot.dx_call)
                                    .strong()
                                    .color(palette.accent),
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:.3} MHz",
                                    spot.frequency_khz / 1000.0
                                ))
                                .monospace(),
                            );
                            ui.label(&spot.comment);
                            ui.label(egui::RichText::new(&spot.time_utc).weak());
                            if ui
                                .button(egui::RichText::new("QSY 📻").color(palette.success))
                                .clicked()
                            {
                                actions.push(BandmapAction::TuneSpot(Box::new(spot.clone())));
                            }
                            ui.end_row();
                        }
                    });
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(call: &str, khz: f64, at: i64) -> DxSpot {
        DxSpot {
            spotter: "SP6INA".into(),
            frequency_khz: khz,
            dx_call: call.into(),
            comment: String::new(),
            time_utc: "1200".into(),
            band: String::new(),
            is_ft8: false,
            is_skimmer: false,
            received_at: at,
            coords: None,
            award: None,
            origin: crate::cluster::aggregator::SpotOrigin::default(),
            rbn: None,
        }
    }

    #[test]
    fn v150_band_spot_index_groups_by_band_and_rebuilds_only_on_changes() {
        let mut spots = vec![
            spot("B", 14_070.0, 3),
            spot("A", 14_010.0, 2),
            spot("C", 7_030.0, 1),
            spot("X", 12_000.0, 0),
        ];
        let mut index = BandSpotIndex::default();
        let mut version = 0u64;
        assert!(index.refresh(&spots, version));
        assert!(!index.refresh(&spots, version), "same version — no rebuild");
        let calls = |index: &BandSpotIndex, spots: &[DxSpot], band: &str| -> Vec<String> {
            index
                .in_band(band)
                .iter()
                .map(|n| spots[*n].dx_call.clone())
                .collect()
        };
        assert_eq!(
            calls(&index, &spots, "20m"),
            ["A", "B"],
            "ascending frequency"
        );
        assert_eq!(calls(&index, &spots, "40m"), ["C"]);
        assert_eq!(index.in_band("10m"), [0_usize; 0]);
        // Każda zmiana listy (nowy spot, odświeżenie, przycięcie, wyczyszczenie) przebudowuje.
        spots.insert(0, spot("D", 7_010.0, 4));
        version += 1;
        assert!(index.refresh(&spots, version));
        assert_eq!(calls(&index, &spots, "40m"), ["D", "C"]);
        let replaced = spots.remove(1);
        spots.insert(0, spot(&replaced.dx_call, replaced.frequency_khz, 5));
        version += 1;
        assert!(index.refresh(&spots, version));
        spots.truncate(2);
        version += 1;
        assert!(index.refresh(&spots, version));
        assert_eq!(calls(&index, &spots, "20m"), ["B"]);
        spots.clear();
        version += 1;
        assert!(index.refresh(&spots, version));
        assert_eq!(index.in_band("20m"), [0_usize; 0]);
        assert_eq!(index.rebuilds, 5);
    }

    /// `10B.1b` (`B-14`): spot ze środka listy zmienia pasmo, a długość i skrajne spoty są
    /// identyczne — dawny odcisk (`len`, pierwszy, ostatni) nie widział zmiany; wersja listy
    /// wymusza przebudowę i spot trafia do właściwego paska.
    #[test]
    fn b_14_a_middle_spot_change_rebuilds_the_index() {
        let mut spots = vec![
            spot("A", 14_010.0, 3),
            spot("M", 14_020.0, 2),
            spot("Z", 14_030.0, 1),
        ];
        let mut index = BandSpotIndex::default();
        assert!(index.refresh(&spots, 0));
        spots[1] = spot("M", 7_020.0, 2);
        assert!(index.refresh(&spots, 1), "the version changed");
        let forty: Vec<&str> = index
            .in_band("40m")
            .iter()
            .map(|n| spots[*n].dx_call.as_str())
            .collect();
        assert_eq!(forty, ["M"]);
    }

    /// `10B.1i`: stos wyższy niż płótno kończy się znacznikiem `+N` w ostatniej linii; etykiety
    /// obok stosu (bez nakładania) zostają widoczne w każdej linii.
    #[test]
    fn b1i_label_stack_overflows_into_one_marker() {
        assert_eq!(label_lanes(100.0), 3);
        assert_eq!(label_lanes(40.0), 1);
        let mut labels = vec![(100.0, 20.0); 20];
        labels.push((400.0, 20.0));
        labels.extend([(700.0, 20.0); 3]);
        let stack = stack_labels(&labels, 3, 6.0);
        let shown: Vec<usize> = stack.lanes.iter().flatten().copied().collect();
        assert!(shown.iter().all(|lane| *lane < 3), "{shown:?}");
        assert_eq!(stack.lanes[..2], [Some(0), Some(1)]);
        assert_eq!(stack.overflow.len(), 1);
        let marker = &stack.overflow[0];
        assert_eq!(
            (marker.x, marker.lane, marker.members.len()),
            (100.0, 2, 18)
        );
        assert_eq!(stack.lanes[20], Some(0), "a separate spot keeps its label");
        assert_eq!(
            stack.lanes[21..],
            [Some(0), Some(1), Some(2)],
            "a full stack fits"
        );
        assert_eq!(
            stack_labels(&labels[20..], 3, 6.0).overflow,
            Vec::new(),
            "no marker without overflow"
        );
    }
}
