use galer_types::ColorScheme;
use serde::{Deserialize, Serialize};

/// Pure-data RGBA8 color value usable by both CPU oracle, `wgpu`, and `egui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 255,
        }
    }

    pub fn to_f32_array(self) -> [f32; 4] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            f32::from(self.a) / 255.0,
        ]
    }
}

/// Complete design token palette mirroring the dark/light workstation chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePalette {
    pub scheme: ColorScheme,
    pub bg: Rgba8,
    pub surface: Rgba8,
    pub surface_elev: Rgba8,
    pub border: Rgba8,
    pub border_strong: Rgba8,
    pub border_faint: Rgba8,
    pub chrome_line: Rgba8,
    pub fg: Rgba8,
    pub fg_bright: Rgba8,
    pub fg_muted: Rgba8,
    pub fg_soft: Rgba8,
    pub up: Rgba8,
    pub down: Rgba8,
    pub up_text: Rgba8,
    pub down_text: Rgba8,
    pub flash_up: Rgba8,
    pub flash_down: Rgba8,
    pub accent: Rgba8,
    pub accent_bright: Rgba8,
    pub accent_fg: Rgba8,
    pub quant_text: Rgba8,
    pub quant_glow: Rgba8,
    pub flare_warm: Rgba8,
    pub highlight: Rgba8,
    pub warning: Rgba8,
    pub danger: Rgba8,
    pub selected_bg: Rgba8,
    pub selected_fg: Rgba8,
    pub grid_line: Rgba8,
}

/// Shared geometry and motion scale tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LayoutMetrics {
    pub radius_chip: f32,
    pub radius_control: f32,
    pub radius_card: f32,
    pub radius_sheet: f32,
    pub tab_bar_height: f32,
    pub top_toolbar_height: f32,
    pub left_rail_width: f32,
    pub right_dock_width: f32,
    pub bottom_drawer_height: f32,
    pub status_bar_height: f32,
    pub body_font_size: f32,
    pub mono_font_size: f32,
}

pub const DEFAULT_METRICS: LayoutMetrics = LayoutMetrics {
    radius_chip: 4.0,
    radius_control: 6.0,
    radius_card: 10.0,
    radius_sheet: 14.0,
    tab_bar_height: 32.0,
    top_toolbar_height: 38.0,
    left_rail_width: 46.0,
    right_dock_width: 310.0,
    bottom_drawer_height: 220.0,
    status_bar_height: 24.0,
    body_font_size: 13.0,
    mono_font_size: 12.0,
};

pub const DARK_PALETTE: ThemePalette = ThemePalette {
    scheme: ColorScheme::Dark,
    bg: Rgba8::from_hex(0x151619),
    surface: Rgba8::from_hex(0x151619),
    surface_elev: Rgba8::from_hex(0x1C1D20),
    border: Rgba8::from_hex(0x2A2B30),
    border_strong: Rgba8::from_hex(0x34353B),
    border_faint: Rgba8::from_hex(0x222327),
    chrome_line: Rgba8::from_hex(0x2A2B30),
    fg: Rgba8::from_hex(0xD1D4DC),
    fg_bright: Rgba8::from_hex(0xF0F3FA),
    fg_muted: Rgba8::from_hex(0x868A96),
    fg_soft: Rgba8::from_hex(0xA9ACB2),
    up: Rgba8::from_hex(0x089981),
    down: Rgba8::from_hex(0xF23645),
    up_text: Rgba8::from_hex(0x22AB94),
    down_text: Rgba8::from_hex(0xF23645),
    flash_up: Rgba8::rgba(8, 153, 129, 44),
    flash_down: Rgba8::rgba(242, 54, 69, 44),
    accent: Rgba8::from_hex(0x2962FF),
    accent_bright: Rgba8::from_hex(0x38C0FD),
    accent_fg: Rgba8::from_hex(0xF0F3FA),
    quant_text: Rgba8::from_hex(0x5CDCF5),
    quant_glow: Rgba8::rgba(0, 240, 255, 82),
    flare_warm: Rgba8::from_hex(0xFFC060),
    highlight: Rgba8::from_hex(0xE0B400),
    warning: Rgba8::from_hex(0xFF9800),
    danger: Rgba8::from_hex(0xF23645),
    selected_bg: Rgba8::from_hex(0x24262A),
    selected_fg: Rgba8::from_hex(0xF0F3FA),
    grid_line: Rgba8::from_hex(0x1E2025),
};

pub const LIGHT_PALETTE: ThemePalette = ThemePalette {
    scheme: ColorScheme::Light,
    bg: Rgba8::from_hex(0xFFFFFF),
    surface: Rgba8::from_hex(0xF5F6F8),
    surface_elev: Rgba8::from_hex(0xECEEF1),
    border: Rgba8::from_hex(0xE1E4E9),
    border_strong: Rgba8::from_hex(0xCDD2D9),
    border_faint: Rgba8::from_hex(0xECEEF1),
    chrome_line: Rgba8::from_hex(0xE3E6EA),
    fg: Rgba8::from_hex(0x23262B),
    fg_bright: Rgba8::from_hex(0x0E0F11),
    fg_muted: Rgba8::from_hex(0x5F646D),
    fg_soft: Rgba8::from_hex(0x4A4E56),
    up: Rgba8::from_hex(0x089981),
    down: Rgba8::from_hex(0xF23645),
    up_text: Rgba8::from_hex(0x057363),
    down_text: Rgba8::from_hex(0xC81E2C),
    flash_up: Rgba8::rgba(8, 153, 129, 31),
    flash_down: Rgba8::rgba(242, 54, 69, 31),
    accent: Rgba8::from_hex(0x2563C9),
    accent_bright: Rgba8::from_hex(0x3B78DB),
    accent_fg: Rgba8::from_hex(0xFFFFFF),
    quant_text: Rgba8::from_hex(0x0D8ED6),
    quant_glow: Rgba8::rgba(20, 180, 214, 64),
    flare_warm: Rgba8::from_hex(0xD2600A),
    highlight: Rgba8::from_hex(0xB45309),
    warning: Rgba8::from_hex(0xD97706),
    danger: Rgba8::from_hex(0xC81E2C),
    selected_bg: Rgba8::from_hex(0xE3E6EA),
    selected_fg: Rgba8::from_hex(0x0E0F11),
    grid_line: Rgba8::from_hex(0xECEEF1),
};

pub const fn palette_for(scheme: ColorScheme) -> ThemePalette {
    match scheme {
        ColorScheme::Dark => DARK_PALETTE,
        ColorScheme::Light => LIGHT_PALETTE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_palettes_match_spec() {
        assert_eq!(palette_for(ColorScheme::Dark).bg, Rgba8::rgb(0x15, 0x16, 0x19));
        assert_eq!(palette_for(ColorScheme::Dark).up, Rgba8::rgb(0x08, 0x99, 0x81));
        assert_eq!(palette_for(ColorScheme::Dark).down, Rgba8::rgb(0xF2, 0x36, 0x45));
        assert_eq!(palette_for(ColorScheme::Light).bg, Rgba8::rgb(0xFF, 0xFF, 0xFF));
    }
}
