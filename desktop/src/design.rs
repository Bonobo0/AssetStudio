//! macOS Human Interface Guidelines styling for the egui chrome.
//!
//! Colors follow the macOS system palette (window, sidebar, content and control
//! backgrounds, label colors, system blue/orange/red) in both appearances.
//! Media previews keep their own colors; the theme never tints asset data.
use eframe::egui::{
    self, Color32 as C, FontFamily, FontId, Response, RichText, Sense, Stroke, TextStyle,
    TextWrapMode, WidgetText,
};
use std::path::{Path, PathBuf};

// Logical points. Keep outer gutters separate from control and group spacing.
pub const GUTTER: i8 = 12;
pub const CONTROL_GAP: f32 = 6.;
pub const SECTION_GAP: f32 = 12.;
pub const CONTROL_HEIGHT: f32 = 26.;

/// Row heights for the sidebar and two-line asset list.
pub const SIDEBAR_ROW: f32 = 28.0;
pub const LIST_ROW: f32 = 42.0;

pub struct Palette {
    /// Window and toolbar background (windowBackgroundColor).
    pub window: C,
    /// Source list background.
    pub sidebar: C,
    /// Content and detail background (controlBackgroundColor / textBackground).
    pub content: C,
    /// Grouped form box background.
    pub group: C,
    /// Push button bezel.
    pub control: C,
    /// Search and text field fill.
    pub field: C,
    pub separator: C,
    pub border: C,
    pub hover: C,
    /// labelColor
    pub ink: C,
    /// secondaryLabelColor
    pub secondary: C,
    /// controlAccentColor (system blue)
    pub accent: C,
    /// Emphasized selection fill for list rows (white text on top).
    pub accent_fill: C,
    pub on_accent: C,
    /// Unemphasized selection, text selection
    pub selection: C,
    /// systemOrange, readable as text
    pub warning: C,
    /// systemRed, readable as text
    pub error: C,
}
impl Palette {
    fn new(dark: bool) -> Self {
        let g = C::from_gray;
        let rgb = C::from_rgb;
        if dark {
            Self {
                window: g(44),
                sidebar: g(37),
                content: g(30),
                group: g(38),
                control: g(70),
                field: g(42),
                separator: g(56),
                border: g(74),
                hover: g(50),
                ink: g(236),
                secondary: g(168),
                accent: rgb(10, 132, 255),
                accent_fill: rgb(0, 88, 208),
                on_accent: C::WHITE,
                selection: rgb(38, 66, 104),
                warning: rgb(255, 159, 10),
                error: rgb(255, 105, 97),
            }
        } else {
            Self {
                window: g(240),
                sidebar: g(232),
                content: g(255),
                group: g(245),
                control: g(255),
                field: g(255),
                separator: g(222),
                border: g(196),
                hover: g(226),
                ink: g(28),
                secondary: g(96),
                accent: rgb(0, 122, 255),
                accent_fill: rgb(0, 99, 225),
                on_accent: C::WHITE,
                selection: rgb(200, 224, 255),
                warning: rgb(156, 76, 0),
                error: rgb(190, 34, 28),
            }
        }
    }
    pub fn at(ctx: &egui::Context) -> Self {
        Self::new(ctx.style().visuals.dark_mode)
    }
    pub fn ui(ui: &egui::Ui) -> Self {
        Self::new(ui.visuals().dark_mode)
    }
}

pub fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::System);
    for (theme, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
        ctx.style_mut_of(theme, |s| {
            let p = Palette::new(dark);
            // 8-point grid and macOS regular control metrics.
            s.spacing.item_spacing = egui::vec2(8., CONTROL_GAP);
            s.spacing.button_padding = egui::vec2(9., 3.);
            s.spacing.interact_size.y = CONTROL_HEIGHT;
            s.spacing.window_margin = egui::Margin::same(GUTTER);
            s.spacing.indent = 12.;
            s.visuals.indent_has_left_vline = false;
            s.spacing.slider_width = 180.;
            s.spacing.menu_margin = egui::Margin::same(6);
            s.spacing.combo_width = 120.;
            // macOS type ramp: body 13, callout 12, footnote 11, title3 15, title2 17, title1 22.
            for (key, size) in [
                (TextStyle::Small, 11.),
                (TextStyle::Body, 13.),
                (TextStyle::Button, 13.),
                (TextStyle::Heading, 17.),
                (TextStyle::Monospace, 12.),
            ] {
                let family = if key == TextStyle::Monospace {
                    FontFamily::Monospace
                } else {
                    FontFamily::Proportional
                };
                s.text_styles.insert(key, FontId::new(size, family));
            }
            let v = &mut s.visuals;
            v.panel_fill = p.content;
            v.window_fill = p.content;
            v.extreme_bg_color = p.field;
            v.text_edit_bg_color = Some(p.field);
            v.code_bg_color = p.group;
            v.faint_bg_color = p.group;
            v.window_stroke = Stroke::new(1.0_f32, p.border);
            v.window_corner_radius = egui::CornerRadius::same(10);
            v.menu_corner_radius = egui::CornerRadius::same(7);
            v.hyperlink_color = p.accent;
            v.error_fg_color = p.error;
            v.warn_fg_color = p.warning;
            v.selection.bg_fill = p.selection;
            v.selection.stroke = Stroke::new(1.0_f32, p.accent);
            v.slider_trailing_fill = true;
            v.widgets.noninteractive.fg_stroke.color = p.ink;
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.separator);
            v.widgets.noninteractive.corner_radius = egui::CornerRadius::same(6);
            for w in [
                &mut v.widgets.inactive,
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
            ] {
                w.corner_radius = egui::CornerRadius::same(6);
                w.fg_stroke.color = p.ink;
                w.bg_stroke = Stroke::new(1.0_f32, p.border);
                w.expansion = 0.;
            }
            v.widgets.inactive.bg_fill = p.control;
            v.widgets.inactive.weak_bg_fill = p.control;
            v.widgets.hovered.bg_fill = p.hover;
            v.widgets.hovered.weak_bg_fill = p.hover;
            v.widgets.active.bg_fill = p.selection;
            v.widgets.active.weak_bg_fill = p.selection;
            v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
            v.widgets.open.weak_bg_fill = p.hover;
        });
    }
}

/// Uppercase-free section header used in source lists and inspectors.
pub fn section_header(ui: &mut egui::Ui, text: &str) {
    let p = Palette::ui(ui);
    ui.label(RichText::new(text).size(11.).strong().color(p.secondary));
}

fn galley(ui: &egui::Ui, text: impl Into<WidgetText>, width: f32) -> std::sync::Arc<egui::Galley> {
    text.into()
        .into_galley(ui, Some(TextWrapMode::Truncate), width, TextStyle::Body)
}

/// Sidebar source-list row: left-aligned label and trailing count.
pub fn source_row(ui: &mut egui::Ui, selected: bool, title: &str, count: usize) -> Response {
    let p = Palette::ui(ui);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), SIDEBAR_ROW),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let (text, muted) = if selected {
            painter.rect_filled(rect, 6, p.accent_fill);
            (p.on_accent, p.on_accent.gamma_multiply(0.85))
        } else {
            if response.hovered() {
                painter.rect_filled(rect, 6, p.hover);
            }
            (p.ink, p.secondary)
        };
        let mid = rect.center().y;
        let trailing = galley(
            ui,
            RichText::new(count.to_string()).size(11.).color(muted),
            40.,
        );
        painter.galley(
            egui::pos2(
                rect.right() - 8. - trailing.size().x,
                mid - trailing.size().y / 2.,
            ),
            trailing.clone(),
            muted,
        );
        let label_w = rect.width() - 10. - trailing.size().x - 16.;
        let label = galley(ui, RichText::new(title).color(text), label_w.max(10.));
        painter.galley(
            egui::pos2(rect.left() + 10., mid - label.size().y / 2.),
            label,
            text,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::Default)
}

/// Content-list row: title, secondary subtitle and an optional trailing star.
/// `warning` shows the subtitle in the warning color with a caution glyph.
pub fn list_row(
    ui: &mut egui::Ui,
    selected: bool,
    title: &str,
    subtitle: &str,
    warning: bool,
    starred: bool,
) -> Response {
    let p = Palette::ui(ui);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), LIST_ROW), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let inner = rect.shrink2(egui::vec2(0., 1.));
        let (ink, secondary, warn) = if selected {
            painter.rect_filled(inner, 6, p.accent_fill);
            (p.on_accent, p.on_accent.gamma_multiply(0.85), p.on_accent)
        } else {
            if response.hovered() {
                painter.rect_filled(inner, 6, p.hover);
            }
            (p.ink, p.secondary, p.warning)
        };
        let left = rect.left() + 10.;
        let star_w = if starred { 20. } else { 0. };
        let width = (rect.width() - 20. - star_w).max(10.);
        let top = galley(ui, RichText::new(title).size(13.).color(ink), width);
        painter.galley(egui::pos2(left, rect.top() + 5.), top, ink);
        let mut sub_left = left;
        if warning {
            let glyph = galley(ui, RichText::new("⚠").size(11.).color(warn), 20.);
            sub_left += glyph.size().x + 4.;
            painter.galley(egui::pos2(left, rect.top() + 23.), glyph, warn);
        }
        let bottom = galley(
            ui,
            RichText::new(subtitle).size(11.).color(secondary),
            (width - (sub_left - left)).max(10.),
        );
        painter.galley(egui::pos2(sub_left, rect.top() + 23.), bottom, secondary);
        if starred {
            painter.text(
                egui::pos2(rect.right() - 14., rect.center().y),
                egui::Align2::CENTER_CENTER,
                "★",
                FontId::proportional(12.),
                if selected { p.on_accent } else { p.warning },
            );
        }
    }
    response
}

/// Default (prominent) push button: accent fill, white label.
pub fn primary_button(ui: &egui::Ui, text: &str) -> egui::Button<'static> {
    let p = Palette::ui(ui);
    egui::Button::new(RichText::new(text.to_owned()).color(p.on_accent))
        .fill(p.accent_fill)
        .stroke(Stroke::NONE)
}

/// Grouped form box (macOS inset grouped content).
pub fn group<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let p = Palette::ui(ui);
    egui::Frame::new()
        .fill(p.group)
        .stroke(Stroke::new(1.0_f32, p.separator))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(GUTTER, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// One label/value row inside a group; labels share a leading column.
pub fn form_row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    let p = Palette::ui(ui);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(64., ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| ui.label(RichText::new(label).color(p.secondary)),
        );
        add(ui);
    });
}

/// Caution text in systemOrange with a warning glyph.
pub fn warning(ui: &mut egui::Ui, text: impl std::fmt::Display) -> Response {
    let p = Palette::ui(ui);
    ui.label(RichText::new(format!("⚠ {text}")).color(p.warning))
}

/// Same as [`warning`] at footnote size.
pub fn warning_small(ui: &mut egui::Ui, text: impl std::fmt::Display) -> Response {
    let p = Palette::ui(ui);
    ui.label(RichText::new(format!("⚠ {text}")).small().color(p.warning))
}

/// Inline banner for notices; returns true when dismissed.
pub fn banner(ui: &mut egui::Ui, message: &str, error: bool) -> bool {
    let p = Palette::ui(ui);
    let mut close = false;
    egui::Frame::new()
        .fill(p.group)
        .stroke(Stroke::new(1.0_f32, p.separator))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.small_button("닫기").clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(message).color(if error {
                                p.error
                            } else {
                                p.ink
                            }))
                            .wrap(),
                        );
                    });
                });
            });
        });
    close
}

/// A small down chevron, drawn with lines so it never depends on a font
/// having a glyph for it.
pub fn chevron_down(painter: &egui::Painter, center: egui::Pos2, color: C) {
    let (w, h) = (3.5_f32, 2.0_f32);
    painter.line(
        vec![
            center + egui::vec2(-w, -h),
            center + egui::vec2(0.0, h),
            center + egui::vec2(w, -h),
        ],
        Stroke::new(1.4_f32, color),
    );
}

pub fn path_label(ui: &mut egui::Ui, path: &Path) {
    let p = Palette::ui(ui);
    let path = path.to_string_lossy();
    ui.add(egui::Label::new(RichText::new(path.as_ref()).small().color(p.secondary)).truncate())
        .on_hover_text(path.as_ref());
}

/// Centered empty-state placeholder.
pub fn empty_state(ui: &mut egui::Ui, title: &str) {
    let p = Palette::ui(ui);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.18).clamp(12., 80.));
        ui.label(RichText::new(title).size(17.).strong().color(p.secondary));
    });
}

fn face(path: &Path, korean: bool, preferred: u32) -> Option<egui::FontData> {
    let bytes = crate::files::read(path, 60 * 1024 * 1024).ok()?;
    let n = ttf_parser::fonts_in_collection(&bytes).unwrap_or(1).min(64);
    let index = (0..n)
        .filter_map(|i| {
            let f = ttf_parser::Face::parse(&bytes, i).ok()?;
            f.glyph_index(if korean { '한' } else { 'A' })?;
            Some((
                i,
                (
                    korean && i != preferred,
                    f.is_italic(),
                    f.weight().to_number().abs_diff(400),
                ),
            ))
        })
        .min_by_key(|v| v.1)?
        .0;
    let mut data = egui::FontData::from_owned(bytes);
    data.index = index;
    Some(data)
}

const BUNDLED_INTER: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");
const BUNDLED_KOREAN: &[u8] = include_bytes!("../fonts/NotoSansKR-UI.ttf");
const INTER: &str = "Inter";
const NOTO_KR: &str = "Bundled Korean";

fn bundled_fonts(
    native: Option<egui::FontData>,
    korean: Option<egui::FontData>,
) -> egui::FontDefinitions {
    let mut defs = egui::FontDefinitions::default();
    let mut proportional = Vec::new();
    let mut mono = Vec::new();
    defs.font_data.insert(
        INTER.into(),
        egui::FontData::from_static(BUNDLED_INTER).into(),
    );
    defs.font_data.insert(
        NOTO_KR.into(),
        egui::FontData::from_static(BUNDLED_KOREAN).into(),
    );
    if let Some(native) = native {
        let key = "macOS SF Pro";
        defs.font_data.insert(key.into(), native.into());
        proportional.push(key.into());
    }
    proportional.push(INTER.into());
    let mut mono_fallback = Vec::new();
    if let Some(korean) = korean {
        let key = "Local Korean";
        defs.font_data.insert(key.into(), korean.into());
        proportional.push(key.into());
        mono_fallback.push(key.into());
    }
    proportional.push(NOTO_KR.into());
    mono_fallback.push(NOTO_KR.into());
    proportional.extend(
        defs.families
            .remove(&FontFamily::Proportional)
            .unwrap_or_default(),
    );
    mono.extend(
        defs.families
            .remove(&FontFamily::Monospace)
            .unwrap_or_default(),
    );
    mono.extend(mono_fallback);
    defs.families.insert(FontFamily::Proportional, proportional);
    defs.families.insert(FontFamily::Monospace, mono);
    defs
}

pub fn fonts(ctx: &egui::Context) {
    let native = std::iter::once(system_font())
        .flatten()
        .chain([
            #[cfg(target_os = "macos")]
            PathBuf::from("/System/Library/Fonts/.SFNS.ttf"),
            #[cfg(target_os = "macos")]
            PathBuf::from("/System/Library/Fonts/SFNS.ttf"),
        ])
        .find_map(|p| face(&p, false, 0));
    let korean = std::env::var_os("MEDIA_STUDIO_FONT")
        .into_iter()
        .map(PathBuf::from)
        .chain([
            #[cfg(target_os = "macos")]
            PathBuf::from("/System/Library/Fonts/AppleSDGothicNeo.ttc"),
        ])
        .find_map(|p| face(&p, true, 0));
    ctx.set_fonts(bundled_fonts(native, korean));
}

#[cfg(not(target_os = "macos"))]
fn system_font() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "macos")]
fn system_font() -> Option<PathBuf> {
    use std::{
        ffi::{CStr, OsStr, c_void},
        os::unix::ffi::OsStrExt,
        ptr::NonNull,
    };
    type Cf = *const c_void;
    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        static kCTFontURLAttribute: Cf;
        fn CTFontCreateUIFontForLanguage(kind: u32, size: f64, language: Cf) -> Cf;
        fn CTFontCopyAttribute(font: Cf, attribute: Cf) -> Cf;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: Cf);
        fn CFURLGetFileSystemRepresentation(url: Cf, resolve: u8, buf: *mut u8, max: isize) -> u8;
    }
    struct Owned(NonNull<c_void>);
    impl Owned {
        fn take(value: Cf) -> Option<Self> {
            NonNull::new(value.cast_mut()).map(Self)
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0.as_ptr()) }
        }
    }
    // kCTFontUIFontSystem = 2; obtain the OS font, don't bundle Apple font files.
    unsafe {
        let font = Owned::take(CTFontCreateUIFontForLanguage(2, 13., std::ptr::null()))?;
        let url = Owned::take(CTFontCopyAttribute(font.0.as_ptr(), kCTFontURLAttribute))?;
        let mut buf = [0u8; 4096];
        if CFURLGetFileSystemRepresentation(url.0.as_ptr(), 1, buf.as_mut_ptr(), buf.len() as isize)
            == 0
        {
            return None;
        }
        Some(PathBuf::from(OsStr::from_bytes(
            CStr::from_bytes_until_nul(&buf).ok()?.to_bytes(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_labels_have_readable_contrast() {
        fn l(c: C) -> f32 {
            let lin = |v: u8| {
                let x = f32::from(v) / 255.;
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        }
        let ratio = |a: C, b: C| {
            let (a, b) = (l(a), l(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for dark in [false, true] {
            let p = Palette::new(dark);
            let surfaces = [p.window, p.sidebar, p.content, p.group, p.field, p.hover];
            for text in [p.ink, p.secondary] {
                assert_eq!(text.r(), text.g());
                assert_eq!(text.g(), text.b());
                for bg in surfaces {
                    assert!(ratio(text, bg) >= 4.5, "dark={dark} {text:?} on {bg:?}");
                }
            }
            // Selected rows draw white on accent_fill; the selection tint only
            // sits behind primary text (menu items, highlighted text).
            assert!(ratio(p.ink, p.selection) >= 4.5);
            for text in [p.warning, p.error] {
                for bg in surfaces {
                    assert!(ratio(text, bg) >= 4.5, "dark={dark} {text:?} on {bg:?}");
                }
            }
            assert!(ratio(p.on_accent, p.accent_fill) >= 4.5);
            assert!(ratio(p.ink, p.control) >= 4.5);
        }
    }
    #[test]
    fn chrome_symbols_have_glyphs_without_a_system_font() {
        // Symbols drawn as text in the toolbar, lists and banners. Anything
        // missing from every bundled font shows as an empty box on
        // Windows/Linux, as "▾" did beside the project name.
        let defs = bundled_fonts(None, None);
        let faces: Vec<_> = defs.families[&FontFamily::Proportional]
            .iter()
            .map(|name| defs.font_data[name].font.clone())
            .collect();
        let covered = |c: char| {
            faces.iter().any(|bytes| {
                ttf_parser::Face::parse(bytes, 0)
                    .ok()
                    .and_then(|face| face.glyph_index(c))
                    .is_some()
            })
        };
        for c in "★☆⚠…·".chars() {
            assert!(covered(c), "no bundled glyph for {c:?}");
        }
    }
    #[test]
    fn embedded_fonts_cover_hangul_without_a_system_font() {
        let defs = bundled_fonts(None, None);
        let family = &defs.families[&FontFamily::Proportional];
        assert_eq!(&family[..2], &[INTER, NOTO_KR]);
        let hangul = ttf_parser::Face::parse(BUNDLED_KOREAN, 0).unwrap();
        assert!(
            (0xac00..=0xd7a3)
                .all(|code| hangul.glyph_index(char::from_u32(code).unwrap()).is_some())
        );
        assert!(
            ttf_parser::Face::parse(BUNDLED_INTER, 0)
                .unwrap()
                .glyph_index('A')
                .is_some()
        );
        let simulated = bundled_fonts(Some(egui::FontData::from_static(BUNDLED_INTER)), None);
        assert_eq!(
            simulated.families[&FontFamily::Proportional][0],
            "macOS SF Pro"
        );
        let ctx = egui::Context::default();
        ctx.set_fonts(defs);
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.label("Media Studio / 한글 에셋 불러오기");
            });
        });
        assert!(
            !out.textures_delta.set.is_empty(),
            "egui rasterizes the bundled fonts"
        );
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn sf_system_face_is_usable() {
        let usable = system_font()
            .into_iter()
            .chain([
                "/System/Library/Fonts/.SFNS.ttf".into(),
                "/System/Library/Fonts/SFNS.ttf".into(),
            ])
            .any(|path| face(&path, false, 0).is_some());
        assert!(usable, "macOS did not expose a usable system SF face");
    }
}
