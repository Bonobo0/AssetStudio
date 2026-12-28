mod document;
mod editor;
mod filter;
mod hud_skin;
mod layout;
mod slice_image;
mod stylesheet;

use crate::{design, files, latest::Latest};
pub(crate) use document::direct_dependencies;
use document::{Document, Edits, ElementId, RenderNode};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Rect, RichText, Stroke, StrokeKind, pos2, vec2,
};
use filter::{ImageFilter, ImageTexture};
use layout::{Placed, color, edge, fit, font_px, num, screen, text};
use std::{
    collections::BTreeMap,
    io::Cursor,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::Duration,
};

#[derive(Default)]
pub struct Panel {
    selection: Option<PathBuf>,
    pending: Latest<files::Result<Loaded>>,
    loaded: Option<files::Result<Loaded>>,
    images: BTreeMap<String, ImageTexture>,
    image_filter: ImageFilter,
    skin_picker: hud_skin::Picker,
    source: bool,
    viewport: usize,
    dark_canvas: bool,
    editor_hidden: bool,
    editor: editor::Editor,
    edited: Option<RenderNode>,
    stylesheet: stylesheet::State,
    library_asset: Option<PathBuf>,
    related_uxml: Option<String>,
}

struct Loaded {
    doc: Document,
    inspection: Option<stylesheet::Inspection>,
    edited: Option<RenderNode>,
    pixels: BTreeMap<String, egui::ColorImage>,
}

impl Panel {
    pub fn reset(&mut self) {
        self.selection = None;
        self.pending.clear();
        self.loaded = None;
        self.images.clear();
        self.edited = None;
    }

    fn select(&mut self, ctx: &egui::Context, root: &Path, source_root: &Path, path: &Path) {
        if self.selection.as_deref() == Some(path) {
            return;
        }
        self.reset();
        self.selection = Some(path.into());
        let skin = self.skin_picker.choice(path).map(str::to_owned);
        let draft = self.editor.edits(path).cloned();
        let (root, source_root, path) = (root.to_owned(), source_root.to_owned(), path.to_owned());
        self.pending.request(ctx, move || {
            load(&root, &source_root, &path, skin.as_deref(), draft.as_ref())
        });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, root: &Path, source_root: &Path, path: &Path) {
        if self.library_asset.as_deref() != Some(path) {
            self.library_asset = Some(path.to_owned());
            self.related_uxml = None;
            self.stylesheet = Default::default();
        }
        if self.related_uxml.is_some() && ui.small_button("USS로 돌아가기").clicked() {
            self.related_uxml = None;
            self.source = false;
        }
        let related_path = self
            .related_uxml
            .as_deref()
            .and_then(|rel| document::locate(root, source_root, rel));
        if self.related_uxml.is_some() && related_path.is_none() {
            self.related_uxml = None;
            design::warning(ui, "연결된 UXML 파일이 없습니다.");
        }
        let active = related_path.as_deref().unwrap_or(path);
        let effective_root = if active.starts_with(root) {
            root
        } else {
            source_root
        };
        self.select(ui.ctx(), effective_root, source_root, active);
        self.poll(ui.ctx());
        let Some(loaded) = &self.loaded else {
            ui.spinner();
            return;
        };
        let loaded = match loaded {
            Ok(d) => d,
            Err(message) => {
                design::warning(ui, message);
                return;
            }
        };
        let doc = &loaded.doc;
        let mut skin_changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut self.source,
                false,
                if doc.is_uss {
                    "스타일 샘플"
                } else {
                    "미리보기"
                },
            );
            ui.selectable_value(&mut self.source, true, "원문");
            if !self.source {
                ui.separator();
                if !doc.is_uss {
                    egui::ComboBox::from_id_salt("ui-studio-viewport")
                        .selected_text(sizes()[self.viewport].0)
                        .width(108.)
                        .show_ui(ui, |ui| {
                            for (i, (label, _)) in sizes().iter().enumerate() {
                                ui.selectable_value(&mut self.viewport, i, *label);
                            }
                        });
                    if ui
                        .selectable_label(!self.editor_hidden, "요소 편집")
                        .clicked()
                    {
                        self.editor_hidden = !self.editor_hidden;
                    }
                }
                if let Some(skins) = &doc.skins {
                    skin_changed = self.skin_picker.show(ui, active, skins);
                }
                self.image_filter.control(ui, &mut self.images);
                ui.selectable_value(&mut self.dark_canvas, false, "밝게");
                ui.selectable_value(&mut self.dark_canvas, true, "어둡게");
            }
        });
        if skin_changed {
            self.reset();
            ui.ctx().request_repaint();
            return;
        }
        if self.source {
            egui::ScrollArea::both()
                .id_salt("ui-studio-source")
                .max_height(620.)
                .show(ui, |ui| {
                    // Plain code can be selected; avoid constructing galleys for a megabyte of source in one frame.
                    let mut end = doc.source.len().min(384 * 1024);
                    while !doc.source.is_char_boundary(end) {
                        end -= 1;
                    }
                    let mut shown = &doc.source[..end];
                    let edit = egui::TextEdit::multiline(&mut shown)
                        .font(egui::TextStyle::Monospace)
                        .code_editor()
                        .desired_width(f32::INFINITY);
                    ui.add(edit);
                    if end < doc.source.len() {
                        ui.label("원문 처음 384 KB");
                    }
                });
            return;
        }
        ui.add_space(6.);
        if let Some(inspection) = &loaded.inspection {
            if let Some(relative) = stylesheet::show(
                ui,
                inspection,
                &mut self.stylesheet,
                self.dark_canvas,
                &self.images,
            ) {
                self.related_uxml = Some(relative);
                ui.ctx().request_repaint();
            }
        } else {
            let current = self.edited.as_ref().unwrap_or(&doc.root);
            let (title, virtual_size) = sizes()[self.viewport];
            let selected = (!self.editor_hidden)
                .then(|| self.editor.selected(active))
                .flatten();
            let width = ui.available_width().max(100.);
            let height = if self.editor_hidden {
                (ui.available_height() - 26.).clamp(230., 640.)
            } else {
                (ui.available_height() * 0.58).clamp(200., 425.)
            };
            if let Some(id) = canvas(
                ui,
                current,
                virtual_size,
                vec2(width, height),
                self.dark_canvas,
                &self.images,
                selected,
                !self.editor_hidden,
            ) {
                self.editor.pick(active, id);
            }
            ui.add_space(4.);
            let status = format!("{title} · USS {}개", doc.sheets);
            ui.label(RichText::new(status).small().color(design::Palette::ui(ui).secondary))
                .on_hover_text("UI Toolkit 근사 미리보기. C#·런타임 데이터, 애니메이션 및 커스텀 렌더링은 실행하지 않습니다.");
            if !self.editor_hidden {
                ui.add_space(6.);
                if self.editor.show(ui, active, doc, current) {
                    self.edited = self
                        .editor
                        .preview(active, doc, self.skin_picker.choice(active));
                    ui.ctx().request_repaint();
                }
            }
        }
        if !doc.warnings.is_empty() {
            egui::CollapsingHeader::new(format!("미리보기 알림 {}", doc.warnings.len()))
                .id_salt("ui-studio-diagnostics")
                .show(ui, |ui| {
                    for w in doc.warnings.iter().take(10) {
                        design::warning(ui, w);
                    }
                    if doc.warnings.len() > 10 {
                        ui.label(format!("외 {}개", doc.warnings.len() - 10));
                    }
                });
        }
    }

    #[cfg(test)]
    pub fn selected_property(&self, name: &str, key: &str) -> Option<&str> {
        fn find<'a>(node: &'a RenderNode, name: &str) -> Option<&'a RenderNode> {
            if node.raw.attr("name") == name {
                Some(node)
            } else {
                node.children.iter().find_map(|child| find(child, name))
            }
        }
        let doc = &self.loaded.as_ref()?.as_ref().ok()?.doc;
        find(self.edited.as_ref().unwrap_or(&doc.root), name).map(|n| n.prop(key))
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(next) = self.pending.take_ready(ctx) else {
            if self.pending.busy() {
                ctx.request_repaint_after(Duration::from_millis(25));
            }
            return;
        };
        let next = match next {
            Ok(next) => next,
            Err(TryRecvError::Disconnected) => Err("UI 미리보기 읽기 실패".into()),
            Err(TryRecvError::Empty) => return,
        };
        self.loaded = Some(next.map(|mut data| {
            for (path, pixels) in std::mem::take(&mut data.pixels) {
                let texture = ImageTexture::new(ctx, &path, pixels, self.image_filter);
                self.images.insert(path, texture);
            }
            self.edited = data.edited.take();
            data
        }));
    }
}

#[allow(clippy::too_many_arguments)]
fn canvas(
    ui: &mut egui::Ui,
    node: &RenderNode,
    virtual_size: egui::Vec2,
    size: egui::Vec2,
    dark: bool,
    images: &BTreeMap<String, ImageTexture>,
    selected: Option<ElementId>,
    editing: bool,
) -> Option<ElementId> {
    let (rect, response) = ui.allocate_exact_size(
        size,
        if editing {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let zoom = (rect.width() / virtual_size.x).min(rect.height() / virtual_size.y);
    let canvas = Rect::from_center_size(rect.center(), virtual_size * zoom);
    let theme = Theme::new(dark);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), design::Palette::ui(ui).group);
    let painter = ui.painter().with_clip_rect(canvas);
    painter.rect_filled(canvas, 0, theme.canvas);
    let tree = fit(node, virtual_size);
    let render = Drawing {
        canvas,
        zoom,
        theme,
        images,
    };
    render.node(painter.clone(), &tree, 1.);
    fn selection(node: &Placed<'_>, id: ElementId, clip: Rect) -> Option<Rect> {
        if node.node.hidden() {
            return None;
        }
        if node.node.id == id {
            let area = node.rect.intersect(clip);
            return area.is_positive().then_some(area);
        }
        node.children
            .iter()
            .find_map(|child| selection(child, id, child_clip(node, clip)))
    }
    fn child_clip(node: &Placed<'_>, clip: Rect) -> Rect {
        if node.node.prop("overflow") == "hidden" || node.node.raw.kind == "ScrollView" {
            clip.intersect(node.rect)
        } else {
            clip
        }
    }
    fn hit(node: &Placed<'_>, point: egui::Pos2, clip: Rect) -> Option<ElementId> {
        if !clip.contains(point) || node.node.hidden() {
            return None;
        }
        node.children
            .iter()
            .rev()
            .find_map(|child| hit(child, point, child_clip(node, clip)))
            .or_else(|| node.rect.contains(point).then_some(node.node.id))
    }
    let clip = Rect::from_min_size(egui::Pos2::ZERO, virtual_size);
    if let Some(area) = selected.and_then(|id| selection(&tree, id, clip)) {
        painter.rect_stroke(
            screen(canvas, area, zoom),
            0,
            Stroke::new(1.5_f32, theme.accent),
            StrokeKind::Inside,
        );
    }
    ui.painter().rect_stroke(
        canvas,
        0,
        Stroke::new(1_f32, theme.border),
        StrokeKind::Inside,
    );
    if response.clicked() {
        response
            .interact_pointer_pos()
            .filter(|p| canvas.contains(*p))
            .and_then(|p| hit(&tree, egui::Pos2::ZERO + (p - canvas.min) / zoom, clip))
    } else {
        None
    }
}

fn sizes() -> [(&'static str, egui::Vec2); 4] {
    [
        ("960 × 540", vec2(960., 540.)),
        ("1280 × 720", vec2(1280., 720.)),
        ("1920 × 1080", vec2(1920., 1080.)),
        ("390 × 844", vec2(390., 844.)),
    ]
}

fn load(
    root: &Path,
    source_root: &Path,
    path: &Path,
    skin: Option<&str>,
    draft: Option<&Edits>,
) -> files::Result<Loaded> {
    let mut doc = document::load(root, source_root, path)?;
    let inspection = doc
        .is_uss
        .then(|| stylesheet::inspect(root, source_root, path, &doc.source));
    let skin = doc
        .skins
        .as_ref()
        .and_then(|skins| skin.filter(|name| skins.variants.iter().any(|v| v == name)));
    let edited = (skin.is_some() || draft.is_some())
        .then(|| doc.edited(draft.unwrap_or(&Edits::new()), skin));
    let mut referenced = if doc.skins.is_some() {
        // Only decode the selected HUD's backgrounds; changing skin drops the old textures
        // and feeds a replacement through the same latest-only worker.
        Document::image_references_in(edited.as_ref().unwrap_or(&doc.root))
    } else {
        doc.image_references()
    };
    if let Some(inspection) = &inspection {
        referenced.extend(inspection.image_references());
    }
    let mut pixels = BTreeMap::new();
    let mut decoded = 0;
    for rel in referenced.into_iter().take(24) {
        let outcome: files::Result<egui::ColorImage> = (|| {
            let path = document::locate(root, source_root, &rel).ok_or("파일 없음")?;
            if files::extension(&path) != "png" {
                return Err("PNG만 표시됩니다.".into());
            }
            if files::lfs_size(&path).is_some() {
                return Err("Git LFS 원본 없음".into());
            }
            let bytes = files::read(&path, 8 * 1024 * 1024)?;
            let mut reader =
                image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
            let mut limit = image::Limits::default();
            limit.max_image_width = Some(4096);
            limit.max_image_height = Some(4096);
            limit.max_alloc = Some(32 * 1024 * 1024);
            reader.limits(limit);
            let img = reader.decode().map_err(files::err)?.into_rgba8();
            if decoded + img.len() > 32 * 1024 * 1024 {
                return Err("미리보기 이미지 메모리 한도 초과".into());
            }
            decoded += img.len();
            Ok(egui::ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                img.as_raw(),
            ))
        })();
        match outcome {
            Ok(image) => {
                pixels.insert(rel, image);
            }
            Err(error) => doc.warnings.push(format!("{rel}: {error}")),
        }
    }
    Ok(Loaded {
        doc,
        inspection,
        edited,
        pixels,
    })
}

#[derive(Clone, Copy)]
struct Theme {
    canvas: Color32,
    text: Color32,
    input: Color32,
    border: Color32,
    accent: Color32,
}
impl Theme {
    fn new(dark: bool) -> Self {
        let c = Color32::from_rgb;
        if dark {
            Self {
                canvas: c(35, 36, 39),
                text: c(235, 235, 239),
                input: c(51, 53, 57),
                border: c(92, 94, 100),
                accent: c(90, 158, 247),
            }
        } else {
            Self {
                canvas: c(250, 250, 251),
                text: c(38, 38, 42),
                input: c(238, 238, 241),
                border: c(171, 174, 180),
                accent: c(28, 102, 185),
            }
        }
    }
}

struct Drawing<'a> {
    canvas: Rect,
    zoom: f32,
    theme: Theme,
    images: &'a BTreeMap<String, ImageTexture>,
}
impl Drawing<'_> {
    fn node(&self, painter: egui::Painter, placed: &Placed<'_>, opacity: f32) {
        let node = placed.node;
        let opacity = opacity * num(node.prop("opacity")).unwrap_or(1.).clamp(0., 1.);
        if opacity <= 0. || node.hidden() {
            return;
        }
        let z = self.zoom;
        let rect = screen(self.canvas, placed.rect, z);
        let visible = rect.is_positive() && rect.intersects(painter.clip_rect());
        let mut sub = painter.clone();
        if node.prop("overflow") == "hidden" || node.raw.kind == "ScrollView" {
            sub = painter.with_clip_rect(rect);
        }
        if visible {
            let colorize = |c: Color32| c.gamma_multiply(opacity);
            let theme = self.theme;
            let kind = node.raw.kind.as_str();
            let input = matches!(
                kind,
                "Button"
                    | "TextField"
                    | "IntegerField"
                    | "FloatField"
                    | "DoubleField"
                    | "DropdownField"
                    | "EnumField"
            );
            let radius = |specific: &str| {
                num(node.prop(specific))
                    .or_else(|| num(node.prop("border-radius")))
                    .unwrap_or(if input { 4. } else { 0. })
                    .mul_add(z, 0.)
                    .clamp(0., 255.) as u8
            };
            let radius = CornerRadius {
                nw: radius("border-top-left-radius"),
                ne: radius("border-top-right-radius"),
                sw: radius("border-bottom-left-radius"),
                se: radius("border-bottom-right-radius"),
            };
            let default_bg = if input {
                theme.input
            } else {
                Color32::TRANSPARENT
            };
            let bg = color(node.prop("background-color")).unwrap_or(default_bg);
            if bg != Color32::TRANSPARENT {
                sub.rect_filled(rect, radius, colorize(bg));
            }
            if let Some(texture) = document::image_ref(&node.style, "background-image")
                .and_then(|r| self.images.get(&r))
            {
                let tint = color(node.prop("-unity-background-image-tint-color"))
                    .unwrap_or(Color32::WHITE);
                let mut uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
                let mut target = rect;
                let image = texture.size_vec2();
                let image_ratio = image.x / image.y;
                let box_ratio = rect.width() / rect.height();
                match (
                    node.prop("-unity-background-scale-mode"),
                    node.prop("background-size"),
                ) {
                    ("scale-to-fit", _) | (_, "contain") => {
                        let fit = (rect.width() / image.x).min(rect.height() / image.y);
                        target = Rect::from_center_size(rect.center(), image * fit);
                    }
                    ("scale-and-crop", _) | (_, "cover") => {
                        if image_ratio > box_ratio {
                            let w = box_ratio / image_ratio;
                            uv.min.x = (1. - w) * 0.5;
                            uv.max.x = 1. - uv.min.x;
                        } else {
                            let h = image_ratio / box_ratio;
                            uv.min.y = (1. - h) * 0.5;
                            uv.max.y = 1. - uv.min.y;
                        }
                    }
                    _ => (),
                }
                if let Some(regions) = slice_image::regions(node, rect, image, z) {
                    for (patch, coordinates) in regions {
                        if patch.is_positive() && coordinates.is_positive() {
                            sub.image(texture.id(), patch, coordinates, colorize(tint));
                        }
                    }
                } else {
                    sub.image(texture.id(), target, uv, colorize(tint));
                }
            }
            let e = edge(node, "border", "width", placed.rect.width());
            let default_border = if input
                && !node
                    .style
                    .keys()
                    .any(|k| k.starts_with("border") && k.ends_with("width"))
            {
                1.
            } else {
                0.
            };
            let colors = [
                "border-top-color",
                "border-right-color",
                "border-bottom-color",
                "border-left-color",
            ]
            .map(|key| {
                color(node.prop(key))
                    .or_else(|| color(node.prop("border-color")))
                    .unwrap_or(theme.border)
            });
            let widths = [e.t, e.r, e.b, e.l].map(|w| w.max(default_border));
            if widths[0] > 0.
                && widths.iter().all(|&w| w == widths[0])
                && colors.iter().all(|&c| c == colors[0])
            {
                sub.rect_stroke(
                    rect,
                    radius,
                    Stroke::new(widths[0] * z, colorize(colors[0])),
                    StrokeKind::Inside,
                );
            } else {
                for ((line, width), col) in [
                    [rect.left_top(), rect.right_top()],
                    [rect.right_top(), rect.right_bottom()],
                    [rect.right_bottom(), rect.left_bottom()],
                    [rect.left_bottom(), rect.left_top()],
                ]
                .into_iter()
                .zip(widths)
                .zip(colors)
                {
                    if width > 0. {
                        sub.line_segment(line, Stroke::new(width * z, colorize(col)));
                    }
                }
            }
            let paint = sub.with_clip_rect(rect);
            let mut content = screen(
                self.canvas,
                edge(node, "padding", "", placed.rect.width()).inner(placed.rect),
                z,
            );
            let mid = content.center().y;
            let value = |key: &str| node.raw.attr(key);
            let foreground = colorize(color(node.prop("color")).unwrap_or(theme.text));
            let accent = colorize(theme.accent);
            match kind {
                "Toggle" => {
                    let r = Rect::from_center_size(
                        pos2(content.left() + 12. * z, mid),
                        vec2(16., 16.) * z,
                    );
                    let checked = matches!(value("value"), "true" | "True" | "1");
                    paint.rect(
                        r,
                        3,
                        if checked {
                            accent
                        } else {
                            colorize(theme.input)
                        },
                        Stroke::new(1. * z, colorize(theme.border)),
                        StrokeKind::Inside,
                    );
                    if checked {
                        paint.line(
                            vec![
                                r.left_center() + vec2(3., 0.) * z,
                                r.center() + vec2(-1., 3.) * z,
                                r.right_center() + vec2(-3., -4.) * z,
                            ],
                            Stroke::new(1.8 * z, Color32::WHITE),
                        );
                    }
                    content.min.x += 25. * z;
                }
                "Slider" | "SliderInt" | "MinMaxSlider" | "ProgressBar" => {
                    let low = num(value("low-value")).unwrap_or(0.);
                    let high = num(value("high-value")).unwrap_or(100.);
                    let value = num(value("value")).unwrap_or((high + low) * 0.5);
                    let t = ((value - low) / (high - low).max(0.0001)).clamp(0., 1.);
                    let slider = kind != "ProgressBar";
                    let rail = Rect::from_min_max(
                        pos2(content.left() + 7. * z, mid - 2. * z),
                        pos2(
                            (content.right() - 7. * z).max(content.left() + 7. * z),
                            mid + 2. * z,
                        ),
                    );
                    let join = egui::lerp(rail.left()..=rail.right(), t);
                    paint.rect_filled(rail, 3, colorize(theme.border));
                    paint.rect_filled(
                        Rect::from_min_max(rail.min, pos2(join, rail.bottom())),
                        3,
                        accent,
                    );
                    if slider {
                        paint.circle_filled(pos2(join, mid), 6. * z, accent);
                    }
                }
                "DropdownField" | "EnumField" => {
                    let a = pos2(content.right() - 11. * z, mid);
                    paint.line(
                        vec![
                            a + vec2(-4., -2.) * z,
                            a + vec2(0., 2.) * z,
                            a + vec2(4., -2.) * z,
                        ],
                        Stroke::new(1.5 * z, foreground),
                    );
                    content.max.x = (content.max.x - 18. * z).max(content.min.x);
                    if content.min.x == rect.min.x {
                        content.min.x += 6. * z;
                    }
                }
                "TextField" | "IntegerField" | "FloatField" | "DoubleField" => {
                    if content.min.x == rect.min.x {
                        content.min.x += 6. * z;
                    }
                }
                _ => (),
            }
            let message = text(node);
            if !message.is_empty()
                && !matches!(
                    kind,
                    "Slider" | "SliderInt" | "MinMaxSlider" | "ProgressBar"
                )
                && content.is_positive()
            {
                let font = FontId::proportional((font_px(node) * z).max(1.));
                let wrap = if node.prop("white-space") == "normal" {
                    content.width()
                } else {
                    f32::INFINITY
                };
                let message = message.chars().take(2048).collect::<String>();
                let galley = paint.layout(message, font, foreground, wrap);
                let size = galley.size();
                let align = node.prop("-unity-text-align");
                let align = if align.is_empty() {
                    if kind == "Button" {
                        "middle-center"
                    } else {
                        "middle-left"
                    }
                } else {
                    align
                };
                let x = if align.ends_with("center") {
                    content.center().x - size.x * 0.5
                } else if align.ends_with("right") {
                    content.right() - size.x
                } else {
                    content.left()
                };
                let y = if align.starts_with("upper") {
                    content.top()
                } else if align.starts_with("lower") {
                    content.bottom() - size.y
                } else {
                    content.center().y - size.y * 0.5
                };
                paint.galley(pos2(x, y), galley, foreground);
            }
        }
        for child in &placed.children {
            self.node(sub.clone(), child, opacity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(root: &Path, name: &str, contents: &str) -> PathBuf {
        let out = root.join(name);
        fs::create_dir_all(out.parent().unwrap()).unwrap();
        fs::write(&out, contents).unwrap();
        out
    }

    fn find<'a>(el: &'a RenderNode, name: &str) -> Option<&'a RenderNode> {
        if el.raw.attr("name") == name {
            Some(el)
        } else {
            el.children.iter().find_map(|n| find(n, name))
        }
    }
    fn located<'a, 'b>(el: &'b Placed<'a>, name: &str) -> Option<&'b Placed<'a>> {
        if el.node.raw.attr("name") == name {
            Some(el)
        } else {
            el.children.iter().find_map(|n| located(n, name))
        }
    }

    #[test]
    fn linked_styles_cascade_variables_flex_absolute_and_decode_png() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let page = fixture(
            &root,
            "Assets/UI/Screen.uxml",
            r##"<?xml version="1.0"?>
<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <Style src="../Theme/Base.uss"/>
    <ui:Style src="project://database/Assets/Theme/Accent%20Theme.uss?fileID=1&amp;type=3#Accent"/>
    <ui:VisualElement name="panel" class="panel" style="width: 400px; height: 200px">
        <ui:Button text="Ready &amp; set" name="left" class="item"/>
        <ui:Label name="right" text="Right" class="item" style="color: rgb(1, 2, 3)"/>
        <ui:Label name="hidden" style="display: none" />
        <ui:Label name="badge" class="badge" />
    </ui:VisualElement>
</ui:UXML>"##,
        );
        fixture(
            &root,
            "Assets/Theme/Base.uss",
            r##"
            @import url("Nested/Typography.uss");
            .panel { --primary: #336699; flex-direction: row; }
            .item { flex-grow: 1; height: 80px; color: red; }
            .panel > .item { color: var(--missing, var(--primary, transparent)); }
            .item:hover { color: yellow; }
            .badge { position: absolute; right: 8px; bottom: 10px; width: 40px; height: 20px; }
        "##,
        );
        fixture(
            &root,
            "Assets/Theme/Nested/Typography.uss",
            ".panel { font-size: 19px; }",
        );
        fixture(
            &root,
            "Assets/Theme/Accent Theme.uss",
            ".item { color: magenta; background-image: url('Pixel.png'); }",
        );
        let png = root.join("Assets/Theme/Pixel.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 200, 70, 255]))
            .save(&png)
            .unwrap();
        let loaded = load(&root, &root, &page, None, None).unwrap();
        assert!(loaded.doc.warnings.is_empty(), "{:?}", loaded.doc.warnings);
        assert_eq!(loaded.doc.sheets, 3);
        assert_eq!(loaded.pixels["Assets/Theme/Pixel.png"].size, [1, 1]);
        let page = &loaded.doc.root;
        let left = find(page, "left").unwrap();
        assert_eq!(left.raw.attr("text"), "Ready & set");
        assert_eq!(left.prop("color"), "#336699");
        assert_eq!(left.prop("font-size"), "19px");
        assert_eq!(find(page, "right").unwrap().prop("color"), "rgb(1, 2, 3)");
        let tree = fit(page, vec2(800., 600.));
        let left = located(&tree, "left").unwrap().rect;
        let right = located(&tree, "right").unwrap().rect;
        let badge = located(&tree, "badge").unwrap().rect;
        assert_eq!(left.width() + right.width(), 400.);
        assert_eq!(left.right(), right.left());
        assert_eq!(left.height(), 80.);
        assert_eq!(badge.right(), 392.);
        assert_eq!(badge.bottom(), 190.);
        assert!(located(&tree, "hidden").is_none());
        let refs = direct_dependencies(&root, "Assets/UI/Screen.uxml");
        assert_eq!(
            refs,
            ["Assets/Theme/Accent Theme.uss", "Assets/Theme/Base.uss"]
        );
    }

    #[test]
    fn templates_are_scoped_and_missing_or_unsafe_links_do_not_escape() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        let page = fixture(
            &root,
            "Assets/Screen.uxml",
            r#"<ui:UXML xmlns:ui="UnityEngine.UIElements">
            <ui:Style src="../Outside.uss"/>
            <ui:Style src="https://example.invalid/theme.uss"/>
            <ui:Style src="missing.uss"/>
            <ui:Template name="Card" src="Nested/Card.uxml"/>
            <ui:VisualElement><ui:Instance template="Card" name="instance"/>
                <ui:Label name="outside" class="title" text="Outside"/>
            </ui:VisualElement>
        </ui:UXML>"#,
        );
        fixture(&root, "Outside.uss", ".title {color: yellow;}");
        fixture(
            &root,
            "Assets/Nested/Card.uxml",
            r#"<ui:UXML xmlns:ui="UnityEngine.UIElements">
            <Style src="Card.uss"/>
            <Template name="Self" src="Card.uxml"/>
            <ui:Label name="inside" class="title"/>
            <ui:Instance template="Self"/>
        </ui:UXML>"#,
        );
        fixture(&root, "Assets/Nested/Card.uss", ".title {color: red;}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(root.join("Outside.uss"), root.join("Assets/missing.uss")).unwrap();
        }
        let doc = document::load(&root, &root, &page).unwrap();
        assert_eq!(find(&doc.root, "inside").unwrap().prop("color"), "red");
        assert_eq!(find(&doc.root, "outside").unwrap().prop("color"), "");
        assert_eq!(find(&doc.root, "instance").unwrap().raw.kind, "Instance");
        assert_eq!(doc.warnings.len(), 4, "{:?}", doc.warnings);
        fs::write(
            &page,
            "<!DOCTYPE UXML [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><UXML/>",
        )
        .unwrap();
        assert!(
            document::load(&root, &root, &page)
                .unwrap_err()
                .contains("DTD")
        );
        fs::write(&page, "<UXML><Label></UXML>").unwrap();
        assert!(document::load(&root, &root, &page).is_err());
    }

    #[test]
    fn direct_uss_sample_and_bundle_copy_export_include_relative_dependencies() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("game");
        let uss = fixture(
            &root,
            "Assets/Theme/base.uss",
            ".accent { color: white; background-color: #134; }",
        );
        let _page = fixture(
            &root,
            "Assets/View/screen.uxml",
            "<UXML><Style src='../Theme/base.uss'/><Label text='Test'/></UXML>",
        );
        let sample = document::load(&root, &root, &uss).unwrap();
        assert!(sample.is_uss);
        assert_eq!(
            document::stylesheet_rules(&sample.source, "Assets/Theme/base.uss").len(),
            1
        );
        let path = temp.path().join("test.media-studio");
        let bundle =
            crate::transfer::export_bundle(&root, &path, &["Assets/View/screen.uxml".into()])
                .unwrap();
        assert!(bundle.unresolved.is_empty(), "{:?}", bundle.unresolved);
        assert!(path.join("Assets/Theme/base.uss").is_file());
    }

    /// Opt-in real workspace verification; no game source files in the Asset Studio repository.
    #[test]
    fn project_i_uxml_preview_when_fixture_is_available() {
        let Some(root) = std::env::var_os("ASSET_STUDIO_PROJECT_I_FIXTURE").map(PathBuf::from)
        else {
            return;
        };
        let load_ui = |path: &str| document::load(&root, &root, &root.join(path)).unwrap();
        let settings = load_ui("Assets/UI/Settings/SettingsPanel.uxml");
        assert_eq!(settings.sheets, 3);
        let volume = find(&settings.root, "volumeSlider").unwrap();
        assert_eq!(volume.raw.attr("value"), "80");
        assert_eq!(volume.raw.attr("high-value"), "100");
        let menu = load_ui("Assets/UI/Menu/MainMenu.uxml");
        assert_eq!(
            find(&menu.root, "gameTitle").unwrap().prop("font-size"),
            "92px"
        );
        assert!(find(&menu.root, "settingsPanel").is_some());
        assert!(find(&menu.root, "customizePanel").is_some());
        assert!(find(&menu.root, "volumeSlider").is_some());
        assert!(menu.sheets >= 7);
        assert!(menu.warnings.is_empty(), "{:?}", menu.warnings);
    }

    #[test]
    fn hud_skin_switch_decodes_only_selected_variant_and_keeps_draft_classes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let page = fixture(
            &root,
            "Assets/HUD.uxml",
            r#"
            <UXML><Style src="HUD.uss"/>
              <VisualElement class="hud-root fixed" name="hudRoot">
                <Label name="stageInfo" text="Title" class="story-panel--stage"/>
              </VisualElement>
            </UXML>"#,
        );
        let unrelated = fixture(
            &root,
            "Assets/Regular.uxml",
            r#"<UXML><Style src="HUD.uss"/><Label name="unrelated"/></UXML>"#,
        );
        fixture(
            &root,
            "Assets/HUD.uss",
            r##"
            .hud-root { --ink: white; }
            .story-panel--stage { background-image: url("Office.png"); color: var(--ink); }
            .hud-root.hud-root--sewer { --ink: #1a6219; }
            .hud-root.hud-root--pack { --ink: #624619; }
            .hud-root--pack .story-panel--stage { background-image: url("Pack.png"); }
            .hud-root--sewer .story-panel--stage { background-image: url("Sewer.png"); }
        "##,
        );
        for (name, color) in [
            ("Office", [255, 0, 0, 255]),
            ("Sewer", [0, 255, 0, 255]),
            ("Pack", [0, 0, 255, 255]),
        ] {
            image::RgbaImage::from_pixel(4, 4, image::Rgba(color))
                .save(root.join(format!("Assets/{name}.png")))
                .unwrap();
        }
        let base = load(&root, &root, &page, None, None).unwrap();
        assert_eq!(base.doc.skins.as_ref().unwrap().variants, ["sewer", "pack"]);
        assert_eq!(
            base.pixels.keys().collect::<Vec<_>>(),
            ["Assets/Office.png"]
        );
        assert!(base.edited.is_none());
        let id = find(&base.doc.root, "hudRoot").unwrap().id;
        let stage = find(&base.doc.root, "stageInfo").unwrap().id;
        let mut draft = Edits::new();
        draft
            .entry(id)
            .or_default()
            .attrs
            .insert("class".into(), "hud-root fixed authored-extra".into());
        draft
            .entry(stage)
            .or_default()
            .attrs
            .insert("text".into(), "New HUD title".into());

        let sewer = load(&root, &root, &page, Some("sewer"), Some(&draft)).unwrap();
        assert_eq!(
            sewer.pixels.keys().collect::<Vec<_>>(),
            ["Assets/Sewer.png"]
        );
        let tree = sewer.edited.unwrap();
        assert_eq!(find(&tree, "stageInfo").unwrap().prop("color"), "#1a6219");
        assert_eq!(
            find(&tree, "stageInfo").unwrap().raw.attr("text"),
            "New HUD title"
        );
        assert_eq!(
            find(&tree, "hudRoot").unwrap().raw.attr("class"),
            "hud-root fixed authored-extra"
        );

        let pack = load(&root, &root, &page, Some("pack"), Some(&draft)).unwrap();
        assert_eq!(pack.pixels.keys().collect::<Vec<_>>(), ["Assets/Pack.png"]);
        assert_eq!(
            find(&pack.edited.unwrap(), "stageInfo")
                .unwrap()
                .prop("color"),
            "#624619"
        );

        let restored = load(&root, &root, &page, None, Some(&draft)).unwrap();
        assert_eq!(
            restored.pixels.keys().collect::<Vec<_>>(),
            ["Assets/Office.png"]
        );
        let tree = restored.edited.unwrap();
        assert_eq!(find(&tree, "stageInfo").unwrap().prop("color"), "white");
        assert_eq!(
            find(&tree, "stageInfo").unwrap().raw.attr("text"),
            "New HUD title"
        );
        assert!(
            document::load(&root, &root, &unrelated)
                .unwrap()
                .skins
                .is_none()
        );
        assert!(
            load(&root, &root, &page, Some("unknown"), None)
                .unwrap()
                .edited
                .is_none()
        );
        assert!(fs::read_to_string(page).unwrap().contains("text=\"Title\""));
    }

    #[test]
    fn project_i_hud_skin_classes_and_assets_when_fixture_is_available() {
        let Some(root) = std::env::var_os("ASSET_STUDIO_PROJECT_I_HUD_FIXTURE").map(PathBuf::from)
        else {
            return;
        };
        let path = root.join("Assets/UI/Stage/StageHud.uxml");
        let doc = document::load(&root, &root, &path).unwrap();
        assert_eq!(
            doc.skins.as_ref().unwrap().variants,
            [
                "sewer", "build", "subway", "window", "server", "frame", "pack"
            ]
        );
        let themes = [
            (None, "Office", Some("rgb(25, 31, 40)")),
            (Some("sewer"), "Sewer", Some("rgb(20, 28, 23)")),
            (Some("build"), "Build", Some("rgb(24, 25, 39)")),
            (Some("subway"), "Subway", None),
            (Some("window"), "Window", None),
            (Some("server"), "Server", None),
            (Some("frame"), "Frame", None),
            (Some("pack"), "Pack", Some("rgb(34, 26, 21)")),
        ];
        for (class, image, badge_color) in themes {
            let tree = doc.edited(&Edits::new(), class);
            let stage = find(&tree, "stageInfo").unwrap();
            assert_eq!(
                document::image_ref(&stage.style, "background-image").unwrap(),
                format!("Assets/UI/Common/StoryPanels/{image}.png")
            );
            if let Some(expected) = badge_color {
                let badge = find(&tree, "keyShowControls").unwrap();
                assert_eq!(badge.prop("background-color"), expected, "{image}");
            }
            assert_eq!(
                stage.prop("-unity-slice-left"),
                if image == "Pack" { "48" } else { "24" }
            );
            if image == "Pack" {
                assert_eq!(stage.prop("-unity-slice-scale"), "0.5px");
            }
        }
        let menu =
            document::load(&root, &root, &root.join("Assets/UI/Menu/MainMenu.uxml")).unwrap();
        assert!(menu.skins.is_none());
    }
}
