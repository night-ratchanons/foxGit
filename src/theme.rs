//! Colors, spacing and widget styling for the dark (default) and light themes.
//!
//! Everything that paints by hand should take its colors from [`pal`] so both themes stay
//! consistent; egui widgets pick theirs up from the [`egui::Style`] built here.

use eframe::egui;
use egui::{
    Color32, CornerRadius, FontId, Margin, Shadow, Stroke, TextStyle, Theme, ThemePreference,
    Visuals,
};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    /// Tab strip and title bar (the darkest layer but one).
    pub crust: Color32,
    /// The project rail at the window's left edge (the darkest layer).
    pub rail: Color32,
    /// Toolbar and sidebar.
    pub mantle: Color32,
    /// Main content panels.
    pub base: Color32,
    /// Windows, popups and cards.
    pub raised: Color32,
    pub surface0: Color32,
    pub surface1: Color32,
    pub surface2: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    /// Text field background.
    pub input: Color32,

    pub text_strong: Color32,
    pub text: Color32,
    pub subtext: Color32,
    pub faint: Color32,

    pub accent: Color32,
    pub accent_hover: Color32,
    /// Text on an `accent` fill.
    pub on_accent: Color32,
    /// Selected row fill and its text.
    pub selection: Color32,
    pub sel_text: Color32,
    /// Hovered row fill.
    pub hover: Color32,
    /// Zebra stripe.
    pub stripe: Color32,

    pub green: Color32,
    pub red: Color32,
    pub yellow: Color32,
    pub orange: Color32,
    pub purple: Color32,
    pub pink: Color32,
    pub teal: Color32,
    pub blue: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const DARK: Palette = Palette {
    dark: true,
    crust: rgb(12, 15, 14),
    rail: rgb(8, 11, 10),
    mantle: rgb(16, 20, 19),
    base: rgb(21, 26, 24),
    raised: rgb(27, 33, 31),
    surface0: rgb(31, 38, 35),
    surface1: rgb(39, 47, 44),
    surface2: rgb(50, 60, 56),
    border: rgb(35, 43, 40),
    border_strong: rgb(55, 66, 62),
    input: rgb(13, 17, 16),

    text_strong: rgb(238, 244, 241),
    text: rgb(206, 215, 211),
    subtext: rgb(142, 155, 149),
    faint: rgb(98, 111, 105),

    // FoxTrace green
    accent: rgb(62, 150, 117),
    accent_hover: rgb(112, 196, 160),
    on_accent: rgb(255, 255, 255),
    selection: rgb(29, 60, 49),
    sel_text: rgb(226, 245, 236),
    hover: rgb(29, 36, 33),
    stripe: rgb(24, 29, 27),

    green: rgb(84, 200, 140),
    red: rgb(240, 102, 104),
    yellow: rgb(236, 190, 92),
    orange: rgb(240, 155, 80),
    purple: rgb(170, 145, 245),
    pink: rgb(240, 120, 180),
    teal: rgb(64, 196, 186),
    blue: rgb(104, 160, 245),
};

/// The FoxTrace look: white pages, a pale green-grey sidebar, deep green accents.
pub const LIGHT: Palette = Palette {
    dark: false,
    crust: rgb(255, 255, 255),
    rail: rgb(241, 244, 241),
    mantle: rgb(248, 250, 248),
    base: rgb(255, 255, 255),
    raised: rgb(255, 255, 255),
    surface0: rgb(244, 246, 244),
    surface1: rgb(235, 240, 236),
    surface2: rgb(221, 228, 223),
    border: rgb(228, 232, 228),
    border_strong: rgb(210, 217, 211),
    input: rgb(255, 255, 255),

    text_strong: rgb(18, 26, 22),
    text: rgb(38, 49, 44),
    subtext: rgb(93, 104, 98),
    faint: rgb(141, 151, 145),

    accent: rgb(45, 106, 85),
    accent_hover: rgb(36, 90, 72),
    on_accent: rgb(255, 255, 255),
    selection: rgb(228, 240, 233),
    sel_text: rgb(28, 80, 63),
    hover: rgb(240, 243, 240),
    stripe: rgb(249, 250, 249),

    green: rgb(40, 132, 89),
    red: rgb(194, 65, 58),
    yellow: rgb(165, 101, 15),
    orange: rgb(192, 104, 28),
    purple: rgb(118, 88, 200),
    pink: rgb(192, 62, 128),
    teal: rgb(18, 128, 122),
    blue: rgb(44, 95, 184),
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark {
        &DARK
    } else {
        &LIGHT
    }
}

/// The palette of the theme `ui` is painted with.
pub fn pal(ui: &egui::Ui) -> &'static Palette {
    palette(ui.visuals().dark_mode)
}

/// Links in rendered text: blue, as everywhere else (green read as a status).
pub fn link(p: &Palette) -> Color32 {
    if p.dark {
        Color32::from_rgb(88, 166, 255)
    } else {
        Color32::from_rgb(9, 105, 218)
    }
}

/// `c` with the given opacity — for tinted badges and highlights that work over any background.
pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

// ---------------------------------------------------------------------------
// Fonts: the system's SF Pro on macOS (read from the system, never bundled; like Orca and native
// apps), else Inter (Latin); Noto Sans Thai Looped; JetBrains Mono — variable fonts, so text can
// ask for any weight (`RichText::variation("wght", …)` / `TextFormat::coords`) instead of faux bold.
// ---------------------------------------------------------------------------

pub const MEDIUM: f32 = 500.0;
pub const SEMIBOLD: f32 = 600.0;
pub const BOLD: f32 = 700.0;

/// Put FoxLayers's fonts in front of egui's (which stay as fallbacks for symbols / emoji, then the
/// system's for other scripts).
pub fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontFamily, FontInsert, FontPriority, InsertFontFamily};
    let fam = |family, priority| InsertFontFamily { family, priority };
    // Thai first, then Inter in front of it: Latin from Inter, Thai from Noto Sans Thai Looped
    // (the looped letters most Thai text is set in — like macOS's Thonburi — read far more
    // easily at chat sizes than the loopless Noto Sans Thai, which looks like Latin)
    ctx.add_font(FontInsert::new(
        "NotoSansThaiLooped",
        FontData::from_static(include_bytes!("../assets/fonts/NotoSansThaiLooped.ttf")),
        vec![
            fam(FontFamily::Proportional, FontPriority::Highest),
            fam(FontFamily::Monospace, FontPriority::Lowest),
        ],
    ));
    // Inter without its "⎇" (the Alt key there): egui's icon font draws the branch we mean
    let inter = include_bytes!("../assets/fonts/Inter.ttf");
    ctx.add_font(FontInsert::new(
        "Inter",
        FontData::from_owned(without_chars(inter, &['⎇'])),
        vec![fam(FontFamily::Proportional, FontPriority::Highest)],
    ));
    // macOS: SF Pro in front of Inter (Inter stays for anything it lacks)
    if let Some(sf) = system_ui_font() {
        ctx.add_font(FontInsert::new(
            "SystemUI",
            sf,
            vec![fam(FontFamily::Proportional, FontPriority::Highest)],
        ));
    }
    ctx.add_font(FontInsert::new(
        "JetBrainsMono",
        FontData::from_static(include_bytes!("../assets/fonts/JetBrainsMono.ttf")),
        vec![fam(FontFamily::Monospace, FontPriority::Highest)],
    ));
}

/// macOS's system font (SF Pro, `/System/Library/Fonts/SFNS.ttf` — a variable font), set to its
/// text cut: optical size 17 (the file's default, 28, is the display cut, too tight at 13–14 pt;
/// CoreText picks it by size, egui can't). None elsewhere, when it can't be read, or with
/// `FOXGIT_FONT=inter` (to compare).
fn system_ui_font() -> Option<egui::FontData> {
    if !cfg!(target_os = "macos")
        || std::env::var("FOXGIT_FONT").is_ok_and(|f| f.eq_ignore_ascii_case("inter"))
    {
        return None;
    }
    let bytes = std::fs::read("/System/Library/Fonts/SFNS.ttf").ok()?;
    let tweak = egui::epaint::text::FontTweak {
        coords: egui::epaint::text::VariationCoords::new([(b"opsz", 17.0)]),
        ..Default::default()
    };
    // Thai always from Noto Sans Thai Looped (like Orca's Thonburi) — SF Pro has none today, and
    // a later macOS that adds some won't change that; its "⎇" (if any) is the Alt key — egui's
    // icon font draws the branch we mean
    let font = without_ranges(&bytes, &[0x0E00..=0x0E7F, 0x2387..=0x2387]);
    Some(egui::FontData::from_owned(font).tweak(tweak))
}

/// A copy of the font file `font` without the characters in `drop`: its character map is read
/// whole and written again without them, as one format 12 table appended to the file (the
/// table directory points at it; the old map stays, unused) — egui then takes those characters
/// from the next font (Thai always from Noto Sans Thai Looped, whatever the system font has).
/// The file comes back unchanged when its character map can't be read.
pub fn without_ranges(font: &[u8], drop: &[std::ops::RangeInclusive<u32>]) -> Vec<u8> {
    let (Some(entries), Some(rec)) = (cmap_entries(font), table_record(font, b"cmap")) else {
        return font.to_vec();
    };
    // consecutive characters on consecutive glyphs share a group
    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for (c, g) in entries {
        if g == 0 || drop.iter().any(|r| r.contains(&c)) {
            continue;
        }
        match groups.last_mut() {
            Some(last) if c == last.1 + 1 && g == last.2 + (c - last.0) => last.1 = c,
            _ => groups.push((c, c, g)),
        }
    }
    let mut t: Vec<u8> = Vec::with_capacity(36 + 12 * groups.len());
    t.extend(0u16.to_be_bytes());
    t.extend(2u16.to_be_bytes());
    for (platform, encoding) in [(0u16, 4u16), (3, 10)] {
        t.extend(platform.to_be_bytes());
        t.extend(encoding.to_be_bytes());
        t.extend(20u32.to_be_bytes());
    }
    t.extend(12u16.to_be_bytes());
    t.extend(0u16.to_be_bytes());
    t.extend((16 + 12 * groups.len() as u32).to_be_bytes());
    t.extend(0u32.to_be_bytes());
    t.extend((groups.len() as u32).to_be_bytes());
    for (a, b, g) in groups {
        t.extend(a.to_be_bytes());
        t.extend(b.to_be_bytes());
        t.extend(g.to_be_bytes());
    }
    let mut d = font.to_vec();
    while !d.len().is_multiple_of(4) {
        d.push(0);
    }
    let at = d.len() as u32;
    let sum = t
        .chunks(4)
        .map(|c| {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            u32::from_be_bytes(w)
        })
        .fold(0u32, u32::wrapping_add);
    let len = t.len() as u32;
    d.extend(t);
    while !d.len().is_multiple_of(4) {
        d.push(0);
    }
    d[rec + 4..rec + 8].copy_from_slice(&sum.to_be_bytes());
    d[rec + 8..rec + 12].copy_from_slice(&at.to_be_bytes());
    d[rec + 12..rec + 16].copy_from_slice(&len.to_be_bytes());
    d
}

/// Where table `tag`'s record is in the table directory.
fn table_record(font: &[u8], tag: &[u8; 4]) -> Option<usize> {
    let n = u16::from_be_bytes(font.get(4..6)?.try_into().ok()?) as usize;
    (0..n)
        .map(|t| 12 + 16 * t)
        .find(|&r| font.get(r..r + 4) == Some(&tag[..]))
}

/// Every (character, glyph) of a font's Unicode character map — its format 12 table, else its
/// format 4 one.
fn cmap_entries(font: &[u8]) -> Option<Vec<(u32, u32)>> {
    let u16_at = |i: usize| -> Option<u16> {
        Some(u16::from_be_bytes(font.get(i..i + 2)?.try_into().ok()?))
    };
    let u32_at = |i: usize| -> Option<u32> {
        Some(u32::from_be_bytes(font.get(i..i + 4)?.try_into().ok()?))
    };
    let rec = table_record(font, b"cmap")?;
    let cmap = u32_at(rec + 8)? as usize;
    let mut subs: Vec<(u16, usize)> = Vec::new();
    for k in 0..u16_at(cmap + 2)? as usize {
        let r = cmap + 4 + 8 * k;
        let (platform, encoding) = (u16_at(r)?, u16_at(r + 2)?);
        let unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
        let st = cmap + u32_at(r + 4)? as usize;
        if unicode {
            subs.push((u16_at(st)?, st));
        }
    }
    let mut out = Vec::new();
    if let Some(&(_, st)) = subs.iter().find(|s| s.0 == 12) {
        for g in 0..u32_at(st + 12)? as usize {
            let r = st + 16 + 12 * g;
            let (a, b, first) = (u32_at(r)?, u32_at(r + 4)?, u32_at(r + 8)?);
            for c in a..=b.min(0x10FFFF) {
                out.push((c, first + (c - a)));
            }
        }
        return Some(out);
    }
    let &(_, st) = subs.iter().find(|s| s.0 == 4)?;
    let segx2 = u16_at(st + 6)? as usize;
    let (ends, starts) = (st + 14, st + 16 + segx2);
    let (deltas, ranges) = (st + 16 + 2 * segx2, st + 16 + 3 * segx2);
    for seg in 0..segx2 / 2 {
        let (a, b) = (u16_at(starts + 2 * seg)?, u16_at(ends + 2 * seg)?);
        let delta = u16_at(deltas + 2 * seg)?;
        let ro = u16_at(ranges + 2 * seg)? as usize;
        for c in a..=b {
            if c == 0xFFFF {
                break;
            }
            let g = if ro == 0 {
                c.wrapping_add(delta)
            } else {
                let at = ranges + 2 * seg + ro + 2 * (c - a) as usize;
                match u16_at(at)? {
                    0 => 0,
                    g => g.wrapping_add(delta),
                }
            };
            out.push((c as u32, g as u32));
        }
    }
    Some(out)
}

/// A copy of the font file `font` whose character map sends `chars` to glyph 0, so egui takes
/// them from the next font. Only single-character entries of format 4 / 12 subtables are changed
/// (the usual shape for symbols); anything it doesn't understand is left alone.
pub fn without_chars(font: &[u8], chars: &[char]) -> Vec<u8> {
    let mut d = font.to_vec();
    let u16_at = |d: &[u8], i: usize| d.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let u32_at = |d: &[u8], i: usize| {
        d.get(i..i + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let Some(n_tables) = u16_at(&d, 4) else {
        return d;
    };
    let cmap = (0..n_tables as usize).find_map(|t| {
        let rec = 12 + 16 * t;
        (d.get(rec..rec + 4)? == b"cmap").then(|| u32_at(&d, rec + 8))?
    });
    let Some(cmap) = cmap.map(|o| o as usize) else {
        return d;
    };
    let n_sub = u16_at(&d, cmap + 2).unwrap_or(0) as usize;
    let mut done: Vec<usize> = Vec::new();
    for k in 0..n_sub {
        let Some(off) = u32_at(&d, cmap + 4 + 8 * k + 4) else {
            continue;
        };
        let st = cmap + off as usize;
        if done.contains(&st) {
            continue;
        }
        done.push(st);
        match u16_at(&d, st) {
            Some(4) => {
                let segx2 = u16_at(&d, st + 6).unwrap_or(0) as usize;
                let (ends, starts) = (st + 14, st + 16 + segx2);
                let (deltas, ranges) = (st + 16 + 2 * segx2, st + 16 + 3 * segx2);
                for seg in 0..segx2 / 2 {
                    let (Some(a), Some(b), Some(r)) = (
                        u16_at(&d, starts + 2 * seg),
                        u16_at(&d, ends + 2 * seg),
                        u16_at(&d, ranges + 2 * seg),
                    ) else {
                        break;
                    };
                    for &c in chars {
                        let c = c as u32;
                        if a as u32 != c || b as u32 != c {
                            continue;
                        }
                        let at = if r == 0 {
                            // glyph = c + delta: make it 0
                            deltas + 2 * seg
                        } else {
                            // glyph from glyphIdArray (offset relative to this idRangeOffset)
                            ranges + 2 * seg + r as usize
                        };
                        let v = if r == 0 {
                            0u16.wrapping_sub(c as u16)
                        } else {
                            0
                        };
                        if let Some(slot) = d.get_mut(at..at + 2) {
                            slot.copy_from_slice(&v.to_be_bytes());
                        }
                    }
                }
            }
            Some(12) => {
                let groups = u32_at(&d, st + 12).unwrap_or(0) as usize;
                for g in 0..groups {
                    let at = st + 16 + 12 * g;
                    let (Some(a), Some(b)) = (u32_at(&d, at), u32_at(&d, at + 4)) else {
                        break;
                    };
                    if chars.iter().any(|&c| a == c as u32 && b == c as u32) {
                        if let Some(slot) = d.get_mut(at + 8..at + 12) {
                            slot.copy_from_slice(&0u32.to_be_bytes());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    d
}

/// One run of proportional text at a weight, for painters.
pub fn weighted_job(text: &str, size: f32, weight: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut f = egui::TextFormat::simple(FontId::proportional(size), color);
    f.coords.push("wght", weight);
    job.append(text, 0.0, f);
    job
}

/// Install both themes and pick the active one. The app's own choice wins over the OS
/// appearance (egui would otherwise follow the system theme and drop our dark style).
pub fn apply(ctx: &egui::Context, dark: bool) {
    ctx.set_style_of(Theme::Dark, style(&DARK));
    ctx.set_style_of(Theme::Light, style(&LIGHT));
    ctx.set_theme(if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    });
}

fn style(p: &Palette) -> egui::Style {
    let mut s = egui::Style {
        visuals: visuals(p),
        ..Default::default()
    };
    s.text_styles = [
        (TextStyle::Small, FontId::proportional(11.0)),
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Heading, FontId::proportional(20.0)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    let sp = &mut s.spacing;
    sp.item_spacing = egui::vec2(8.0, 4.0);
    sp.button_padding = egui::vec2(10.0, 4.0);
    sp.interact_size = egui::vec2(40.0, 22.0);
    sp.menu_margin = Margin::same(6);
    sp.window_margin = Margin::same(16);
    sp.indent = 16.0;
    sp.icon_spacing = 6.0;
    sp.scroll.bar_width = 8.0;
    sp.scroll.floating_allocated_width = 0.0;
    s
}

fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let r6 = CornerRadius::same(8);

    v.panel_fill = p.base;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.border_strong);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow {
        offset: [0, 14],
        blur: 36,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 150 } else { 45 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 120 } else { 35 }),
    };
    v.faint_bg_color = p.stripe;
    v.extreme_bg_color = p.input;
    v.text_edit_bg_color = Some(p.input);
    v.code_bg_color = p.surface0;
    v.hyperlink_color = p.accent_hover;
    v.warn_fg_color = p.yellow;
    v.error_fg_color = p.red;
    v.weak_text_color = Some(p.subtext);
    v.indent_has_left_vline = false;
    v.collapsing_header_frame = false;
    v.striped = false;

    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0, if p.dark { p.accent_hover } else { p.accent });

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.base;
    w.noninteractive.weak_bg_fill = p.base;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = r6;

    w.inactive.weak_bg_fill = p.surface0;
    w.inactive.bg_fill = p.surface1;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r6;

    w.hovered.weak_bg_fill = p.surface1;
    w.hovered.bg_fill = p.surface1;
    w.hovered.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.hovered.fg_stroke = Stroke::new(1.5, p.text_strong);
    w.hovered.corner_radius = r6;
    w.hovered.expansion = 0.0;

    w.active.weak_bg_fill = p.surface2;
    w.active.bg_fill = p.surface2;
    w.active.bg_stroke = Stroke::new(1.0, p.accent);
    w.active.fg_stroke = Stroke::new(2.0, p.text_strong);
    w.active.corner_radius = r6;
    w.active.expansion = 0.0;

    w.open.weak_bg_fill = p.surface1;
    w.open.bg_fill = p.base;
    w.open.bg_stroke = Stroke::new(1.0, p.border_strong);
    w.open.fg_stroke = Stroke::new(1.0, p.text_strong);
    w.open.corner_radius = r6;
    if !p.dark {
        // the FoxTrace look: white buttons and boxes with a thin border, pale green hover
        w.inactive.weak_bg_fill = p.raised;
        w.inactive.bg_fill = p.input;
        w.inactive.bg_stroke = Stroke::new(1.0, p.border_strong);
        w.hovered.weak_bg_fill = p.hover;
        w.hovered.bg_fill = p.input;
        w.hovered.bg_stroke = Stroke::new(1.0, theme_green_edge(p));
        w.active.weak_bg_fill = p.selection;
        w.active.bg_fill = p.selection;
        w.open.weak_bg_fill = p.hover;
        v.window_stroke = Stroke::new(1.0, p.border);
    }
    v
}

/// A green-tinted border (hovered fields and buttons, tinted cards).
fn theme_green_edge(p: &Palette) -> Color32 {
    if p.dark {
        alpha(p.accent, 0.5)
    } else {
        rgb(190, 214, 200)
    }
}

// ---------------------------------------------------------------------------
// Small painted widgets shared by the views
// ---------------------------------------------------------------------------

/// Frame for a panel with the given fill.
pub fn panel(fill: Color32, x: i8, y: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(x, y))
}

/// A filled call-to-action button (Commit, Clone, Sign in …).
pub fn primary_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let p = pal(ui);
    let btn = egui::Button::new(egui::RichText::new(text).strong().color(p.on_accent))
        .fill(p.accent)
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(0.0, 28.0));
    ui.add_enabled(enabled, btn)
}

/// A rounded status chip: ● text, tinted with `color` (FoxTrace's "● staging").
pub fn status_chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let font = FontId::proportional(11.5);
    let mut job = egui::text::LayoutJob::default();
    let mut f = egui::TextFormat::simple(font, color);
    f.coords.push("wght", SEMIBOLD);
    job.append(text, 0.0, f);
    let g = ui.painter().layout_job(job);
    let size = egui::vec2(g.size().x + 30.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = alpha(color, if resp.hovered() { 0.20 } else { 0.12 });
    ui.painter().rect_filled(rect, 13.0, fill);
    ui.painter()
        .circle_filled(egui::pos2(rect.left() + 12.0, rect.center().y), 3.5, color);
    ui.painter().galley(
        egui::pos2(rect.left() + 20.0, rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Width of a count pill for `text`.
pub fn pill_width(painter: &egui::Painter, text: &str) -> f32 {
    let g = painter.layout_no_wrap(text.to_string(), FontId::proportional(10.5), Color32::WHITE);
    (g.size().x + 10.0).max(18.0)
}

/// A rounded count pill (e.g. "3" changed files) starting at `left`. Returns its width.
pub fn paint_pill(
    painter: &egui::Painter,
    left: f32,
    cy: f32,
    text: &str,
    fill: Color32,
    fg: Color32,
) -> f32 {
    let g = painter.layout_no_wrap(text.to_string(), FontId::proportional(10.5), fg);
    let w = (g.size().x + 10.0).max(18.0);
    let rect = egui::Rect::from_min_size(egui::pos2(left, cy - 8.0), egui::vec2(w, 16.0));
    painter.rect_filled(rect, 8.0, fill);
    painter.galley(
        egui::pos2(rect.center().x - g.size().x / 2.0, cy - g.size().y / 2.0),
        g,
        fg,
    );
    w
}

/// Flat toolbar button: accent icon + label, background only on hover. `badge` adds a count
/// pill; `selected` keeps the hover background (for toggles).
pub fn ghost_button(
    ui: &mut egui::Ui,
    icon: &str,
    label: &str,
    badge: usize,
    selected: bool,
) -> egui::Response {
    let p = pal(ui);
    let enabled = ui.is_enabled();
    let painter = ui.painter().clone();
    let ph = Color32::PLACEHOLDER;
    let icon_g = (!icon.is_empty())
        .then(|| painter.layout_no_wrap(icon.to_string(), FontId::proportional(15.0), ph));
    let label_g = (!label.is_empty())
        .then(|| painter.layout_no_wrap(label.to_string(), FontId::proportional(13.0), ph));
    let badge_text = if badge > 99 {
        "99+".to_string()
    } else {
        badge.to_string()
    };
    let (pad, gap) = (9.0, 6.0);
    let mut w = pad * 2.0;
    if let Some(g) = &icon_g {
        w += g.size().x;
    }
    if let Some(g) = &label_g {
        if icon_g.is_some() {
            w += gap;
        }
        w += g.size().x;
    }
    if badge > 0 {
        w += gap + pill_width(&painter, &badge_text);
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if enabled && resp.is_pointer_button_down_on() {
            p.surface2
        } else if enabled && (resp.hovered() || selected) {
            p.surface1
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, 7.0, bg);
        let dim = |c: Color32| if enabled { c } else { c.gamma_multiply(0.4) };
        let cy = rect.center().y;
        let mut x = rect.left() + pad;
        if let Some(g) = icon_g {
            let gw = g.size().x;
            painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g, dim(p.accent_hover));
            x += gw + gap;
        }
        if let Some(g) = label_g {
            let gw = g.size().x;
            let c = if resp.hovered() && enabled {
                p.text_strong
            } else {
                p.text
            };
            painter.galley(egui::pos2(x, cy - g.size().y / 2.0), g, dim(c));
            x += gw + gap;
        }
        if badge > 0 {
            paint_pill(&painter, x, cy, &badge_text, dim(p.accent), p.on_accent);
        }
    }
    resp
}

/// iOS-style segmented control. Returns true when the selection changed.
pub fn segmented(ui: &mut egui::Ui, options: &[&str], selected: &mut usize) -> bool {
    let p = pal(ui);
    let painter = ui.painter().clone();
    let font = FontId::proportional(13.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|o| {
            painter
                .layout_no_wrap(o.to_string(), font.clone(), p.text)
                .size()
                .x
                + 28.0
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, 30.0), egui::Sense::hover());
    painter.rect_filled(rect, 8.0, p.surface0);
    let mut changed = false;
    let mut x = rect.left() + 2.0;
    for (i, (o, w)) in options.iter().zip(&widths).enumerate() {
        let seg = egui::Rect::from_min_size(egui::pos2(x, rect.top() + 2.0), egui::vec2(*w, 26.0));
        let r = ui.interact(
            seg,
            ui.scope_id().with(("segment", i)),
            egui::Sense::click(),
        );
        let on = *selected == i;
        if on {
            painter.rect_filled(seg, 6.0, p.surface2);
        } else if r.hovered() {
            painter.rect_filled(seg, 6.0, p.surface1);
        }
        painter.text(
            seg.center(),
            egui::Align2::CENTER_CENTER,
            *o,
            font.clone(),
            if on { p.text_strong } else { p.subtext },
        );
        if r.clicked() && !on {
            *selected = i;
            changed = true;
        }
        x += w;
    }
    changed
}

/// Small disclosure triangle (▸ closed / ▾ open) painted as a shape so it never depends on fonts.
pub fn paint_caret(painter: &egui::Painter, center: egui::Pos2, open: bool, color: Color32) {
    let s = 3.5;
    let pts = if open {
        vec![
            center + egui::vec2(-s, -s * 0.55),
            center + egui::vec2(s, -s * 0.55),
            center + egui::vec2(0.0, s * 0.75),
        ]
    } else {
        vec![
            center + egui::vec2(-s * 0.55, -s),
            center + egui::vec2(-s * 0.55, s),
            center + egui::vec2(s * 0.75, 0.0),
        ]
    };
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// A stable color for a name (avatars, initials).
pub fn name_color(name: &str) -> Color32 {
    let p = &DARK;
    let colors = [
        p.blue, p.green, p.orange, p.purple, p.pink, p.teal, p.yellow, p.red,
    ];
    let h = name
        .bytes()
        .fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    colors[h as usize % colors.len()]
}

/// A round avatar with the first letter of `name`.
pub fn paint_avatar(painter: &egui::Painter, center: egui::Pos2, radius: f32, name: &str) {
    let c = name_color(name);
    painter.circle_filled(center, radius, c);
    let letter = name
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        letter,
        FontId::proportional(radius * 1.15),
        Color32::from_gray(18),
    );
}

/// Label for a Cmd (macOS) / Ctrl (elsewhere) shortcut, e.g. `shortcut("T")` → "⌘T" or "Ctrl+T".
pub fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘{key}")
    } else {
        format!("Ctrl+{key}")
    }
}

/// Branch glyph from egui's icon font (U+2442 "⑂" does not render on macOS). Inter draws "⎇"
/// as the keyboard's Alt key, so `install_fonts` hides Inter's (`without_chars`).
pub const BRANCH: &str = "⎇";

#[cfg(test)]
mod font_tests {
    use super::without_chars;

    #[test]
    fn ranges_can_be_left_out_of_a_font() {
        use super::{cmap_entries, without_ranges};
        let inter: &[u8] = include_bytes!("../assets/fonts/Inter.ttf");
        let before = cmap_entries(inter).unwrap();
        let gid = |m: &[(u32, u32)], c: u32| m.iter().find(|e| e.0 == c).map(|e| e.1);
        assert!(gid(&before, 'A' as u32).is_some());
        let out = without_ranges(inter, &[0x41..=0x41, 0x42..=0x42]);
        let after = cmap_entries(&out).unwrap();
        assert_eq!(gid(&after, 'A' as u32), None);
        assert_eq!(gid(&after, 'B' as u32), None);
        assert_eq!(gid(&after, 'C' as u32), gid(&before, 'C' as u32));
        assert_eq!(gid(&after, 'é' as u32), gid(&before, 'é' as u32));
        let kept = |m: &[(u32, u32)]| m.iter().filter(|e| e.1 != 0).count();
        assert_eq!(kept(&after), kept(&before) - 2);
        // egui reads the result: Latin still from it, "A" from the next font
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::empty();
        defs.font_data.insert(
            "cut".into(),
            std::sync::Arc::new(egui::FontData::from_owned(out)),
        );
        defs.families
            .insert(egui::FontFamily::Proportional, vec!["cut".into()]);
        ctx.set_fonts(defs);
        let mut ran = ctx.run_ui(Default::default(), |ui| {
            ui.label("Cut font: C é");
        });
        ran.textures_delta.clear();
        // macOS: the system font reads the same way, and keeps its Latin
        if let Ok(sf) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
            let before = cmap_entries(&sf).unwrap();
            let out = without_ranges(&sf, &[0x0E00..=0x0E7F, 0x2387..=0x2387]);
            let after = cmap_entries(&out).unwrap();
            assert_eq!(gid(&after, 0x0E01), None);
            assert_eq!(gid(&after, 0x2387), None);
            assert_eq!(gid(&after, 'A' as u32), gid(&before, 'A' as u32));
            assert!(after.len() > 1000);
        }
    }

    /// Glyph id of `c` in the first format 4 subtable (enough for these checks).
    fn glyph(font: &[u8], c: char) -> u16 {
        let u16_at = |i: usize| u16::from_be_bytes([font[i], font[i + 1]]);
        let u32_at =
            |i: usize| u32::from_be_bytes([font[i], font[i + 1], font[i + 2], font[i + 3]]);
        let n = u16_at(4) as usize;
        let cmap = (0..n)
            .find(|t| &font[12 + 16 * t..16 + 16 * t] == b"cmap")
            .map(|t| u32_at(12 + 16 * t + 8) as usize)
            .unwrap();
        let st = (0..u16_at(cmap + 2) as usize)
            .map(|k| cmap + u32_at(cmap + 4 + 8 * k + 4) as usize)
            .find(|&st| u16_at(st) == 4)
            .unwrap();
        let segx2 = u16_at(st + 6) as usize;
        let c = c as u32;
        for seg in 0..segx2 / 2 {
            let end = u16_at(st + 14 + 2 * seg) as u32;
            let start = u16_at(st + 16 + segx2 + 2 * seg) as u32;
            if start <= c && c <= end {
                let delta = u16_at(st + 16 + 2 * segx2 + 2 * seg);
                let ro_at = st + 16 + 3 * segx2 + 2 * seg;
                let ro = u16_at(ro_at) as usize;
                return if ro == 0 {
                    (c as u16).wrapping_add(delta)
                } else {
                    let g = u16_at(ro_at + ro + 2 * (c - start) as usize);
                    if g == 0 {
                        0
                    } else {
                        g.wrapping_add(delta)
                    }
                };
            }
        }
        0
    }

    #[test]
    fn inter_loses_only_the_hidden_characters() {
        let inter = include_bytes!("../assets/fonts/Inter.ttf");
        assert_ne!(glyph(inter, '⎇'), 0, "Inter has its own ⎇");
        let patched = without_chars(inter, &['⎇']);
        assert_eq!(glyph(&patched, '⎇'), 0);
        for c in ['A', 'z', '0', '·', '…', '→', '€'] {
            assert_eq!(glyph(&patched, c), glyph(inter, c), "{c} must stay");
            assert_ne!(glyph(&patched, c), 0, "{c}");
        }
        assert_eq!(patched.len(), inter.len());
        // not a font: unchanged
        assert_eq!(without_chars(b"nope", &['a']), b"nope");
    }
}

#[cfg(test)]
mod tests_thai {
    /// Thai "ำ" is shaped into two glyphs (NIKHAHIT + SARA AA): the patched epaint
    /// (vendor/epaint) still keeps one glyph per character, so the cursor at the end of the text
    /// is after its last letter — not over the one before it — and every letter is drawn.
    #[test]
    fn thai_text_keeps_one_glyph_per_character() {
        let ctx = egui::Context::default();
        super::install_fonts(&ctx);
        let texts = ["ทำ หกฟหกๆไกๆไก", "น้ำ ค่ำ จำได้", "abc ทำงาน 123"];
        let mut galleys = Vec::new();
        for _ in 0..2 {
            galleys.clear();
            let mut out = ctx.run_ui(Default::default(), |ui| {
                for t in texts {
                    galleys.push(ui.painter().layout_no_wrap(
                        t.into(),
                        egui::FontId::proportional(13.0),
                        egui::Color32::WHITE,
                    ));
                }
            });
            out.textures_delta.clear();
        }
        for (t, g) in texts.iter().zip(&galleys) {
            let row = &g.rows[0].row;
            let chars: Vec<char> = t.chars().collect();
            assert_eq!(row.glyphs.len(), chars.len(), "{t}");
            let got: Vec<char> = row.glyphs.iter().map(|g| g.chr).collect();
            assert_eq!(got, chars, "each glyph names its own character");
            // the cursor at the end is at the end of the last letter
            let end = g
                .pos_from_cursor(egui::text::CCursor::new(chars.len()))
                .min
                .x;
            let last = row.glyphs.last().unwrap();
            assert!(end >= last.max_x() - 0.01, "{t}: {end} vs {}", last.max_x());
        }
        // the NIKHAHIT of ทำ is still drawn — with the ท
        let first = &galleys[0].rows[0].row.glyphs[0];
        assert!(first.extra.is_some(), "ท carries the NIKHAHIT");
    }
}
