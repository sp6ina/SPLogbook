// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

use eframe::egui::Color32;

/// Zestaw kolorów przypisanych do pasm amatorskich.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandColors {
    pub b160m: Color32,
    pub b80m: Color32,
    pub b60m: Color32,
    pub b40m: Color32,
    pub b30m: Color32,
    pub b20m: Color32,
    pub b17m: Color32,
    pub b15m: Color32,
    pub b12m: Color32,
    pub b10m: Color32,
    pub b6m: Color32,
    pub b4m: Color32,
    pub b2m: Color32,
    pub b70cm: Color32,
    pub b23cm: Color32,
    pub other: Color32,
}

/// Kolory segmentów pasma (np. w Bandmapie).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SegmentColors {
    pub cw: Color32,
    pub cw_text: Color32,
    pub phone: Color32,
    pub phone_text: Color32,
    pub data: Color32,
    pub data_text: Color32,
    pub fm: Color32,
    pub fm_text: Color32,
    pub beacon: Color32,
    pub beacon_text: Color32,
}

/// Kolory widoku mapy świata (World Map).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapColors {
    pub ocean: Color32,
    pub land: Color32,
    pub graticule: Color32,
    pub axis: Color32,
    pub ocean_text: Color32,
    pub night_overlay: Color32,
    pub terminator: Color32,
    pub sun: Color32,
    pub sun_halo: Color32,
    pub moon: Color32,
    pub beam_fill: Color32,
    pub beam_stroke: Color32,
    pub compass_ring: Color32,
    pub compass_text: Color32,
    pub qso_marker: Color32,
    pub qso_marker_confirmed: Color32,
    /// Cienki obrys linii brzegowej (Natural Earth).
    pub coastline: Color32,
    /// Subtelna siatka pól Maidenhead (i jej etykiety).
    pub locator_grid: Color32,
}

/// Kolory statusów spotów w kolejności `SpotMark::index`; `None` — kolor motywu.
pub type SpotPalette = [Option<Color32>; 13];

/// Gotowy zestaw kolorów (paleta) powiązany z motywem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Czy motyw bazuje na ciemnym tle (wpływa na dobór domyślnych `egui::Visuals`).
    pub is_dark: bool,

    // Główne tokeny interfejsu
    pub accent: Color32,
    pub accent_alt: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub info: Color32,

    pub panel_bg: Color32,
    pub window_bg: Color32,
    pub surface_bg: Color32,
    pub subtle_bg: Color32,
    pub extreme_bg: Color32,

    pub border: Color32,
    pub border_subtle: Color32,

    pub text_primary: Color32,
    pub text_muted: Color32,
    pub text_subtle: Color32,

    pub selection_bg: Color32,
    pub selection_text: Color32,

    // Tokeny operacyjne i radiowe
    pub tx: Color32,
    pub rx: Color32,
    pub split: Color32,
    pub dupe: Color32,
    pub multiplier: Color32,
    pub new_call: Color32,
    pub vfo_a: Color32,
    pub vfo_b: Color32,

    // Statusy QSL i Sync
    pub qsl_rcvd: Color32,
    pub qsl_sent: Color32,
    pub qsl_queued: Color32,
    pub sync_synced: Color32,
    pub sync_syncing: Color32,
    pub sync_error: Color32,

    // Podgrupy
    pub bands: BandColors,
    pub segments: SegmentColors,
    pub map: MapColors,

    /// Kolory statusów spotów wybrane przez operatora.
    pub spots: SpotPalette,
}

impl Palette {
    /// Zwraca kolor przypisany do pasma radiowego.
    pub fn band_color(&self, band: &str) -> Color32 {
        let b = band.trim().to_ascii_lowercase();
        match b.as_str() {
            "160m" => self.bands.b160m,
            "80m" => self.bands.b80m,
            "60m" => self.bands.b60m,
            "40m" => self.bands.b40m,
            "30m" => self.bands.b30m,
            "20m" => self.bands.b20m,
            "17m" => self.bands.b17m,
            "15m" => self.bands.b15m,
            "12m" => self.bands.b12m,
            "10m" => self.bands.b10m,
            "6m" => self.bands.b6m,
            "4m" => self.bands.b4m,
            "2m" => self.bands.b2m,
            "70cm" => self.bands.b70cm,
            "23cm" => self.bands.b23cm,
            _ => self.bands.other,
        }
    }

    /// Zwraca kolor serii danych dla wykresów i statystyk o zadanym indeksie.
    pub fn series(&self, idx: usize) -> Color32 {
        let series_colors = if self.is_dark {
            [
                self.accent,
                self.accent_alt,
                self.success,
                self.warning,
                Color32::from_rgb(244, 114, 182), // pink
                Color32::from_rgb(45, 212, 191),  // teal
                Color32::from_rgb(251, 146, 60),  // orange
                Color32::from_rgb(167, 139, 250), // indigo
            ]
        } else {
            [
                self.accent,
                self.accent_alt,
                self.success,
                self.warning,
                Color32::from_rgb(190, 24, 93),  // dark pink
                Color32::from_rgb(15, 118, 110), // dark teal
                Color32::from_rgb(194, 65, 12),  // dark orange
                Color32::from_rgb(109, 40, 217), // dark indigo
            ]
        };
        series_colors[idx % series_colors.len()]
    }

    /// Mapuje wartość znormalizowaną (0..1) na kolor waterfallu:
    /// czarny → granat → cyjan → zielony → żółty → czerwony.
    pub fn waterfall_color(&self, t: f32) -> Color32 {
        waterfall_color_impl(t)
    }
}

/// Mapuje wartość znormalizowaną (0..1) na kolor waterfallu:
/// czarny → granat → cyjan → zielony → żółty → czerwony.
pub fn waterfall_color(t: f32) -> Color32 {
    waterfall_color_impl(t)
}

fn waterfall_color_impl(t: f32) -> Color32 {
    let value = t.clamp(0.0, 1.0);
    let stops: [(f32, (u8, u8, u8)); 6] = [
        (0.00, (0, 0, 0)),
        (0.25, (0, 0, 128)),
        (0.50, (0, 200, 255)),
        (0.68, (0, 230, 0)),
        (0.85, (255, 230, 0)),
        (1.00, (255, 0, 0)),
    ];
    for window in stops.windows(2) {
        let (t0, c0) = window[0];
        let (t1, c1) = window[1];
        if value <= t1 {
            let frac = if t1 > t0 {
                (value - t0) / (t1 - t0)
            } else {
                0.0
            };
            let frac = frac.clamp(0.0, 1.0);
            let red = lerp_u8(c0.0, c1.0, frac);
            let green = lerp_u8(c0.1, c1.1, frac);
            let blue = lerp_u8(c0.2, c1.2, frac);
            return Color32::from_rgb(red, green, blue);
        }
    }
    Color32::from_rgb(255, 0, 0)
}

/// Paleta kolorów wodospadu (wybierana z paska narzędzi panelu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaterfallPalette {
    /// Czarny → granat → cyjan → zielony → żółty → czerwony.
    #[default]
    Classic,
    Inferno,
    Viridis,
    /// Czarny → granat → niebieski → cyjan → biały (styl wyświetlaczy Icom).
    IcomBlue,
    /// Wysoki kontrast: czarny → fiolet → błękit → żółty → biały.
    HighContrast,
}

impl WaterfallPalette {
    pub const ALL: [WaterfallPalette; 5] = [
        WaterfallPalette::Classic,
        WaterfallPalette::Inferno,
        WaterfallPalette::Viridis,
        WaterfallPalette::IcomBlue,
        WaterfallPalette::HighContrast,
    ];

    fn stops(self) -> &'static [(f32, (u8, u8, u8))] {
        match self {
            WaterfallPalette::Classic => &[
                (0.00, (0, 0, 0)),
                (0.25, (0, 0, 128)),
                (0.50, (0, 200, 255)),
                (0.68, (0, 230, 0)),
                (0.85, (255, 230, 0)),
                (1.00, (255, 0, 0)),
            ],
            WaterfallPalette::Inferno => &[
                (0.00, (0, 0, 4)),
                (0.25, (87, 16, 110)),
                (0.50, (188, 55, 84)),
                (0.75, (249, 142, 9)),
                (1.00, (252, 255, 164)),
            ],
            WaterfallPalette::Viridis => &[
                (0.00, (68, 1, 84)),
                (0.25, (59, 82, 139)),
                (0.50, (33, 145, 140)),
                (0.75, (94, 201, 98)),
                (1.00, (253, 231, 37)),
            ],
            WaterfallPalette::IcomBlue => &[
                (0.00, (0, 0, 0)),
                (0.30, (0, 0, 110)),
                (0.55, (0, 70, 220)),
                (0.80, (0, 210, 255)),
                (1.00, (255, 255, 255)),
            ],
            WaterfallPalette::HighContrast => &[
                (0.00, (0, 0, 0)),
                (0.25, (60, 0, 170)),
                (0.50, (0, 160, 255)),
                (0.75, (255, 255, 0)),
                (1.00, (255, 255, 255)),
            ],
        }
    }

    /// Stabilny identyfikator (do zapisu ustawień).
    pub fn id(self) -> &'static str {
        match self {
            WaterfallPalette::Classic => "classic",
            WaterfallPalette::Inferno => "inferno",
            WaterfallPalette::Viridis => "viridis",
            WaterfallPalette::IcomBlue => "icom_blue",
            WaterfallPalette::HighContrast => "high_contrast",
        }
    }

    /// Kolor dla znormalizowanej wartości; NaN i wartości spoza 0..1 są obcinane (bez paniki).
    pub fn color(self, t: f32) -> Color32 {
        let value = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let stops = self.stops();
        for window in stops.windows(2) {
            let (t0, c0) = window[0];
            let (t1, c1) = window[1];
            if value <= t1 {
                let frac = if t1 > t0 {
                    ((value - t0) / (t1 - t0)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                return Color32::from_rgb(
                    lerp_u8(c0.0, c1.0, frac),
                    lerp_u8(c0.1, c1.1, frac),
                    lerp_u8(c0.2, c1.2, frac),
                );
            }
        }
        let (_, last) = stops[stops.len() - 1];
        Color32::from_rgb(last.0, last.1, last.2)
    }
}

#[inline]
fn lerp_u8(a: u8, b: u8, f: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * f).round() as u8
}

/// Gotowe, predefiniowane motywy kolorystyczne aplikacji.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreset {
    /// Domyślny ciemny motyw operatorski — wysoki kontrast, niebiesko-cyjanowy
    /// akcent, zaprojektowany do wielogodzinnej pracy nocnej/kontestowej bez
    /// zmęczenia oczu.
    #[default]
    OperatorDark,
    /// Jasny motyw dzienny — czytelny w jasnych pomieszczeniach i przy słońcu.
    Daylight,
    /// Motyw wysokiego kontrastu, bezpieczny dla osób z daltonizmem.
    HighContrast,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 3] = [
        ThemePreset::OperatorDark,
        ThemePreset::Daylight,
        ThemePreset::HighContrast,
    ];

    /// Stabilny identyfikator używany do zapisu w konfiguracji stacji.
    pub fn id(&self) -> &'static str {
        match self {
            ThemePreset::OperatorDark => "operator_dark",
            ThemePreset::Daylight => "daylight",
            ThemePreset::HighContrast => "high_contrast",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "daylight" => ThemePreset::Daylight,
            "high_contrast" => ThemePreset::HighContrast,
            _ => ThemePreset::OperatorDark,
        }
    }

    pub fn label(&self, lang: crate::core::i18n::Language) -> &'static str {
        match self {
            ThemePreset::OperatorDark => {
                crate::core::i18n::tr(crate::core::i18n::key::THEME_PRESET_DARK_LABEL, lang)
            }
            ThemePreset::Daylight => {
                crate::core::i18n::tr(crate::core::i18n::key::THEME_PRESET_LIGHT_LABEL, lang)
            }
            ThemePreset::HighContrast => {
                crate::core::i18n::tr(crate::core::i18n::key::THEME_PRESET_CONTRAST_LABEL, lang)
            }
        }
    }

    pub fn description(&self, lang: crate::core::i18n::Language) -> &'static str {
        match self {
            ThemePreset::OperatorDark => {
                crate::core::i18n::tr(crate::core::i18n::key::THEME_PRESET_DARK_DESC, lang)
            }
            ThemePreset::Daylight => {
                crate::core::i18n::tr(crate::core::i18n::key::THEME_PRESET_LIGHT_DESC, lang)
            }
            ThemePreset::HighContrast => {
                crate::core::i18n::tr(crate::core::i18n::key::THEME_PRESET_CONTRAST_DESC, lang)
            }
        }
    }

    pub fn is_dark(&self) -> bool {
        match self {
            ThemePreset::OperatorDark | ThemePreset::HighContrast => true,
            ThemePreset::Daylight => false,
        }
    }

    pub fn palette(&self) -> Palette {
        match self {
            ThemePreset::OperatorDark => Palette {
                is_dark: true,
                accent: Color32::from_rgb(56, 189, 248),
                accent_alt: Color32::from_rgb(196, 136, 255),
                success: Color32::from_rgb(34, 197, 94),
                warning: Color32::from_rgb(234, 179, 8),
                danger: Color32::from_rgb(248, 113, 113),
                info: Color32::from_rgb(56, 189, 248),
                panel_bg: Color32::from_rgb(15, 23, 42),
                window_bg: Color32::from_rgb(30, 41, 59),
                surface_bg: Color32::from_rgb(20, 29, 47),
                subtle_bg: Color32::from_rgb(24, 34, 53),
                extreme_bg: Color32::from_rgb(8, 12, 20),
                border: Color32::from_rgb(51, 65, 85),
                border_subtle: Color32::from_rgb(30, 41, 59),
                text_primary: Color32::from_rgb(226, 232, 240),
                text_muted: Color32::from_rgb(148, 163, 184),
                text_subtle: Color32::from_rgb(130, 146, 168),
                selection_bg: Color32::from_rgb(56, 189, 248),
                selection_text: Color32::BLACK,
                tx: Color32::from_rgb(248, 113, 113),
                rx: Color32::from_rgb(34, 197, 94),
                split: Color32::from_rgb(234, 179, 8),
                dupe: Color32::from_rgb(248, 113, 113),
                multiplier: Color32::from_rgb(234, 179, 8),
                new_call: Color32::from_rgb(56, 189, 248),
                vfo_a: Color32::from_rgb(56, 189, 248),
                vfo_b: Color32::from_rgb(196, 136, 255),
                qsl_rcvd: Color32::from_rgb(34, 197, 94),
                qsl_sent: Color32::from_rgb(56, 189, 248),
                qsl_queued: Color32::from_rgb(234, 179, 8),
                sync_synced: Color32::from_rgb(34, 197, 94),
                sync_syncing: Color32::from_rgb(234, 179, 8),
                sync_error: Color32::from_rgb(248, 113, 113),
                bands: BandColors {
                    b160m: Color32::from_rgb(192, 132, 252),
                    b80m: Color32::from_rgb(168, 85, 247),
                    b60m: Color32::from_rgb(129, 140, 248),
                    b40m: Color32::from_rgb(96, 165, 250),
                    b30m: Color32::from_rgb(56, 189, 248),
                    b20m: Color32::from_rgb(45, 212, 191),
                    b17m: Color32::from_rgb(52, 211, 153),
                    b15m: Color32::from_rgb(74, 222, 128),
                    b12m: Color32::from_rgb(163, 230, 53),
                    b10m: Color32::from_rgb(250, 204, 21),
                    b6m: Color32::from_rgb(251, 146, 60),
                    b4m: Color32::from_rgb(248, 113, 113),
                    b2m: Color32::from_rgb(244, 114, 182),
                    b70cm: Color32::from_rgb(232, 121, 249),
                    b23cm: Color32::from_rgb(217, 70, 239),
                    other: Color32::from_rgb(148, 163, 184),
                },
                segments: SegmentColors {
                    cw: Color32::from_rgb(14, 116, 144),
                    cw_text: Color32::WHITE,
                    phone: Color32::from_rgb(15, 118, 110),
                    phone_text: Color32::WHITE,
                    data: Color32::from_rgb(109, 40, 217),
                    data_text: Color32::WHITE,
                    fm: Color32::from_rgb(180, 83, 9),
                    fm_text: Color32::WHITE,
                    beacon: Color32::from_rgb(161, 98, 7),
                    beacon_text: Color32::WHITE,
                },
                spots: SpotPalette::default(),
                map: MapColors {
                    ocean: Color32::from_rgb(15, 23, 42),
                    land: Color32::from_rgb(33, 44, 66),
                    graticule: Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                    axis: Color32::from_rgba_unmultiplied(56, 189, 248, 45),
                    ocean_text: Color32::from_rgba_unmultiplied(148, 163, 184, 25),
                    night_overlay: Color32::from_rgba_unmultiplied(3, 7, 18, 120),
                    terminator: Color32::from_rgba_unmultiplied(251, 191, 36, 170),
                    sun: Color32::from_rgb(250, 204, 21),
                    sun_halo: Color32::from_rgba_unmultiplied(245, 158, 11, 60),
                    moon: Color32::from_rgb(226, 232, 240),
                    beam_fill: Color32::from_rgba_unmultiplied(56, 189, 248, 55),
                    beam_stroke: Color32::from_rgba_unmultiplied(56, 189, 248, 140),
                    compass_ring: Color32::from_rgba_unmultiplied(56, 189, 248, 100),
                    compass_text: Color32::from_rgb(56, 189, 248),
                    qso_marker: Color32::from_rgb(244, 63, 94),
                    qso_marker_confirmed: Color32::from_rgb(34, 197, 94),
                    coastline: Color32::from_rgb(100, 116, 139),
                    locator_grid: Color32::from_rgba_unmultiplied(148, 163, 184, 45),
                },
            },
            ThemePreset::Daylight => Palette {
                is_dark: false,
                accent: Color32::from_rgb(29, 78, 216),
                accent_alt: Color32::from_rgb(124, 58, 237),
                success: Color32::from_rgb(22, 101, 52),
                warning: Color32::from_rgb(140, 85, 0),
                danger: Color32::from_rgb(185, 28, 28),
                info: Color32::from_rgb(3, 105, 161),
                panel_bg: Color32::from_rgb(248, 250, 252),
                window_bg: Color32::from_rgb(255, 255, 255),
                surface_bg: Color32::from_rgb(241, 245, 249),
                subtle_bg: Color32::from_rgb(226, 232, 240),
                extreme_bg: Color32::from_rgb(233, 236, 241),
                border: Color32::from_rgb(203, 213, 225),
                border_subtle: Color32::from_rgb(226, 232, 240),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_muted: Color32::from_rgb(71, 85, 105),
                text_subtle: Color32::from_rgb(82, 96, 117),
                selection_bg: Color32::from_rgb(29, 78, 216),
                selection_text: Color32::WHITE,
                tx: Color32::from_rgb(185, 28, 28),
                rx: Color32::from_rgb(22, 101, 52),
                split: Color32::from_rgb(140, 85, 0),
                dupe: Color32::from_rgb(185, 28, 28),
                multiplier: Color32::from_rgb(140, 85, 0),
                new_call: Color32::from_rgb(29, 78, 216),
                vfo_a: Color32::from_rgb(29, 78, 216),
                vfo_b: Color32::from_rgb(124, 58, 237),
                qsl_rcvd: Color32::from_rgb(22, 101, 52),
                qsl_sent: Color32::from_rgb(29, 78, 216),
                qsl_queued: Color32::from_rgb(140, 85, 0),
                sync_synced: Color32::from_rgb(22, 101, 52),
                sync_syncing: Color32::from_rgb(140, 85, 0),
                sync_error: Color32::from_rgb(185, 28, 28),
                bands: BandColors {
                    b160m: Color32::from_rgb(147, 51, 234),
                    b80m: Color32::from_rgb(126, 34, 206),
                    b60m: Color32::from_rgb(79, 70, 229),
                    b40m: Color32::from_rgb(29, 78, 216),
                    b30m: Color32::from_rgb(2, 132, 199),
                    b20m: Color32::from_rgb(15, 118, 110),
                    b17m: Color32::from_rgb(4, 120, 87),
                    b15m: Color32::from_rgb(21, 128, 61),
                    b12m: Color32::from_rgb(101, 163, 13),
                    b10m: Color32::from_rgb(161, 98, 7),
                    b6m: Color32::from_rgb(194, 65, 12),
                    b4m: Color32::from_rgb(185, 28, 28),
                    b2m: Color32::from_rgb(190, 24, 93),
                    b70cm: Color32::from_rgb(162, 28, 175),
                    b23cm: Color32::from_rgb(134, 25, 143),
                    other: Color32::from_rgb(71, 85, 105),
                },
                segments: SegmentColors {
                    cw: Color32::from_rgb(14, 116, 144),
                    cw_text: Color32::WHITE,
                    phone: Color32::from_rgb(15, 118, 110),
                    phone_text: Color32::WHITE,
                    data: Color32::from_rgb(109, 40, 217),
                    data_text: Color32::WHITE,
                    fm: Color32::from_rgb(180, 83, 9),
                    fm_text: Color32::WHITE,
                    beacon: Color32::from_rgb(161, 98, 7),
                    beacon_text: Color32::WHITE,
                },
                spots: SpotPalette::default(),
                map: MapColors {
                    ocean: Color32::from_rgb(240, 249, 255),
                    land: Color32::from_rgb(203, 213, 225),
                    graticule: Color32::from_rgba_unmultiplied(100, 116, 139, 35),
                    axis: Color32::from_rgba_unmultiplied(37, 99, 235, 60),
                    ocean_text: Color32::from_rgba_unmultiplied(71, 85, 105, 45),
                    night_overlay: Color32::from_rgba_unmultiplied(15, 23, 42, 70),
                    terminator: Color32::from_rgba_unmultiplied(180, 130, 5, 200),
                    sun: Color32::from_rgb(217, 119, 6),
                    sun_halo: Color32::from_rgba_unmultiplied(245, 158, 11, 70),
                    moon: Color32::from_rgb(71, 85, 105),
                    beam_fill: Color32::from_rgba_unmultiplied(37, 99, 235, 45),
                    beam_stroke: Color32::from_rgba_unmultiplied(37, 99, 235, 160),
                    compass_ring: Color32::from_rgba_unmultiplied(37, 99, 235, 120),
                    compass_text: Color32::from_rgb(37, 99, 235),
                    qso_marker: Color32::from_rgb(225, 29, 72),
                    qso_marker_confirmed: Color32::from_rgb(21, 128, 61),
                    coastline: Color32::from_rgb(100, 116, 139),
                    locator_grid: Color32::from_rgba_unmultiplied(71, 85, 105, 55),
                },
            },
            ThemePreset::HighContrast => Palette {
                is_dark: true,
                accent: Color32::from_rgb(255, 191, 0),
                accent_alt: Color32::from_rgb(0, 200, 255),
                success: Color32::from_rgb(0, 220, 255),
                warning: Color32::from_rgb(255, 191, 0),
                danger: Color32::from_rgb(255, 110, 110),
                info: Color32::from_rgb(0, 200, 255),
                panel_bg: Color32::from_rgb(0, 0, 0),
                window_bg: Color32::from_rgb(18, 18, 18),
                surface_bg: Color32::from_rgb(10, 10, 10),
                subtle_bg: Color32::from_rgb(24, 24, 24),
                extreme_bg: Color32::from_rgb(0, 0, 0),
                border: Color32::from_rgb(255, 255, 255),
                border_subtle: Color32::from_rgb(160, 160, 160),
                text_primary: Color32::from_rgb(255, 255, 255),
                text_muted: Color32::from_rgb(210, 210, 210),
                text_subtle: Color32::from_rgb(180, 180, 180),
                selection_bg: Color32::from_rgb(255, 191, 0),
                selection_text: Color32::BLACK,
                tx: Color32::from_rgb(255, 121, 198),
                rx: Color32::from_rgb(0, 200, 255),
                split: Color32::from_rgb(255, 191, 0),
                dupe: Color32::from_rgb(255, 110, 110),
                multiplier: Color32::from_rgb(255, 191, 0),
                new_call: Color32::from_rgb(0, 200, 255),
                vfo_a: Color32::from_rgb(255, 191, 0),
                vfo_b: Color32::from_rgb(0, 200, 255),
                qsl_rcvd: Color32::from_rgb(0, 200, 255),
                qsl_sent: Color32::from_rgb(255, 191, 0),
                qsl_queued: Color32::from_rgb(255, 255, 255),
                sync_synced: Color32::from_rgb(0, 200, 255),
                sync_syncing: Color32::from_rgb(255, 191, 0),
                sync_error: Color32::from_rgb(255, 110, 110),
                bands: BandColors {
                    b160m: Color32::from_rgb(0, 200, 255),
                    b80m: Color32::from_rgb(0, 220, 255),
                    b60m: Color32::from_rgb(100, 220, 255),
                    b40m: Color32::from_rgb(150, 230, 255),
                    b30m: Color32::from_rgb(200, 240, 255),
                    b20m: Color32::from_rgb(255, 255, 255),
                    b17m: Color32::from_rgb(255, 240, 180),
                    b15m: Color32::from_rgb(255, 230, 140),
                    b12m: Color32::from_rgb(255, 215, 80),
                    b10m: Color32::from_rgb(255, 191, 0),
                    b6m: Color32::from_rgb(255, 170, 0),
                    b4m: Color32::from_rgb(255, 150, 0),
                    b2m: Color32::from_rgb(255, 130, 0),
                    b70cm: Color32::from_rgb(255, 200, 200),
                    b23cm: Color32::from_rgb(255, 220, 220),
                    other: Color32::from_rgb(220, 220, 220),
                },
                segments: SegmentColors {
                    cw: Color32::from_rgb(0, 180, 230),
                    cw_text: Color32::BLACK,
                    phone: Color32::from_rgb(255, 191, 0),
                    phone_text: Color32::BLACK,
                    data: Color32::from_rgb(0, 220, 255),
                    data_text: Color32::BLACK,
                    fm: Color32::from_rgb(255, 220, 80),
                    fm_text: Color32::BLACK,
                    beacon: Color32::from_rgb(255, 255, 255),
                    beacon_text: Color32::BLACK,
                },
                spots: SpotPalette::default(),
                map: MapColors {
                    ocean: Color32::from_rgb(0, 0, 0),
                    land: Color32::from_rgb(40, 40, 40),
                    graticule: Color32::from_rgba_unmultiplied(200, 200, 200, 50),
                    axis: Color32::from_rgba_unmultiplied(255, 191, 0, 120),
                    ocean_text: Color32::from_rgba_unmultiplied(200, 200, 200, 80),
                    night_overlay: Color32::from_rgba_unmultiplied(0, 0, 0, 160),
                    terminator: Color32::from_rgb(255, 191, 0),
                    sun: Color32::from_rgb(255, 191, 0),
                    sun_halo: Color32::from_rgba_unmultiplied(255, 191, 0, 100),
                    moon: Color32::from_rgb(0, 200, 255),
                    beam_fill: Color32::from_rgba_unmultiplied(255, 191, 0, 70),
                    beam_stroke: Color32::from_rgb(255, 191, 0),
                    compass_ring: Color32::from_rgb(255, 191, 0),
                    compass_text: Color32::from_rgb(255, 191, 0),
                    qso_marker: Color32::from_rgb(255, 191, 0),
                    qso_marker_confirmed: Color32::from_rgb(0, 200, 255),
                    coastline: Color32::from_rgb(220, 220, 220),
                    locator_grid: Color32::from_rgba_unmultiplied(255, 255, 255, 80),
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_waterfall_palette_is_safe_over_the_whole_range() {
        for palette in WaterfallPalette::ALL {
            for t in [
                -1.0,
                0.0,
                0.25,
                0.5,
                0.75,
                1.0,
                2.0,
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
            ] {
                let _ = palette.color(t); // brak paniki
            }
            assert_eq!(palette.color(f32::NAN), palette.color(0.0));
            assert_eq!(palette.color(7.0), palette.color(1.0));
            assert_ne!(palette.color(0.0), palette.color(1.0), "{palette:?}");
            let mut previous = palette.color(0.0);
            let mut changes = 0;
            for i in 1..=100 {
                let color = palette.color(i as f32 / 100.0);
                if color != previous {
                    changes += 1;
                }
                previous = color;
            }
            assert!(
                changes > 50,
                "{palette:?}: paleta musi się płynnie zmieniać"
            );
        }
        assert_eq!(WaterfallPalette::Classic.color(0.4), waterfall_color(0.4));
    }
}
