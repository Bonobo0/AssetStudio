use super::document::{Document, Edits, ElementId, RenderNode, Visibility};
use crate::design;
use eframe::egui::{self, Align, Layout, RichText, TextEdit};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const MAX_DRAFTS: usize = 16;
const MAX_EDITED_NODES: usize = 120;

#[derive(Default)]
pub(super) struct Editor {
    drafts: BTreeMap<PathBuf, Draft>,
    clock: u64,
}

#[derive(Default)]
struct Draft {
    edits: Edits,
    selection: Option<ElementId>,
    last_used: u64,
}

enum Change {
    Attribute(ElementId, &'static str, String),
    Visibility(ElementId, Visibility),
    Reset(ElementId),
    ResetAll,
}

impl Editor {
    fn activate(&mut self, path: &Path) -> &mut Draft {
        self.clock += 1;
        if !self.drafts.contains_key(path) && self.drafts.len() >= MAX_DRAFTS {
            if let Some(oldest) = self
                .drafts
                .iter()
                .min_by_key(|(_, d)| d.last_used)
                .map(|(p, _)| p.clone())
            {
                self.drafts.remove(&oldest);
            }
        }
        let draft = self.drafts.entry(path.to_owned()).or_default();
        draft.last_used = self.clock;
        draft
    }

    pub(super) fn edits(&self, path: &Path) -> Option<&Edits> {
        self.drafts
            .get(path)
            .map(|draft| &draft.edits)
            .filter(|edits| !edits.is_empty())
    }

    pub(super) fn preview(
        &self,
        path: &Path,
        doc: &Document,
        skin: Option<&str>,
    ) -> Option<RenderNode> {
        match (self.edits(path), skin) {
            (Some(edits), skin) => Some(doc.edited(edits, skin)),
            (None, Some(skin)) => Some(doc.edited(&Edits::new(), Some(skin))),
            (None, None) => None,
        }
    }

    pub(super) fn selected(&self, path: &Path) -> Option<ElementId> {
        self.drafts.get(path).and_then(|d| d.selection)
    }

    pub(super) fn pick(&mut self, path: &Path, key: ElementId) {
        self.activate(path).selection = Some(key);
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        path: &Path,
        doc: &Document,
        effective: &RenderNode,
    ) -> bool {
        let draft = self.activate(path);
        if draft
            .selection
            .is_none_or(|id| effective.find(id).is_none())
        {
            draft.selection = Some(effective.children.first().unwrap_or(effective).id);
        }
        let mut changes = Vec::new();
        ui.push_id(path, |ui| {
            ui.horizontal_top(|ui| {
                let left = (ui.available_width() * 0.39).clamp(133., 255.);
                ui.allocate_ui_with_layout(
                    egui::vec2(left, 0.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(left);
                        design::section_header(ui, "요소");
                        hierarchy(ui, effective, &mut draft.selection, &mut changes);
                    },
                );
                ui.separator();
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    let selection = draft.selection.unwrap_or(effective.id);
                    let node = effective.find(selection).unwrap_or(effective);
                    inspect(ui, node, draft, &mut changes);
                });
            });
        });
        let mut changed = false;
        for change in changes {
            changed |= draft.apply(doc, change);
        }
        if draft.edits.len() >= MAX_EDITED_NODES {
            ui.weak(format!("요소 편집 한도 {MAX_EDITED_NODES}개"));
        }
        changed
    }
}

impl Draft {
    fn apply(&mut self, doc: &Document, change: Change) -> bool {
        let key = match &change {
            Change::Attribute(key, ..) | Change::Visibility(key, _) | Change::Reset(key) => *key,
            Change::ResetAll => {
                let changed = !self.edits.is_empty();
                self.edits.clear();
                return changed;
            }
        };
        let Some(original) = doc.root.find(key) else {
            return false;
        };
        if matches!(change, Change::Reset(_)) {
            return self.edits.remove(&key).is_some();
        }
        if self.edits.len() >= MAX_EDITED_NODES && !self.edits.contains_key(&key) {
            return false;
        }
        let edit = self.edits.entry(key).or_default();
        match change {
            Change::Attribute(_, field, value) if original.raw.attr(field) == value => {
                edit.attrs.remove(field);
            }
            Change::Attribute(_, field, value) => {
                edit.attrs.insert(field.into(), value);
            }
            Change::Visibility(_, visibility) => edit.visibility = visibility,
            Change::Reset(_) | Change::ResetAll => unreachable!(),
        }
        if edit.attrs.is_empty() && edit.visibility == Visibility::Inherit {
            self.edits.remove(&key);
        }
        true
    }
}

struct Row<'a> {
    node: &'a RenderNode,
    depth: usize,
    parent_hidden: bool,
}

fn hierarchy(
    ui: &mut egui::Ui,
    root: &RenderNode,
    selected: &mut Option<ElementId>,
    changes: &mut Vec<Change>,
) {
    fn add<'a>(node: &'a RenderNode, depth: usize, hidden: bool, out: &mut Vec<Row<'a>>) {
        out.push(Row {
            node,
            depth,
            parent_hidden: hidden,
        });
        for child in &node.children {
            add(child, depth + 1, hidden || node.hidden(), out);
        }
    }
    let mut rows = Vec::new();
    add(root, 0, false, &mut rows);
    let width = ui.available_width();
    egui::ScrollArea::vertical()
        .id_salt("uxml-elements")
        .max_height(235.)
        .min_scrolled_height(130.)
        .auto_shrink([false, true])
        .show_rows(ui, 22., rows.len(), |ui, range| {
            for row in &rows[range] {
                let node = row.node;
                ui.push_id(node.id, |ui| {
                    ui.horizontal(|ui| {
                        let mut shown = !node.hidden();
                        let check =
                            ui.checkbox(&mut shown, "")
                                .on_hover_text(if row.parent_hidden {
                                    "상위 요소가 숨겨져 있습니다"
                                } else {
                                    "요소 표시"
                                });
                        if check.changed() {
                            *selected = Some(node.id);
                            changes.push(Change::Visibility(
                                node.id,
                                if shown {
                                    Visibility::Show
                                } else {
                                    Visibility::Hide
                                },
                            ));
                        }
                        let indent = (row.depth.min(6) * 7) as f32;
                        ui.add_space(indent);
                        let name = node.raw.attr("name");
                        let label = if name.is_empty() {
                            node.raw.kind.as_str()
                        } else {
                            name
                        };
                        let label = if row.parent_hidden || node.hidden() {
                            RichText::new(label).weak()
                        } else {
                            RichText::new(label)
                        };
                        let chosen = *selected == Some(node.id);
                        let button = egui::Button::selectable(chosen, label)
                            .truncate()
                            .min_size(egui::vec2((width - indent - 39.).max(36.), 22.));
                        if ui.add(button).on_hover_text(&node.raw.kind).clicked() {
                            *selected = Some(node.id);
                        }
                    });
                });
            }
        });
}

fn inspect(ui: &mut egui::Ui, node: &RenderNode, draft: &Draft, changes: &mut Vec<Change>) {
    let id = node.id;
    ui.horizontal_wrapped(|ui| {
        design::section_header(ui, &node.raw.kind);
        if draft.edits.contains_key(&id) && ui.small_button("이 요소 초기화").clicked() {
            changes.push(Change::Reset(id));
        }
        if !draft.edits.is_empty() && ui.small_button("전체 초기화").clicked() {
            changes.push(Change::ResetAll);
        }
    });
    let mut visibility = draft
        .edits
        .get(&id)
        .map(|d| d.visibility)
        .unwrap_or_default();
    let original = visibility;
    ui.horizontal(|ui| {
        ui.label("표시");
        ui.selectable_value(&mut visibility, Visibility::Inherit, "원본");
        ui.selectable_value(&mut visibility, Visibility::Show, "표시");
        ui.selectable_value(&mut visibility, Visibility::Hide, "숨김");
    });
    if visibility != original {
        changes.push(Change::Visibility(id, visibility));
    }
    ui.push_id(id, |ui| {
        field(ui, node, "name", "이름", 256, changes);
        field(ui, node, "class", "클래스", 384, changes);
        let name = &*node.raw.kind;
        if node.raw.attrs.contains_key("text") || matches!(name, "Label" | "Button" | "TextElement")
        {
            field(ui, node, "text", "텍스트", 2048, changes);
        }
        if node.raw.attrs.contains_key("label")
            || matches!(
                name,
                "Toggle"
                    | "TextField"
                    | "Slider"
                    | "SliderInt"
                    | "DropdownField"
                    | "IntegerField"
                    | "FloatField"
            )
        {
            field(ui, node, "label", "레이블", 1024, changes);
        }
        if name == "Toggle" {
            let mut checked = matches!(node.raw.attr("value"), "true" | "True" | "1");
            if ui.checkbox(&mut checked, "값").changed() {
                changes.push(Change::Attribute(id, "value", checked.to_string()));
            }
        } else if node.raw.attrs.contains_key("value")
            || matches!(
                name,
                "TextField"
                    | "Slider"
                    | "SliderInt"
                    | "ProgressBar"
                    | "DropdownField"
                    | "IntegerField"
                    | "FloatField"
            )
        {
            field(ui, node, "value", "값", 1024, changes);
        }
        ui.add_space(4.);
        ui.weak("인라인 USS");
        let mut style = node.raw.attr("style").to_owned();
        if ui
            .add(
                TextEdit::multiline(&mut style)
                    .id_salt("inline-uss")
                    .font(egui::TextStyle::Monospace)
                    .char_limit(4096)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text("width: 160px; color: #fff;"),
            )
            .changed()
        {
            changes.push(Change::Attribute(id, "style", style));
        }
        ui.weak("임시 편집 · 원본 파일 유지");
    });
}

fn field(
    ui: &mut egui::Ui,
    node: &RenderNode,
    key: &'static str,
    label: &str,
    limit: usize,
    changes: &mut Vec<Change>,
) {
    let mut value = node.raw.attr(key).to_owned();
    ui.horizontal(|ui| {
        ui.add_sized([47., 20.], egui::Label::new(label).truncate());
        if ui
            .add(
                TextEdit::singleline(&mut value)
                    .id_salt(key)
                    .desired_width(f32::INFINITY)
                    .char_limit(limit),
            )
            .changed()
        {
            changes.push(Change::Attribute(node.id, key, value));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_studio::{document, layout};
    use std::fs;

    fn write(root: &Path, file: &str, body: &str) -> PathBuf {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        path
    }
    fn named<'a>(node: &'a RenderNode, name: &str) -> &'a RenderNode {
        fn search<'a>(node: &'a RenderNode, name: &str) -> Option<&'a RenderNode> {
            if node.raw.attr("name") == name {
                return Some(node);
            }
            node.children.iter().find_map(|node| search(node, name))
        }
        search(node, name).unwrap()
    }
    fn placed(node: &layout::Placed<'_>, id: ElementId) -> bool {
        node.node.id == id || node.children.iter().any(|child| placed(child, id))
    }

    #[test]
    fn toggles_and_edits_hidden_template_descendants_without_affecting_other_instances() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let template = write(
            root,
            "Assets/Card.uxml",
            "<UXML><Label name='title' text='Original' class='hidden' /></UXML>",
        );
        let source = r#"<UXML><Style src="Theme.uss"/><Template name="Card" src="Card.uxml"/>
            <VisualElement name="screen"><Instance name="first" template="Card"/><Instance name="second" template="Card"/></VisualElement></UXML>"#;
        let path = write(root, "Assets/Screen.uxml", source);
        let stylesheet = write(
            root,
            "Assets/Theme.uss",
            ".hidden { display: none; } .variant { color: #369; }",
        );
        let doc = document::load(root, root, &path).unwrap();
        let first = named(&doc.root, "first").id;
        let second = named(&doc.root, "second").id;
        let title_a = named(doc.root.find(first).unwrap(), "title").id;
        let title_b = named(doc.root.find(second).unwrap(), "title").id;
        assert_ne!(title_a, title_b);
        assert!(doc.root.find(title_a).unwrap().hidden());
        let mut editor = Editor::default();
        editor.pick(&path, title_a);
        assert_eq!(editor.selected(&path), Some(title_a));
        for change in [
            Change::Visibility(title_a, Visibility::Show),
            Change::Attribute(title_a, "name", "new-title".into()),
            Change::Attribute(title_a, "class", "hidden variant".into()),
            Change::Attribute(title_a, "text", "Edited".into()),
            Change::Attribute(title_a, "style", "width: 150px; height: 34px;".into()),
        ] {
            assert!(editor.activate(&path).apply(&doc, change));
        }
        let live = editor.preview(&path, &doc, None).unwrap();
        assert_eq!(live.find(title_a).unwrap().raw.attr("text"), "Edited");
        assert_eq!(live.find(title_a).unwrap().raw.attr("name"), "new-title");
        assert_eq!(live.find(title_a).unwrap().prop("width"), "150px");
        assert_eq!(live.find(title_a).unwrap().prop("color"), "#369");
        assert!(!live.find(title_a).unwrap().hidden());
        assert!(live.find(title_b).unwrap().hidden());
        let canvas = layout::fit(&live, egui::vec2(800., 600.));
        assert!(placed(&canvas, title_a));
        assert!(!placed(&canvas, title_b));
        // Linked stylesheet and unrelated sibling changes retain the source identity.
        fs::write(
            &stylesheet,
            ".hidden { display: none; } .variant { color: #abcdef; }",
        )
        .unwrap();
        fs::write(
            &path,
            source.replace(
                "<Instance name=\"first\"",
                "<Label name='unrelated'/><Instance name=\"first\"",
            ),
        )
        .unwrap();
        let newer = document::load(root, root, &path).unwrap();
        let live = editor.preview(&path, &newer, None).unwrap();
        assert_eq!(live.find(title_a).unwrap().prop("color"), "#abcdef");
        assert_eq!(live.find(title_a).unwrap().raw.attr("text"), "Edited");
        assert!(
            editor
                .activate(&path)
                .apply(&newer, Change::Visibility(first, Visibility::Hide))
        );
        assert!(!placed(
            &layout::fit(
                &editor.preview(&path, &newer, None).unwrap(),
                egui::vec2(800., 600.)
            ),
            title_a
        ));
        assert!(editor.activate(&path).apply(&newer, Change::Reset(first)));
        assert!(editor.activate(&path).apply(&newer, Change::ResetAll));
        assert!(editor.preview(&path, &newer, None).is_none());
        assert_eq!(
            newer.root.find(title_a).unwrap().raw.attr("text"),
            "Original"
        );
        assert_eq!(
            fs::read_to_string(template).unwrap(),
            "<UXML><Label name='title' text='Original' class='hidden' /></UXML>"
        );
    }

    #[test]
    fn actual_alpha_hidden_guide_visibility_and_timing_bar_can_be_edited() {
        let Some(root) = std::env::var_os("ASSET_STUDIO_QA_ALPHA").map(PathBuf::from) else {
            return;
        };
        let path = root.join("Assets/UI/Game/Guides/GiraffeGuide.uxml");
        let original = std::fs::read(&path).unwrap();
        let doc = document::load(&root, &root, &path).unwrap();
        let keys = named(&doc.root, "guide-keys").id;
        let bar = named(&doc.root, "chord-timer-fill").id;
        let timer = named(&doc.root, "chord-timer").id;
        assert!(doc.root.find(keys).unwrap().hidden());
        let mut editor = Editor::default();
        let draft = editor.activate(&path);
        assert!(draft.apply(&doc, Change::Visibility(keys, Visibility::Show)));
        assert!(draft.apply(
            &doc,
            Change::Attribute(bar, "style", "width: 42%; background-color: #12ab34".into())
        ));
        assert!(draft.apply(&doc, Change::Visibility(timer, Visibility::Show)));
        assert!(draft.apply(&doc, Change::Visibility(bar, Visibility::Show)));
        let view = editor.preview(&path, &doc, None).unwrap();
        assert!(!view.find(keys).unwrap().hidden());
        assert!(placed(&layout::fit(&view, egui::vec2(1280., 720.)), bar));
        assert_eq!(view.find(bar).unwrap().prop("width"), "42%");
        assert_eq!(view.find(bar).unwrap().prop("background-color"), "#12ab34");
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }
}
