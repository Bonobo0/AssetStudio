use super::document::ElementId;
use eframe::egui;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(super) const BASE_CLASS: &str = "hud-root";
const PREFIX: &str = "hud-root--";

#[derive(Debug)]
pub(super) struct Skins {
    pub root: ElementId,
    pub variants: Vec<String>,
}

pub(super) fn variant(class: &str) -> Option<&str> {
    let name = class.strip_prefix(PREFIX)?;
    (!name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')))
    .then_some(name)
}

pub(super) fn with_variant(original: &str, variant_name: &str) -> String {
    let mut classes = original
        .split_whitespace()
        .filter(|class| variant(class).is_none())
        .collect::<Vec<_>>()
        .join(" ");
    if !classes.is_empty() {
        classes.push(' ');
    }
    classes.push_str(PREFIX);
    classes.push_str(variant_name);
    classes
}

fn label(variant: &str) -> String {
    if variant == "office" {
        return "Office (기본)".into();
    }
    variant
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars.next().unwrap().to_ascii_uppercase().to_string() + chars.as_str()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Default)]
pub(super) struct Picker {
    choices: BTreeMap<PathBuf, String>,
}

impl Picker {
    pub(super) fn choice(&self, path: &Path) -> Option<&str> {
        self.choices.get(path).map(String::as_str)
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, path: &Path, skins: &Skins) -> bool {
        let shown = self
            .choice(path)
            .filter(|current| skins.variants.iter().any(|v| v == current));
        let mut selected = shown.map(str::to_owned);
        egui::ComboBox::from_id_salt(("hud-skin", path))
            .selected_text(format!(
                "HUD · {}",
                shown.map(label).unwrap_or_else(|| "Office (기본)".into())
            ))
            .width(132.)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, "Office (기본)");
                for choice in &skins.variants {
                    ui.selectable_value(&mut selected, Some(choice.clone()), label(choice));
                }
            })
            .response
            .on_hover_text("HUD 스킨");
        if shown == selected.as_deref() {
            return false;
        }
        if let Some(selected) = selected {
            // Session state only: keep no unbounded history when browsing workspaces.
            if self.choices.len() >= 16 && !self.choices.contains_key(path) {
                self.choices.pop_first();
            }
            self.choices.insert(path.to_owned(), selected);
        } else {
            self.choices.remove(path);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_other_root_classes_and_replaces_only_hud_variant() {
        assert_eq!(
            with_variant("hud-root owned hud-root--office compact", "pack"),
            "hud-root owned compact hud-root--pack"
        );
        assert_eq!(variant("hud-root--some-new-skin"), Some("some-new-skin"));
        assert_eq!(variant("some-root--theme"), None);
        assert_eq!(label("new-skin"), "New Skin");
    }
}
