//! Resolve Unity prefab instances for the native preview only. Never write a flattened
//! prefab back to disk: Unity's object IDs and override records belong to its sources.
use crate::looks::{self, YDoc};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write,
    path::{Path, PathBuf},
};

const MAX_DEPTH: usize = 32;
const MAX_INSTANCES: usize = 1024;
const MAX_OBJECTS: Id = 32_768;
const MAX_BYTES: usize = 96 * 1024 * 1024;
type Id = i64;
type Key = (String, Id);

#[derive(Debug)]
struct Node {
    class: String,
    lines: Vec<String>,
}

#[derive(Default)]
struct Scope {
    // Multiple instances of the same source may appear in a parent. Direct stripped
    // references identify an exact instance; a bare deep reference must be unambiguous.
    exposed: HashMap<Key, Option<Id>>,
    ids: HashMap<Id, Id>,
    roots: Vec<Id>,
}

impl Scope {
    fn expose(&mut self, key: Key, id: Id) {
        self.exposed
            .entry(key)
            .and_modify(|slot| {
                if *slot != Some(id) {
                    *slot = None;
                }
            })
            .or_insert(Some(id));
    }
    fn target(&self, reference: &Ref, source: &str) -> Option<Id> {
        self.exposed
            .get(&(
                reference.guid.as_deref().unwrap_or(source).to_owned(),
                reference.id,
            ))
            .copied()
            .flatten()
    }
}

#[derive(Debug, Default)]
struct Ref {
    id: Id,
    guid: Option<String>,
}

fn reference(text: &str) -> Option<Ref> {
    let end = text.find('}')?;
    let fields = text.get(text.find('{')? + 1..end)?;
    let mut id = None;
    let mut guid = None;
    for field in fields.split(',') {
        if let Some((key, value)) = field.trim().split_once(':') {
            match key {
                "fileID" => id = value.trim().parse().ok(),
                "guid" if crate::files::is_guid(value.trim()) => {
                    guid = Some(value.trim().to_ascii_lowercase())
                }
                _ => {}
            }
        }
    }
    Some(Ref { id: id?, guid })
}

fn remap(line: &str, ids: &HashMap<Id, Id>) -> String {
    let mut output = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(pos) = rest.find("{fileID:") {
        let Some(end) = rest[pos..].find('}').map(|value| pos + value) else {
            break;
        };
        output.push_str(&rest[..pos]);
        let token = &rest[pos..=end];
        if let Some(ptr) = reference(token).filter(|ptr| ptr.guid.is_none()) {
            let _ = write!(
                output,
                "{{fileID: {}}}",
                ids.get(&ptr.id).copied().unwrap_or(0)
            );
        } else {
            output.push_str(token);
        }
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    output
}

fn seq_item(line: &str) -> bool {
    line.trim_start_matches(' ').starts_with("- ")
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn line_field(line: &str) -> Option<(&str, &str)> {
    let text = line.trim_start_matches(' ');
    let (key, value) = text.strip_prefix("- ").unwrap_or(text).split_once(':')?;
    Some((key, value.trim()))
}

fn field_end(lines: &[String], index: usize, end: usize) -> usize {
    let level = indent(&lines[index]);
    (index + 1..end)
        .find(|&i| {
            !lines[i].trim().is_empty()
                && (indent(&lines[i]) < level
                    || (indent(&lines[i]) == level
                        && (!seq_item(&lines[i]) || seq_item(&lines[index]))))
        })
        .unwrap_or(end)
}

fn change_inline(text: &str, keys: &[&str], value: &str) -> Option<String> {
    let [field] = keys else { return None };
    let inside = text.strip_prefix('{')?.strip_suffix('}')?;
    let mut hit = false;
    let pairs = inside
        .split(',')
        .map(|item| {
            if item
                .trim_start()
                .split_once(':')
                .is_some_and(|(k, _)| k == *field)
            {
                hit = true;
                format!("{field}: {value}")
            } else {
                item.trim().to_owned()
            }
        })
        .collect::<Vec<_>>();
    hit.then(|| format!("{{{}}}", pairs.join(", ")))
}

fn locate(
    lines: &[String],
    start: usize,
    end: usize,
    level: usize,
    keys: &[&str],
    value: &str,
) -> Option<(usize, String)> {
    let (field, rest) = keys.split_first()?;
    let index = (start..end).find(|&i| {
        indent(&lines[i]) == level && line_field(&lines[i]).is_some_and(|(k, _)| k == *field)
    })?;
    let stop = field_end(lines, index, end);
    let old = line_field(&lines[index])?.1;
    if let ["Array", item, remainder @ ..] = rest {
        // Array.size and insertion/removal are structural edits, not scalar overrides.
        let offset: usize = item
            .strip_prefix("data[")?
            .strip_suffix(']')?
            .parse()
            .ok()?;
        let item_level = (index + 1..stop)
            .filter(|&i| seq_item(&lines[i]))
            .map(|i| indent(&lines[i]))
            .min()?;
        let mut items =
            (index + 1..stop).filter(|&i| indent(&lines[i]) == item_level && seq_item(&lines[i]));
        let item = items.nth(offset)?;
        let stop = items.next().unwrap_or(stop);
        if remainder.is_empty() {
            return Some((item, format!("{}- {value}", " ".repeat(item_level))));
        }
        if let Some((key, _)) = line_field(&lines[item]) {
            if key == remainder[0] && remainder.len() == 1 {
                return Some((item, format!("{}- {key}: {value}", " ".repeat(item_level))));
            }
        }
        return locate(lines, item + 1, stop, item_level + 2, remainder, value);
    }
    let replacement = if rest.is_empty() {
        // Do not replace a whole untyped YAML subtree with a scalar.
        if old.is_empty() && stop > index + 1 {
            return None;
        }
        value.to_owned()
    } else if let Some(replacement) = change_inline(old, rest, value) {
        replacement
    } else {
        return locate(lines, index + 1, stop, level + 2, rest, value);
    };
    let before = lines[index].split_once(':')?.0;
    Some((index, format!("{before}: {replacement}")))
}

impl Node {
    fn set(&mut self, property: &str, value: &str) -> bool {
        let keys = property.split('.').collect::<Vec<_>>();
        if keys.len() > 24 || value.contains(['\n', '\r']) {
            return false;
        }
        let Some((index, line)) = locate(&self.lines, 0, self.lines.len(), 2, &keys, value) else {
            return false;
        };
        self.lines[index] = line;
        true
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.lines
            .iter()
            .filter(|line| indent(line) == 2)
            .find_map(|line| {
                let (name, value) = line_field(line)?;
                (name == key).then_some(value)
            })
    }

    fn parent(&self) -> Id {
        self.get("m_Father")
            .and_then(reference)
            .map_or(0, |ptr| ptr.id)
    }
}

struct Expansion<'a> {
    index: &'a HashMap<String, PathBuf>,
    nodes: BTreeMap<Id, Node>,
    next: Id,
    read_bytes: usize,
    instances: usize,
    warnings: BTreeSet<String>,
}

fn normalized(value: &str, object: &str, ids: &HashMap<Id, Id>) -> String {
    if !value.is_empty() {
        return value.to_owned();
    }
    if reference(object).is_some() {
        return remap(object, ids);
    }
    String::new()
}

fn is_relevant(property: &str) -> bool {
    !matches!(
        property.split('.').next().unwrap_or_default(),
        "m_LocalEulerAnglesHint"
            | "m_RootOrder"
            | "m_SiblingIndex"
            | "m_StaticEditorFlags"
            | "m_Layer"
            | "m_TagString"
            | "m_Icon"
            | "m_ConstrainProportionsScale"
    )
}

impl Expansion<'_> {
    fn expand(&mut self, source: &str, guid: &str, stack: &mut Vec<String>) -> Scope {
        let docs = looks::docs(source);
        let mut local = Scope::default();
        let mut nested = Vec::new();
        let mut root_candidates = Vec::new();
        for doc in &docs {
            let Ok(file_id) = doc.file_id.parse::<Id>() else {
                continue;
            };
            if doc.id == "1001" {
                let Some(source_guid) = doc
                    .top("m_SourcePrefab")
                    .and_then(reference)
                    .and_then(|ptr| ptr.guid)
                else {
                    continue;
                };
                if stack.len() >= MAX_DEPTH
                    || stack.contains(&source_guid)
                    || self.instances >= MAX_INSTANCES
                    || self.read_bytes >= MAX_BYTES
                {
                    self.warnings
                        .insert("Nested prefab cycle or preview expansion limit".into());
                    continue;
                }
                let Some(path) = self
                    .index
                    .get(&source_guid)
                    .filter(|path| prefab_file(path))
                else {
                    self.warnings
                        .insert("One or more referenced prefabs could not be loaded".into());
                    continue;
                };
                let Ok(text) = looks::read_bounded(path) else {
                    self.warnings.insert(
                        "One or more referenced prefabs could not be read as Unity text".into(),
                    );
                    continue;
                };
                if text.len() > MAX_BYTES - self.read_bytes {
                    self.warnings
                        .insert("Nested prefab preview byte limit".into());
                    continue;
                }
                self.instances += 1;
                self.read_bytes += text.len();
                stack.push(source_guid.clone());
                let child = self.expand(&text, &source_guid, stack);
                stack.pop();
                nested.push((file_id, doc, source_guid, child));
            } else if !doc.stripped && matches!(doc.id, "1" | "4" | "224" | "198" | "199") {
                if self.next >= MAX_OBJECTS {
                    self.warnings.insert("Nested prefab object limit".into());
                    continue;
                }
                self.next += 1;
                local.ids.insert(file_id, self.next);
                local.expose((guid.to_owned(), file_id), self.next);
                if matches!(doc.id, "4" | "224") {
                    root_candidates.push(self.next);
                }
            }
        }
        for doc in docs.iter().filter(|doc| doc.stripped) {
            let Some(owner) = doc.top("m_PrefabInstance").and_then(reference) else {
                continue;
            };
            let Some(src) = doc.top("m_CorrespondingSourceObject").and_then(reference) else {
                continue;
            };
            let Some((_, _, source_guid, child)) = nested.iter().find(|(id, ..)| *id == owner.id)
            else {
                continue;
            };
            if let (Ok(file_id), Some(id)) =
                (doc.file_id.parse::<Id>(), child.target(&src, source_guid))
            {
                local.ids.insert(file_id, id);
                local.expose((guid.to_owned(), file_id), id);
            }
        }
        for doc in docs.iter().filter(|doc| !doc.stripped && doc.id != "1001") {
            let Some(id) = doc
                .file_id
                .parse::<Id>()
                .ok()
                .and_then(|id| local.ids.get(&id).copied())
            else {
                continue;
            };
            self.nodes.insert(
                id,
                Node {
                    class: if doc.id == "224" {
                        "4".into()
                    } else {
                        doc.id.into()
                    },
                    lines: doc
                        .lines
                        .iter()
                        .map(|line| remap(line.body, &local.ids))
                        .collect(),
                },
            );
        }
        for (_, doc, source_guid, child) in nested {
            let Some(modification) = doc.block(doc.root(), 2, "m_Modification") else {
                root_candidates.extend(child.roots.iter().copied());
                for (key, id) in child.exposed {
                    if let Some(id) = id {
                        local.expose(key, id);
                    }
                }
                continue;
            };
            self.apply(doc, modification.clone(), &source_guid, &child, &local.ids);
            let parent = doc
                .value(modification, 4, "m_TransformParent")
                .and_then(reference)
                .filter(|ptr| ptr.guid.is_none())
                .and_then(|ptr| local.ids.get(&ptr.id))
                .copied()
                .unwrap_or(0);
            for &root in &child.roots {
                if let Some(node) = self.nodes.get_mut(&root) {
                    if node.parent() == 0 && parent != 0 {
                        node.set("m_Father", &format!("{{fileID: {parent}}}"));
                    }
                    root_candidates.push(root);
                }
            }
            for (key, id) in child.exposed {
                match id {
                    Some(id) => local.expose(key, id),
                    None => {
                        local.exposed.insert(key, None);
                    }
                }
            }
        }
        local.roots = root_candidates
            .into_iter()
            .filter(|id| self.nodes.get(id).is_some_and(|node| node.parent() == 0))
            .collect();
        local
    }

    fn apply(
        &mut self,
        doc: &YDoc<'_>,
        modification: looks::Scope,
        source: &str,
        child: &Scope,
        parent_ids: &HashMap<Id, Id>,
    ) {
        if let Some(list) = doc.block(modification.clone(), 4, "m_Modifications") {
            let starts = list
                .clone()
                .filter(|&i| doc.lines[i].body.starts_with("    - target:"))
                .chain(std::iter::once(list.end))
                .collect::<Vec<_>>();
            for pair in starts.windows(2) {
                let span = pair[0] + 1..pair[1];
                let Some(ptr) = doc.key(pair[0], 4).and_then(|(_, value)| reference(value)) else {
                    continue;
                };
                let Some(property) = doc
                    .value(span.clone(), 6, "propertyPath")
                    .filter(|p| is_relevant(p))
                else {
                    continue;
                };
                let Some(id) = child.target(&ptr, source) else {
                    continue;
                };
                let value = doc.value(span.clone(), 6, "value").unwrap_or_default();
                let object = doc.value(span, 6, "objectReference").unwrap_or_default();
                let value = if property == "m_Name" && value.is_empty() {
                    String::new()
                } else {
                    normalized(value, object, parent_ids)
                };
                if let Some(node) = self.nodes.get_mut(&id) {
                    if !node.set(property, &value) {
                        self.warnings
                            .insert("Some prefab property overrides could not be applied".into());
                    }
                }
            }
        }
        for field in ["m_RemovedComponents", "m_RemovedGameObjects"] {
            if let Some(list) = doc.block(modification.clone(), 4, field) {
                let removed = list
                    .filter_map(|i| reference(doc.lines[i].body))
                    .filter_map(|ptr| child.target(&ptr, source))
                    .collect::<Vec<_>>();
                for id in removed {
                    if self.nodes.get(&id).is_some_and(|node| node.class == "1") {
                        // Keep the node present so the existing hierarchy visibility logic
                        // disables all descendant emitters, rather than making them root objects.
                        if let Some(node) = self.nodes.get_mut(&id) {
                            if !node.set("m_IsActive", "0") {
                                node.lines.push("  m_IsActive: 0".into());
                            }
                        }
                    } else {
                        self.nodes.remove(&id);
                    }
                }
            }
        }
    }
}

fn prefab_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("prefab"))
}

pub fn flatten(
    source: &str,
    index: &HashMap<String, PathBuf>,
    guid: &str,
) -> (String, BTreeSet<String>) {
    if !source.lines().any(|line| line.starts_with("--- !u!1001 &")) {
        return (source.to_owned(), BTreeSet::new());
    }
    let mut expansion = Expansion {
        index,
        nodes: BTreeMap::new(),
        next: 0,
        read_bytes: source.len(),
        instances: 0,
        warnings: BTreeSet::new(),
    };
    expansion.expand(source, guid, &mut vec![guid.to_owned()]);
    let mut decoded = String::new();
    for (id, node) in expansion.nodes {
        let _ = writeln!(decoded, "--- !u!{} &{id}", node.class);
        for line in node.lines {
            let _ = writeln!(decoded, "{line}");
        }
    }
    (decoded, expansion.warnings)
}
