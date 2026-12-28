use super::{
    Drawing, Theme,
    document::{self, Raw, RenderNode, Style},
    filter::ImageTexture,
    layout::{Placed, num},
};
use crate::{design, files};
use eframe::egui::{self, CornerRadius, Rect, RichText, Stroke, StrokeKind, pos2, vec2};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const SEARCH_MAX_ASSETS_PER_ROOT: usize = 30_000;
const SEARCH_MAX_DOCS: usize = 512;
const SEARCH_MAX_DEPENDENCIES: usize = 128;
const SEARCH_FILE_LIMIT: u64 = 256 * 1024;
const SEARCH_TOTAL_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct State {
    query: String,
    selected: usize,
}

pub(super) struct Inspection {
    rules: Vec<(String, Style)>,
    contexts: Vec<String>,
    context_limited: bool,
    common_vars: Style,
}

impl Inspection {
    pub(super) fn image_references(&self) -> BTreeSet<String> {
        self.rules
            .iter()
            .filter(|(_, style)| style.contains_key("background-image"))
            .filter_map(|(selector, style)| {
                let (sample, _) = single_sample(selector, style, &self.common_vars);
                document::image_ref(&sample.style, "background-image")
            })
            .collect()
    }
}

/// Reverse dependency discovery for browsing only. Do not open external URLs or
/// mutate Unity assets. Prefer the workspace's staged edit over its source file.
fn linked_documents(root: &Path, source_root: &Path, needle: &str) -> (Vec<String>, bool) {
    use walkdir::WalkDir;
    let mut docs = BTreeSet::new();
    let mut limited = false;
    for base in [Some(root), (source_root != root).then_some(source_root)]
        .into_iter()
        .flatten()
    {
        let Ok(assets) = files::inside(base, "Assets") else {
            continue;
        };
        let mut walked = 0;
        for entry in WalkDir::new(&assets)
            .follow_links(false)
            .max_depth(64)
            .into_iter()
            .filter_entry(|entry| {
                entry.depth() == 0
                    || !entry.file_type().is_symlink()
                        && !entry.file_name().to_string_lossy().starts_with('.')
            })
        {
            walked += 1;
            if walked > SEARCH_MAX_ASSETS_PER_ROOT || docs.len() >= SEARCH_MAX_DOCS {
                limited = true;
                break;
            }
            if let Ok(entry) = entry {
                if entry.file_type().is_file()
                    && files::extension(entry.path()) == "uxml"
                    && let Ok(rel) = entry.path().strip_prefix(assets.parent().unwrap_or(base))
                {
                    let rel = files::slash(rel);
                    if files::relative(&rel).is_ok() {
                        docs.insert(rel);
                    }
                }
            }
        }
    }
    // Prioritize nearby assets if an enormous workspace hits the parse budget.
    let folder = needle.rsplit_once('/').map_or("", |pair| pair.0);
    let mut docs = docs.into_iter().collect::<Vec<_>>();
    docs.sort_by_cached_key(|path| {
        let distance = path
            .split('/')
            .zip(folder.split('/'))
            .take_while(|(a, b)| a == b)
            .count();
        (std::cmp::Reverse(distance), path.clone())
    });
    let mut pending = docs.iter().rev().cloned().collect::<Vec<_>>();
    let mut scheduled = docs.iter().cloned().collect::<BTreeSet<_>>();
    let mut reverse: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut total = 0;
    while let Some(path) = pending.pop() {
        if path == needle {
            continue;
        }
        let Some(physical) = document::locate(root, source_root, &path) else {
            continue;
        };
        if physical
            .metadata()
            .ok()
            .is_some_and(|m| m.len() > SEARCH_FILE_LIMIT)
        {
            limited = true;
            continue;
        }
        let Ok(text) = files::read_text(&physical, SEARCH_FILE_LIMIT) else {
            continue;
        };
        total += text.len();
        if total > SEARCH_TOTAL_LIMIT {
            limited = true;
            break;
        }
        for dependency in document::styles_and_templates(&text, &path) {
            reverse
                .entry(dependency.clone())
                .or_default()
                .push(path.clone());
            if dependency == needle || scheduled.contains(&dependency) {
                continue;
            }
            if scheduled.len() >= docs.len() + SEARCH_MAX_DEPENDENCIES {
                limited = true;
                continue;
            }
            scheduled.insert(dependency.clone());
            pending.push(dependency);
        }
    }
    // Traverse the reverse graph without repeating nodes.
    let mut visited = BTreeSet::new();
    let mut parents = vec![needle.to_owned()];
    while let Some(path) = parents.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }
        if let Some(found) = reverse.remove(&path) {
            parents.extend(found);
        }
    }
    docs.retain(|candidate| visited.contains(candidate));
    (docs, limited)
}

pub(super) fn inspect(root: &Path, source_root: &Path, path: &Path, source: &str) -> Inspection {
    let relative = path
        .strip_prefix(root)
        .or_else(|_| path.strip_prefix(source_root))
        .ok()
        .map(files::slash);
    let (rules, contexts, context_limited) = if let Some(rel) = relative {
        let rules = document::stylesheet_rules(source, &rel);
        let (contexts, limited) = linked_documents(root, source_root, &rel);
        (rules, contexts, limited)
    } else {
        (Vec::new(), Vec::new(), false)
    };
    // A unique custom-property value is a useful swatch hint. If a value
    // changes by ancestor or state, leave it unanswered outside a real UXML.
    let mut variants = BTreeMap::new();
    for (_, values) in &rules {
        for (key, value) in values.iter().filter(|(key, _)| key.starts_with("--")) {
            variants
                .entry(key.clone())
                .and_modify(|prior: &mut Option<document::Value>| {
                    if prior.as_ref().is_some_and(|p| p.value != value.value) {
                        *prior = None;
                    }
                })
                .or_insert_with(|| Some(value.clone()));
        }
    }
    let common_vars = variants
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
        .collect();
    Inspection {
        rules,
        contexts,
        context_limited,
        common_vars,
    }
}

fn size(value: &str, basis: f32) -> Option<f32> {
    value
        .strip_suffix('%')
        .and_then(num)
        .map(|percent| basis * percent / 100.)
        .or_else(|| num(value))
}

fn single_sample(selector: &str, style: &Style, common_vars: &Style) -> (RenderNode, egui::Vec2) {
    // Paint a single rule, independent of sibling or ancestor geometry.
    // Its positioning/flex is intentionally left for the linked UXML preview.
    let selector_tail = selector.split([',', ':']).next().unwrap_or(selector);
    let kind = selector_tail
        .split_whitespace()
        .last()
        .unwrap_or("")
        .split(['.', '#'])
        .next()
        .unwrap_or("");
    let kind = match kind {
        "Button" | "TextField" | "DropdownField" | "FloatField" | "IntegerField" => kind,
        _ => "Label",
    };
    let mut values = common_vars.clone();
    values.extend(style.clone());
    let mut style = document::stylesheet_sample_style(&values);
    for key in [
        "position",
        "top",
        "right",
        "bottom",
        "left",
        "translate",
        "rotate",
        "scale",
    ] {
        style.remove(key);
    }
    let text = if selector.contains("key-cap") || selector.contains("keycap") {
        "K"
    } else if selector.contains("chord-timer") {
        "3"
    } else if kind == "Label" {
        "Aa"
    } else {
        "Sample"
    };
    let axis = |n: &str, basis: f32, fallback: f32| {
        let range = |key: String| style.get(&key).and_then(|v| size(&v.value, basis));
        let low = range(format!("min-{n}")).unwrap_or(12.).clamp(12., 4096.);
        let high = range(format!("max-{n}")).unwrap_or(4096.).clamp(low, 4096.);
        range(n.to_owned()).unwrap_or(fallback).clamp(low, high)
    };
    let dimensions = vec2(axis("width", 300., 180.), axis("height", 110., 54.));
    if !style.contains_key("-unity-text-align") {
        style.insert(
            "-unity-text-align".into(),
            document::Value {
                value: "middle-center".into(),
                owner: String::new(),
            },
        );
    }
    (
        RenderNode {
            id: Default::default(),
            raw: Raw {
                kind: kind.into(),
                attrs: BTreeMap::from([("text".into(), text.into())]),
                children: Vec::new(),
            },
            style,
            children: Vec::new(),
        },
        dimensions,
    )
}

fn paint_sample(
    ui: &mut egui::Ui,
    selector: &str,
    style: &Style,
    vars: &Style,
    dark: bool,
    images: &BTreeMap<String, ImageTexture>,
) {
    let (node, dimensions) = single_sample(selector, style, vars);
    let (panel, _) = ui.allocate_exact_size(
        vec2(ui.available_width().max(28.), 132.),
        egui::Sense::hover(),
    );
    let painter = ui.painter().with_clip_rect(panel);
    let theme = Theme::new(dark);
    painter.rect_filled(panel, CornerRadius::same(6), theme.canvas);
    if node.prop("display") == "none" || node.prop("visibility") == "hidden" {
        painter.text(
            panel.center(),
            egui::Align2::CENTER_CENTER,
            "숨김",
            egui::TextStyle::Body.resolve(ui.style()),
            theme.text,
        );
        return;
    }
    let interior = panel.shrink(12.);
    let zoom = 1_f32
        .min(interior.width() / dimensions.x)
        .min(interior.height() / dimensions.y)
        .max(0.01);
    let canvas = Rect::from_center_size(interior.center(), dimensions * zoom);
    let placed = Placed {
        node: &node,
        rect: Rect::from_min_size(pos2(0., 0.), dimensions),
        children: Vec::new(),
    };
    Drawing {
        canvas,
        zoom,
        theme,
        images,
    }
    .node(painter.clone(), &placed, 1.);
    // A quiet boundary identifies a style with only transparent layout properties.
    if node.prop("background-color").is_empty()
        && node.prop("border-width").is_empty()
        && node.raw.kind == "Label"
    {
        painter.rect_stroke(
            canvas,
            CornerRadius::same(3),
            Stroke::new(0.5_f32, theme.border),
            StrokeKind::Inside,
        );
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    inspection: &Inspection,
    state: &mut State,
    dark: bool,
    images: &BTreeMap<String, ImageTexture>,
) -> Option<String> {
    let mut linked = None;
    ui.horizontal(|ui| {
        if inspection.contexts.is_empty() {
            ui.label(if inspection.context_limited {
                "검색 범위 안에 연결된 UXML 없음"
            } else {
                "연결된 UXML 없음"
            });
        } else {
            egui::ComboBox::from_id_salt("uss-context")
                .selected_text(format!("연결된 UXML {}개", inspection.contexts.len()))
                .width(168.)
                .show_ui(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("uss-context-scroll")
                        .max_height(210.)
                        .show(ui, |ui| {
                            for path in &inspection.contexts {
                                let caption = path.strip_prefix("Assets/").unwrap_or(path);
                                if ui.selectable_label(false, caption).clicked() {
                                    linked = Some(path.clone());
                                    ui.close();
                                }
                            }
                        });
                });
        }
        if inspection.context_limited && !inspection.contexts.is_empty() {
            ui.small("검색 범위 제한됨");
        }
    });
    ui.add_space(4.);
    ui.add(
        egui::TextEdit::singleline(&mut state.query)
            .hint_text("선택자 검색")
            .char_limit(128)
            .desired_width(210.),
    );
    let query = state.query.trim().to_lowercase();
    let matches = inspection
        .rules
        .iter()
        .enumerate()
        .filter(|(_, (selector, _))| query.is_empty() || selector.to_lowercase().contains(&query))
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    if matches.is_empty() {
        ui.label(if query.is_empty() {
            "표시할 USS 규칙 없음"
        } else {
            "검색 결과 없음"
        });
        return linked;
    }
    if !matches.contains(&state.selected) {
        state.selected = matches[0];
    }

    let row_height = 22.;
    egui::ScrollArea::vertical()
        .id_salt(("uss-rules", &query))
        .max_height(136.)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, matches.len(), |ui, range| {
            for row in range {
                let i = matches[row];
                let selector = &inspection.rules[i].0;
                let label = egui::Button::selectable(
                    i == state.selected,
                    RichText::new(selector).monospace(),
                )
                .truncate();
                if ui
                    .add_sized([ui.available_width(), row_height], label)
                    .on_hover_text(selector)
                    .clicked()
                {
                    state.selected = i;
                }
            }
        });
    ui.separator();
    let (selector, style) = &inspection.rules[state.selected];
    paint_sample(ui, selector, style, &inspection.common_vars, dark, images);
    ui.add_space(3.);
    ui.small(
        RichText::new("단일 규칙 샘플 · 배치와 상속은 연결된 UXML에서 보기")
            .color(design::Palette::ui(ui).secondary),
    );
    egui::ScrollArea::vertical()
        .id_salt(("uss-declarations", state.selected))
        .max_height(190.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (name, value) in style {
                let row = format!("{name}: {};", value.value);
                ui.add(
                    egui::Label::new(RichText::new(row).monospace())
                        .selectable(true)
                        .wrap(),
                );
            }
        });
    linked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolates_hud_keys_from_absolute_layout_and_keeps_raw_declarations() {
        let raw = ".key-cap {position:absolute; left:93%; width:40px; height:26px; color:#ffc123;} .chord-timer {position:absolute; top:70%; width:100%; height:22px; color:var(--ink, orange);}";
        let rules = document::stylesheet_rules(raw, "Assets/Hud.uss");
        assert_eq!(rules.len(), 2);
        let (key, sz) = single_sample(&rules[0].0, &rules[0].1, &Style::new());
        assert_eq!(sz, vec2(40., 26.));
        assert_eq!(key.prop("left"), "");
        assert_eq!(key.raw.attr("text"), "K");
        assert_eq!(rules[0].1["left"].value, "93%");
        let (timer, sz) = single_sample(&rules[1].0, &rules[1].1, &Style::new());
        assert_eq!(sz, vec2(300., 22.));
        assert_eq!(timer.raw.attr("text"), "3");
        assert_eq!(timer.prop("color"), "orange");
    }

    #[test]
    fn optional_project_alpha_hud_guide_smoke() {
        let Some(project) = std::env::var_os("ASSET_STUDIO_QA_ALPHA") else {
            return;
        };
        let root = Path::new(&project);
        let path = root.join("Assets/UI/Game/Styles/HudControlGuide.uss");
        let raw = files::read_text(&path, SEARCH_FILE_LIMIT).unwrap();
        let inspection = inspect(root, root, &path, &raw);
        for name in ["Giraffe", "Kangaroo", "Skunk", "Spectate"] {
            assert!(
                inspection
                    .contexts
                    .contains(&format!("Assets/UI/Game/Guides/{name}Guide.uxml"))
            );
        }
        let sample = |selector: &str| {
            let (name, declarations) = inspection
                .rules
                .iter()
                .find(|(name, _)| name == selector)
                .unwrap();
            single_sample(name, declarations, &inspection.common_vars)
        };
        let (cap, _) = sample(".key-cap--pressed");
        assert_eq!(cap.prop("background-color"), "rgba(255, 199, 64, 0.95)");
        let (fill, sz) = sample(".chord-timer__fill");
        assert_eq!(fill.prop("background-color"), "rgba(150, 195, 255, 0.95)");
        assert_eq!(sz, vec2(300., 110.));
    }

    #[test]
    fn finds_direct_import_and_template_contexts_without_external_references() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let write = |root: &Path, name: &str, text: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(source.path(), "Assets/Shared.uss", ".x {color: blue;}");
        write(source.path(), "Assets/Old.uss", ".unused {color: black;}");
        write(source.path(), "Assets/Loading.uss", "@import 'Old.uss';");
        write(
            root.path(),
            "Assets/Loading.uss",
            "@import url('project://database/Assets/Shared.uss?guid=00000000000000000000000000000000');",
        );
        write(
            source.path(),
            "Assets/View.uxml",
            "<ui:UXML xmlns:ui='UnityEngine.UIElements'><ui:VisualElement><ui:Style src='Loading.uss'/></ui:VisualElement></ui:UXML>",
        );
        write(
            root.path(),
            "Assets/Top.uxml",
            "<UXML><Template name='View' src='View.uxml'/><Instance template='View'/></UXML>",
        );
        write(
            root.path(),
            "Assets/Remote.uxml",
            "<UXML><Style src='https://bad.example/Assets/Shared.uss'/></UXML>",
        );
        write(
            root.path(),
            "Assets/Unused.uxml",
            "<UXML><Template name='NeverInserted' src='View.uxml'/></UXML>",
        );
        let inspection = inspect(
            root.path(),
            source.path(),
            &source.path().join("Assets/Shared.uss"),
            ".x {color: blue;}",
        );
        assert_eq!(inspection.contexts, ["Assets/Top.uxml", "Assets/View.uxml"]);
        let sample_images = inspect(
            root.path(),
            source.path(),
            &source.path().join("Assets/Shared.uss"),
            ".x { --pic: url(Glyph.png); background-image: var(--pic); }",
        );
        assert_eq!(
            sample_images.image_references(),
            BTreeSet::from(["Assets/Glyph.png".into()])
        );
    }
}
