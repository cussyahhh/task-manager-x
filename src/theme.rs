//! Colors, fonts and the egui style.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, vec2};
use std::sync::Arc;

#[derive(Clone)]
pub struct Theme {
    pub dark: bool,
    pub bg: Color32,
    pub side: Color32,
    pub card: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub stroke: Color32,
    pub text: Color32,
    pub sub: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub selected: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub cpu: Color32,
    pub mem: Color32,
    pub gpu: Color32,
    pub vram: Color32,
    pub disk: Color32,
    pub net: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                bg: rgb(0x17181B),
                side: rgb(0x121316),
                card: rgb(0x1E2024),
                raised: rgb(0x2A2D33),
                hover: rgb(0x25282D),
                stroke: rgb(0x2C2F36),
                text: rgb(0xF1F2F4),
                sub: rgb(0xA4AAB4),
                weak: rgb(0x767D89),
                accent: rgb(0x5BA4FF),
                on_accent: rgb(0x0A1626),
                selected: rgb(0x22354F),
                good: rgb(0x55C98F),
                warn: rgb(0xEBB04E),
                bad: rgb(0xF2717A),
                cpu: rgb(0x5BA4FF),
                mem: rgb(0xA88BFA),
                gpu: rgb(0x55C98F),
                vram: rgb(0x38BFB2),
                disk: rgb(0xEBB04E),
                net: rgb(0xEC7FB4),
            }
        } else {
            Self {
                dark,
                bg: rgb(0xF5F6F8),
                side: rgb(0xECEEF1),
                card: rgb(0xFFFFFF),
                raised: rgb(0xF0F2F5),
                hover: rgb(0xEEF1F5),
                stroke: rgb(0xDDE1E7),
                text: rgb(0x1A1D22),
                sub: rgb(0x555D69),
                weak: rgb(0x7B8490),
                accent: rgb(0x1768D1),
                on_accent: rgb(0xFFFFFF),
                selected: rgb(0xD6E6FB),
                good: rgb(0x15804D),
                warn: rgb(0x9A6200),
                bad: rgb(0xC6303B),
                cpu: rgb(0x1768D1),
                mem: rgb(0x7147D6),
                gpu: rgb(0x15804D),
                vram: rgb(0x0B7F76),
                disk: rgb(0xB06F00),
                net: rgb(0xBE3A7C),
            }
        }
    }

    pub fn apply(&self, ctx: &egui::Context, compact: bool) {
        let mut s = egui::Style { animation_time: 0.12, ..Default::default() };
        let mut v = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.override_text_color = Some(self.text);
        v.weak_text_color = Some(self.sub);
        v.panel_fill = self.bg;
        v.window_fill = self.card;
        v.window_stroke = Stroke::new(1.0_f32, self.stroke);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        let shadow = Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 110 } else { 40 }),
        };
        v.window_shadow = shadow;
        v.popup_shadow = shadow;
        v.extreme_bg_color = if self.dark { self.side } else { self.card };
        v.faint_bg_color = self.raised;
        v.hyperlink_color = self.accent;
        v.selection.bg_fill = self.accent.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0_f32, self.accent);
        v.interact_cursor = None;
        let radius = CornerRadius::same(6);
        for (w, fill, stroke) in [
            (&mut v.widgets.noninteractive, self.card, self.stroke),
            (&mut v.widgets.inactive, self.raised, self.stroke),
            (&mut v.widgets.hovered, self.hover, self.stroke),
            (&mut v.widgets.active, self.selected, self.accent),
            (&mut v.widgets.open, self.hover, self.stroke),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0_f32, stroke);
            w.fg_stroke = Stroke::new(1.0_f32, self.text);
            w.corner_radius = radius;
            w.expansion = 0.0;
        }
        s.visuals = v;
        s.spacing.item_spacing = vec2(8.0, if compact { 5.0 } else { 7.0 });
        s.spacing.button_padding = vec2(12.0, if compact { 4.0 } else { 6.0 });
        s.spacing.interact_size.y = if compact { 24.0 } else { 28.0 };
        s.spacing.menu_margin = egui::Margin::same(6);
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.35;
        for (st, id) in [
            (egui::TextStyle::Body, body(13.0)),
            (egui::TextStyle::Button, body(13.0)),
            (egui::TextStyle::Small, body(11.5)),
            (egui::TextStyle::Heading, bold(20.0)),
            (egui::TextStyle::Monospace, body(13.0)),
        ] {
            s.text_styles.insert(st, id);
        }
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
        ctx.set_style_of(if self.dark { egui::Theme::Dark } else { egui::Theme::Light }, s);
    }
}

pub fn body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// Maps a font file read-only. The pages are shared with every other program using the font, so
/// Windows' own typefaces cost this process almost no private memory.
fn map_font(name: &str) -> Option<&'static [u8]> {
    use crate::system::win::{Handle, wide};
    use windows::Win32::Storage::FileSystem::*;
    use windows::Win32::System::Memory::*;
    use windows::core::PCWSTR;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let path = wide(&format!(r"{root}\Fonts\{name}"));
    unsafe {
        let f = CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()
        .map(Handle)?;
        let mut len = 0i64;
        GetFileSizeEx(f.0, &mut len).ok()?;
        let m = CreateFileMappingW(f.0, None, PAGE_READONLY, 0, 0, PCWSTR::null()).ok().map(Handle)?;
        // Deliberately never unmapped: fonts live as long as the program.
        let v = MapViewOfFile(m.0, FILE_MAP_READ, 0, 0, 0);
        (!v.Value.is_null()).then(|| std::slice::from_raw_parts(v.Value as *const u8, len as usize))
    }
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut defs = FontDefinitions::empty();
    let mut add = |key: &str, files: &[&str]| -> Option<String> {
        let data = files.iter().find_map(|f| map_font(f))?;
        defs.font_data.insert(key.into(), Arc::new(FontData::from_static(data)));
        Some(key.to_owned())
    };
    let regular = add("regular", &["segoeui.ttf", "tahoma.ttf", "arial.ttf"]);
    let semibold = add("semibold", &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"]);
    let icons = add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let symbols = add("symbols", &["seguisym.ttf"]);
    // Only touched when a name needs it: file names and publishers can be in any script.
    let cjk = add("cjk", &["msyh.ttc", "YuGothR.ttc", "malgun.ttf"]);
    let stack = |first: &[&Option<String>]| -> Vec<String> { first.iter().filter_map(|f| (*f).clone()).collect() };
    let prop = stack(&[&regular, &symbols, &cjk]);
    defs.families.insert(FontFamily::Name("bold".into()), stack(&[&semibold, &regular, &symbols, &cjk]));
    defs.families.insert(FontFamily::Name("icons".into()), stack(&[&icons, &symbols, &regular]));
    defs.families.insert(FontFamily::Monospace, prop.clone());
    defs.families.insert(FontFamily::Proportional, prop);
    ctx.set_fonts(defs);
}

/// Glyphs from Segoe Fluent Icons.
pub mod glyph {
    pub const OVERVIEW: &str = "\u{F246}";
    pub const PROCESSES: &str = "\u{E9D5}";
    pub const PERFORMANCE: &str = "\u{E9D9}";
    pub const STARTUP: &str = "\u{E945}";
    pub const SERVICES: &str = "\u{E9F5}";
    pub const SYSTEM: &str = "\u{E977}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const SEARCH: &str = "\u{E721}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const DOWN: &str = "\u{E70D}";
    pub const UP: &str = "\u{E70E}";
    pub const CPU: &str = "\u{EEA1}";
    pub const RAM: &str = "\u{EEA0}";
    pub const GPU: &str = "\u{E7F4}";
    pub const DISK: &str = "\u{EDA2}";
    pub const NET: &str = "\u{E968}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const WARN: &str = "\u{E7BA}";
    pub const CHECK: &str = "\u{E73E}";
    pub const CLOSE: &str = "\u{E711}";
    pub const APP: &str = "\u{ECAA}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const MENU: &str = "\u{E700}";
    pub const INFO: &str = "\u{E946}";
    pub const FOLDER: &str = "\u{E838}";
}
