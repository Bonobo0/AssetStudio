use super::hud_skin::{self, Skins};
use crate::files::{self, Result};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const FILE_LIMIT: u64 = 1024 * 1024;
const TOTAL_LIMIT: usize = 8 * 1024 * 1024;
const MAX_NODES: usize = 2500;
const MAX_RULES: usize = 4000;
const MAX_DEPTH: usize = 48;
pub(super) type Attrs = BTreeMap<String, String>;
pub(super) type Style = BTreeMap<String, Value>;

#[derive(Clone, Default, Debug)]
pub(super) struct Raw {
    pub kind: String,
    pub attrs: Attrs,
    pub children: Vec<Raw>,
}

impl Raw {
    fn new(kind: &str) -> Self {
        Self {
            kind: kind.into(),
            ..Default::default()
        }
    }

    pub fn attr(&self, key: &str) -> &str {
        self.attrs.get(key).map(String::as_str).unwrap_or("")
    }
}

fn element(event: BytesStart<'_>, reader: &Reader<&[u8]>) -> Result<Raw> {
    let mut out = Raw::new(std::str::from_utf8(event.local_name().as_ref()).map_err(files::err)?);
    for attr in event.attributes() {
        let attr = attr.map_err(files::err)?;
        let key = std::str::from_utf8(attr.key.as_ref()).map_err(files::err)?;
        if key.len() > 128 || attr.value.len() > 64 * 1024 {
            return Err("UXML 속성 크기 한도 초과".into());
        }
        out.attrs.insert(
            key.to_owned(),
            attr.decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, reader.decoder())
                .map_err(files::err)?
                .into_owned(),
        );
    }
    Ok(out)
}

fn parse_xml(source: &str) -> Result<Raw> {
    let mut reader = Reader::from_str(source.trim_start_matches('\u{feff}'));
    let mut stack = vec![Raw::new("Document")];
    let mut count = 0;
    loop {
        let event = reader.read_event().map_err(files::err)?;
        match event {
            Event::Start(_) | Event::Empty(_) => {
                let empty = matches!(&event, Event::Empty(_));
                let (Event::Start(event) | Event::Empty(event)) = event else {
                    unreachable!()
                };
                count += 1;
                if count > MAX_NODES || stack.len() >= MAX_DEPTH {
                    return Err("UXML 요소 수 또는 깊이 한도 초과".into());
                }
                let node = element(event, &reader)?;
                if empty {
                    stack.last_mut().unwrap().children.push(node);
                } else {
                    stack.push(node);
                }
            }
            Event::End(_) => {
                if stack.len() < 2 {
                    return Err("UXML 닫는 태그가 잘못되었습니다.".into());
                }
                let node = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(node);
            }
            Event::DocType(_) => return Err("UXML DTD는 지원하지 않습니다.".into()),
            Event::Eof => break,
            _ => {}
        }
    }
    let mut doc = stack.pop().unwrap();
    if !stack.is_empty() || doc.children.len() != 1 || doc.children[0].kind != "UXML" {
        return Err("하나의 UXML 루트 요소가 필요합니다.".into());
    }
    Ok(doc.children.pop().unwrap())
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    for ch in ['\'', '"'] {
        if let Some(s) = value.strip_prefix(ch).and_then(|s| s.strip_suffix(ch)) {
            return s;
        }
    }
    value
}

fn percent_decode(value: &str) -> Option<String> {
    let b = value.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let digits = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(digits, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

// Normalize legitimate ../ within Assets before applying the stricter workspace path checks.
fn local_ref(owner: &str, reference: &str) -> Option<String> {
    if reference.len() > 2048 {
        return None;
    }
    let s = unquote(reference).split(['?', '#']).next()?;
    let (s, absolute) = if let Some(s) = s.strip_prefix("project://database/") {
        (s, true)
    } else if let Some(s) = s.strip_prefix('/') {
        (s, true)
    } else {
        (s, s.starts_with("Assets/"))
    };
    let s = percent_decode(s)?;
    if s.is_empty() || s.contains([':', '\\']) || s.chars().any(char::is_control) {
        return None;
    }
    let mut stack: Vec<&str> = if absolute {
        Vec::new()
    } else {
        owner.rsplit_once('/')?.0.split('/').collect()
    };
    for part in s.split('/') {
        match part {
            "." => (),
            ".." if stack.len() > 1 => {
                stack.pop();
            }
            ".." | "" => return None,
            p => stack.push(p),
        }
    }
    if stack.len() < 2 || stack[0] != "Assets" {
        return None;
    }
    let path = stack.join("/");
    files::relative(&path).ok()?;
    Some(path)
}

pub(super) fn locate(root: &Path, source_root: &Path, relative: &str) -> Option<PathBuf> {
    [Some(root), (root != source_root).then_some(source_root)]
        .into_iter()
        .flatten()
        .find_map(|root| files::inside(root, relative).ok().filter(|p| p.is_file()))
}

fn strip_comments(s: &str) -> String {
    let mut quote = None;
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            } else if c == q {
                quote = None;
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
            out.push(c);
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn first_top(s: &str, needles: &[char]) -> Option<usize> {
    let (mut quote, mut escape, mut depth) = (None, false, 0usize);
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if depth == 0 && needles.contains(&c) {
            return Some(i);
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

fn pieces(mut s: &str, delimiter: char) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if s.is_empty() {
            return None;
        }
        if let Some(i) = first_top(s, &[delimiter]) {
            let (a, b) = s.split_at(i);
            s = &b[delimiter.len_utf8()..];
            Some(a)
        } else {
            Some(std::mem::take(&mut s))
        }
    })
}

enum Css<'a> {
    Import(&'a str),
    Rule(&'a str, &'a str),
}

fn css_items(mut s: &str) -> impl Iterator<Item = Css<'_>> {
    std::iter::from_fn(move || {
        loop {
            let i = first_top(s, &['{', ';'])?;
            let name = s[..i].trim();
            if s.as_bytes()[i] == b';' {
                s = &s[i + 1..];
                if let Some(reference) = name.strip_prefix("@import") {
                    let reference = reference.trim();
                    return Some(Css::Import(
                        url_body(reference).unwrap_or_else(|| unquote(reference)),
                    ));
                }
                continue;
            }
            let rest = &s[i + 1..];
            let mut remaining = rest;
            let mut depth = 1;
            loop {
                let close = first_top(remaining, &['{', '}'])?;
                if remaining.as_bytes()[close] == b'{' {
                    depth += 1;
                } else {
                    depth -= 1;
                }
                if depth == 0 {
                    let block = &rest[..rest.len() - remaining.len() + close];
                    s = &remaining[close + 1..];
                    if !name.starts_with('@') {
                        return Some(Css::Rule(name, block));
                    }
                    break;
                }
                remaining = &remaining[close + 1..];
            }
        }
    })
}

fn url_body(s: &str) -> Option<&str> {
    let s = s.trim().strip_prefix("url(")?.trim_start();
    if matches!(s.as_bytes().first(), Some(b'\'' | b'"')) {
        let q = s.chars().next()?;
        let len = s[1..].find(q)? + 1;
        return s[len + 1..]
            .trim_start()
            .starts_with(')')
            .then_some(&s[1..len]);
    }
    Some(unquote(s.split_once(')')?.0))
}

fn declarations(s: &str, owner: &str) -> Style {
    pieces(s, ';')
        .filter_map(|part| {
            let (key, value) = part.split_once(':')?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty() || value.is_empty() || key.len() > 128 || value.len() > 4096 {
                return None;
            }
            Some((
                key.to_owned(),
                Value {
                    value: value.into(),
                    owner: owner.into(),
                },
            ))
        })
        .take(180)
        .collect()
}

#[derive(Clone, Debug)]
pub(super) struct Value {
    pub value: String,
    pub owner: String,
}

pub(super) fn image_ref(style: &Style, key: &str) -> Option<String> {
    let value = style.get(key)?;
    local_ref(&value.owner, url_body(&value.value)?)
}

#[derive(Clone, Debug, Default)]
struct Simple {
    kind: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

impl Simple {
    fn parse(s: &str) -> Option<Self> {
        let mut simple = Self::default();
        if s.len() > 512 || s.ends_with(['.', '#']) {
            return None;
        }
        let mut start = 0;
        for (i, c) in s.char_indices().chain(std::iter::once((s.len(), '.'))) {
            if !matches!(c, '.' | '#') {
                continue;
            }
            if i > start {
                let word = &s[start..i];
                let ident = if word.starts_with(['.', '#']) {
                    &word[1..]
                } else {
                    word
                };
                if ident.is_empty()
                    || (!ident
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
                        && word != "*")
                {
                    return None; // In particular, never turn an unsupported pseudo-class into an unconditional selector.
                }
                match word.as_bytes()[0] {
                    b'.' => simple.classes.push(ident.to_owned()),
                    b'#' if simple.id.is_none() => simple.id = Some(ident.to_owned()),
                    b'#' => return None,
                    b'*' => (),
                    _ => simple.kind = Some(ident.to_owned()),
                }
            }
            start = i;
        }
        Some(simple)
    }

    fn matches(&self, node: &Raw) -> bool {
        self.kind.as_ref().is_none_or(|k| k == &node.kind)
            && self.id.as_ref().is_none_or(|id| id == node.attr("name"))
            && self.classes.iter().all(|c| {
                node.attr("class").split_whitespace().any(|n| n == c)
                    || implicit_class(&node.kind, c)
            })
    }
}

fn implicit_class(kind: &str, class: &str) -> bool {
    matches!(
        (kind, class),
        ("Label", "unity-label")
            | ("Button", "unity-button")
            | ("Toggle", "unity-toggle")
            | ("TextField", "unity-text-field")
            | ("Slider" | "SliderInt", "unity-slider")
            | ("ScrollView", "unity-scroll-view")
            | ("DropdownField", "unity-popup-field")
            | (
                "TextField" | "DropdownField" | "Slider" | "SliderInt" | "Toggle",
                "unity-base-field"
            )
    )
}

#[derive(Clone, Debug)]
struct Selector {
    parts: Vec<(Simple, bool)>, // compound selector + direct child relation to left
    specificity: (u16, u16, u16),
}

impl Selector {
    fn parse(source: &str) -> Option<Self> {
        let spaced = source.replace('>', " > ");
        let mut parts = Vec::new();
        let mut direct = false;
        let mut specificity = (0, 0, 0);
        for word in spaced.split_whitespace() {
            if word == ">" {
                if parts.is_empty() || direct {
                    return None;
                }
                direct = true;
                continue;
            }
            let simple = Simple::parse(word)?;
            specificity.0 += u16::from(simple.id.is_some());
            specificity.1 += u16::try_from(simple.classes.len()).ok()?;
            specificity.2 += u16::from(simple.kind.is_some());
            parts.push((simple, direct));
            direct = false;
            if parts.len() > 24 {
                return None;
            }
        }
        (!parts.is_empty() && !direct).then_some(Self { parts, specificity })
    }

    fn matches(&self, nodes: &[&Raw]) -> bool {
        if let [(part, _)] = self.parts.as_slice() {
            return nodes.last().is_some_and(|node| part.matches(node));
        }
        // Dynamic programming handles ambiguous ancestors without backtracking.
        let mut last = vec![false; nodes.len()];
        let mut next = vec![false; nodes.len()];
        for (j, (part, direct)) in self.parts.iter().enumerate() {
            let mut any_before = false;
            for (i, node) in nodes.iter().enumerate() {
                let relationship =
                    j == 0 || i > 0 && if *direct { last[i - 1] } else { any_before };
                next[i] = relationship && part.matches(node);
                any_before |= last[i];
            }
            std::mem::swap(&mut last, &mut next);
        }
        last.last().copied().unwrap_or(false)
    }
}

#[derive(Debug)]
struct Rule {
    selector: Selector,
    values: Style,
}

#[derive(Debug)]
struct Node {
    id: ElementId,
    raw: Raw,
    scope: Vec<usize>,
    owner: String,
    children: Vec<Node>,
}

impl Node {
    fn new(mut raw: Raw, owner: &str) -> Self {
        raw.children.clear();
        Self {
            id: ElementId::default(),
            raw,
            owner: owner.into(),
            scope: Vec::new(),
            children: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub(super) struct RenderNode {
    pub id: ElementId,
    pub raw: Raw,
    pub style: Style,
    pub children: Vec<RenderNode>,
}

impl RenderNode {
    pub(super) fn find(&self, id: ElementId) -> Option<&Self> {
        if self.id == id {
            Some(self)
        } else {
            self.children.iter().find_map(|node| node.find(id))
        }
    }

    pub(super) fn hidden(&self) -> bool {
        self.prop("display") == "none"
            || self.prop("visibility") == "hidden"
            || self.prop("opacity").parse::<f32>().is_ok_and(|v| v <= 0.)
    }

    pub fn prop(&self, key: &str) -> &str {
        self.style.get(key).map(|v| v.value.as_str()).unwrap_or("")
    }
}

#[derive(Debug)]
pub(super) struct Document {
    authored: Node,
    rules: Vec<Rule>,
    pub root: RenderNode,
    pub skins: Option<Skins>,
    pub source: String,
    pub warnings: Vec<String>,
    pub sheets: usize,
    pub is_uss: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ElementId([u8; 16]);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Visibility {
    #[default]
    Inherit,
    Show,
    Hide,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Edit {
    pub attrs: Attrs,
    pub visibility: Visibility,
}

pub(super) type Edits = BTreeMap<ElementId, Edit>;

fn assign_ids(node: &mut Node, parent: ElementId, occurrence: usize) {
    // Original ancestry, owner and name form the identity. Edits never change it.
    // Reordering unrelated siblings or refreshing an external USS preserves drafts.
    let mut h = Sha256::new();
    h.update(parent.0);
    h.update(occurrence.to_le_bytes());
    for key in [&*node.owner, &*node.raw.kind, node.raw.attr("name")] {
        h.update(key.len().to_le_bytes());
        h.update(key.as_bytes());
    }
    node.id = ElementId(h.finalize()[..16].try_into().unwrap());
    let mut occurrences = BTreeMap::new();
    for child in &mut node.children {
        let key = (
            child.owner.clone(),
            child.raw.kind.clone(),
            child.raw.attr("name").to_owned(),
        );
        let next = occurrences.entry(key).or_insert(0);
        assign_ids(child, node.id, *next);
        *next += 1;
    }
}

impl Document {
    pub(super) fn edited(&self, edits: &Edits, skin: Option<&str>) -> RenderNode {
        let applied = self.skins.as_ref().and_then(|skins| {
            skin.filter(|name| skins.variants.iter().any(|v| v == name))
                .map(|name| (skins.root, name))
        });
        resolve(
            &self.authored,
            &[],
            &mut Vec::new(),
            &Style::new(),
            &self.rules,
            edits,
            applied,
            0,
        )
    }

    pub(super) fn image_references_in(tree: &RenderNode) -> BTreeSet<String> {
        fn gather(node: &RenderNode, out: &mut BTreeSet<String>) {
            if let Some(rel) = image_ref(&node.style, "background-image") {
                out.insert(rel);
            }
            for child in &node.children {
                gather(child, out);
            }
        }
        let mut images = BTreeSet::new();
        gather(tree, &mut images);
        images
    }

    pub(super) fn image_references(&self) -> BTreeSet<String> {
        let mut images: BTreeSet<String> = self
            .rules
            .iter()
            .filter_map(|rule| image_ref(&rule.values, "background-image"))
            .collect();
        images.extend(Self::image_references_in(&self.root));
        images
    }
}

fn discover_hud_skins(root: &Node, rules: &[Rule]) -> Option<Skins> {
    fn find(node: &Node, rules: &[Rule], active: &mut Vec<usize>) -> Option<Skins> {
        let before = active.len();
        active.extend(&node.scope);
        let mut result = None;
        if node
            .raw
            .attr("class")
            .split_whitespace()
            .any(|class| class == hud_skin::BASE_CLASS)
        {
            let mut variants = Vec::<String>::new();
            for compound in active
                .iter()
                .filter_map(|&i| rules[i].selector.parts.last().map(|(part, _)| part))
            {
                if !compound
                    .classes
                    .iter()
                    .any(|class| class == hud_skin::BASE_CLASS)
                {
                    continue;
                }
                for name in compound
                    .classes
                    .iter()
                    .filter_map(|class| hud_skin::variant(class))
                {
                    if name != "office"
                        && !variants.iter().any(|v| v == name)
                        && variants.len() < 32
                    {
                        variants.push(name.to_string());
                    }
                }
            }
            if !variants.is_empty() {
                result = Some(Skins {
                    root: node.id,
                    variants,
                });
            }
        }
        if result.is_none() {
            result = node
                .children
                .iter()
                .find_map(|child| find(child, rules, active));
        }
        active.truncate(before);
        result
    }
    find(root, rules, &mut Vec::new())
}

struct Loader<'a> {
    root: &'a Path,
    source_root: &'a Path,
    stack: BTreeSet<String>,
    warnings: BTreeSet<String>,
    rules: Vec<Rule>,
    sheets: BTreeMap<String, Vec<usize>>,
    nodes: usize,
    bytes: usize,
}

impl Loader<'_> {
    fn read(&mut self, rel: &str) -> Result<String> {
        let path =
            locate(self.root, self.source_root, rel).ok_or_else(|| format!("파일 없음: {rel}"))?;
        let text = files::read_text(&path, FILE_LIMIT)?;
        if text.starts_with("version https://git-lfs.github.com/spec/v1") {
            return Err(format!("Git LFS 원본 없음: {rel}"));
        }
        self.bytes += text.len();
        if self.bytes > TOTAL_LIMIT {
            return Err("UI 미리보기 파일 크기 한도 초과".into());
        }
        Ok(text)
    }

    fn sheet(&mut self, path: &str) -> Result<Vec<usize>> {
        if let Some(active) = self.sheets.get(path) {
            return Ok(active.clone());
        }
        if self.stack.len() >= 16 || !self.stack.insert(path.to_owned()) {
            return Err(format!("스타일 순환 참조 또는 깊이 한도: {path}"));
        }
        let result = self.read(path).map(|source| self.styles(path, &source));
        self.stack.remove(path);
        if let Ok(active) = &result {
            self.sheets.insert(path.into(), active.clone());
        }
        result
    }

    fn styles(&mut self, path: &str, source: &str) -> Vec<usize> {
        let mut rules = Vec::new();
        let source = strip_comments(source);
        for css in css_items(&source) {
            if self.rules.len() >= MAX_RULES || rules.len() >= MAX_RULES {
                self.warnings.insert("USS 규칙 수 한도 초과".into());
                break;
            }
            match css {
                Css::Import(reference) => {
                    let Some(relative) = local_ref(path, reference)
                        .filter(|r| r.to_ascii_lowercase().ends_with(".uss"))
                    else {
                        self.warnings
                            .insert(format!("지원하지 않는 USS 참조: {reference}"));
                        continue;
                    };
                    match self.sheet(&relative) {
                        Ok(imported) => {
                            rules.extend(imported.into_iter().take(MAX_RULES - rules.len()))
                        }
                        Err(error) => {
                            self.warnings.insert(error);
                        }
                    }
                }
                Css::Rule(selectors, body) => {
                    let values = declarations(body, path);
                    for selector in pieces(selectors, ',').filter_map(Selector::parse).take(64) {
                        rules.push(self.rules.len());
                        self.rules.push(Rule {
                            selector,
                            values: values.clone(),
                        });
                        if self.rules.len() >= MAX_RULES {
                            break;
                        }
                    }
                }
            }
        }
        rules
    }

    fn xml(&mut self, path: &str, contents: Option<&str>) -> Result<Node> {
        if self.stack.len() >= 16 || !self.stack.insert(path.to_owned()) {
            return Err(format!("템플릿 순환 참조 또는 깊이 한도: {path}"));
        }
        let result = (|| {
            let text;
            let source = if let Some(contents) = contents {
                contents
            } else {
                text = self.read(path)?;
                &text
            };
            let raw = parse_xml(source)?;
            let templates = raw
                .children
                .iter()
                .filter(|n| n.kind == "Template" && !n.attr("name").is_empty())
                .map(|n| (n.attr("name").to_owned(), n.attr("src").to_owned()))
                .collect::<BTreeMap<_, _>>();
            self.expand(path, raw, &templates, 0)
        })();
        self.stack.remove(path);
        result
    }

    fn expand(
        &mut self,
        path: &str,
        mut raw: Raw,
        templates: &BTreeMap<String, String>,
        depth: usize,
    ) -> Result<Node> {
        self.nodes += 1;
        if depth >= MAX_DEPTH || self.nodes > MAX_NODES {
            return Err("UXML 미리보기 요소 수 또는 깊이 한도 초과".into());
        }
        let children = std::mem::take(&mut raw.children);
        let mut node = Node::new(raw, path);
        if node.raw.kind == "Instance" {
            let name = node.raw.attr("template");
            let result = templates
                .get(name)
                .and_then(|src| local_ref(path, src))
                .filter(|r| r.to_ascii_lowercase().ends_with(".uxml"))
                .ok_or_else(|| format!("템플릿 없음: {name}"))
                .and_then(|relative| self.xml(&relative, None));
            match result {
                Ok(template) => {
                    // Unity applies the referenced document's sheets to the instance
                    // subtree, not to unrelated elements in the parent document.
                    node.scope = template.scope;
                    node.children.extend(template.children);
                }
                Err(error) => {
                    self.warnings.insert(error);
                }
            }
        }
        for child in children {
            match child.kind.as_str() {
                "Style" => {
                    let reference = child.attr("src");
                    let result = local_ref(path, reference)
                        .filter(|r| r.to_ascii_lowercase().ends_with(".uss"))
                        .ok_or_else(|| format!("지원하지 않는 USS 참조: {reference}"))
                        .and_then(|relative| self.sheet(&relative));
                    match result {
                        Ok(rules) => node
                            .scope
                            .extend(rules.into_iter().take(MAX_RULES - node.scope.len())),
                        Err(error) => {
                            self.warnings.insert(error);
                        }
                    }
                }
                "Template" | "AttributeOverrides" => (),
                _ => node
                    .children
                    .push(self.expand(path, child, templates, depth + 1)?),
            }
        }
        Ok(node)
    }
}

const INHERITED: &[&str] = &[
    "color",
    "font-size",
    "-unity-text-align",
    "-unity-font-style",
    "white-space",
    "visibility",
];

fn expand_vars(s: &str, map: &Style, depth: usize, budget: &mut usize) -> Option<String> {
    if depth >= 12 || *budget == 0 || s.len() > 8192 {
        return None;
    }
    let Some(start) = s.find("var(") else {
        return Some(s.to_owned());
    };
    *budget -= 1;
    let tail = &s[start + 4..];
    let end = first_top(tail, &[')'])?;
    let inner = &tail[..end];
    let (key, fallback) = first_top(inner, &[','])
        .map(|i| (&inner[..i], Some(inner[i + 1..].trim())))
        .unwrap_or((inner, None));
    let value = map
        .get(key.trim())
        .and_then(|value| expand_vars(&value.value, map, depth + 1, budget))
        .or_else(|| fallback.and_then(|fallback| expand_vars(fallback, map, depth + 1, budget)))?;
    let out = format!("{}{value}{}", &s[..start], &tail[end + 1..]);
    expand_vars(&out, map, depth + 1, budget)
}

fn resolve(
    node: &Node,
    ancestors: &[&Raw],
    active: &mut Vec<(usize, usize)>,
    parent: &Style,
    rules: &[Rule],
    edits: &Edits,
    skin: Option<(ElementId, &str)>,
    depth: usize,
) -> RenderNode {
    let old = active.len();
    active.extend(node.scope.iter().map(|&id| (id, depth)));
    // The caller's ancestor lifetime is joined with the node's through this local vector.
    let mut path = ancestors.to_vec();
    let edit = edits.get(&node.id);
    let effective = edit.filter(|edit| !edit.attrs.is_empty()).map(|edit| {
        let mut raw = node.raw.clone();
        raw.attrs.extend(edit.attrs.clone());
        raw
    });
    let raw = effective.as_ref().unwrap_or(&node.raw);
    // Keep the picker's class out of inspector text and persistent edit drafts.
    let themed = skin.filter(|(key, _)| *key == node.id).map(|(_, name)| {
        let mut scoped = raw.clone();
        scoped.attrs.insert(
            "class".into(),
            hud_skin::with_variant(raw.attr("class"), name),
        );
        scoped
    });
    path.push(themed.as_ref().unwrap_or(raw));
    let mut inherited: Style = parent
        .iter()
        .filter(|(k, _)| k.starts_with("--") || INHERITED.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut winners = BTreeMap::new();
    for (order, &(index, scope)) in active.iter().enumerate() {
        let rule = &rules[index];
        if !rule.selector.matches(&path[scope..]) {
            continue;
        }
        let weight = (rule.selector.specificity, order);
        for (key, value) in &rule.values {
            if winners.get(key).is_none_or(|&(prior, _)| prior <= weight) {
                winners.insert(key, (weight, value));
            }
        }
    }
    inherited.extend(
        winners
            .into_iter()
            .map(|(k, (_, v))| (k.clone(), v.clone())),
    );
    inherited.extend(declarations(raw.attr("style"), &node.owner));
    if let Some(edit) = edit {
        for (key, value) in match edit.visibility {
            Visibility::Hide => &[("display", "none")][..],
            Visibility::Show => &[
                ("display", "flex"),
                ("visibility", "visible"),
                ("opacity", "1"),
            ],
            Visibility::Inherit => &[],
        } {
            inherited.insert(
                (*key).into(),
                Value {
                    value: (*value).into(),
                    owner: node.owner.clone(),
                },
            );
        }
    }
    let mut style = inherited.clone();
    style.retain(|key, value| {
        if key.starts_with("--") {
            return true;
        }
        if let Some(expanded) = expand_vars(&value.value, &inherited, 0, &mut 48) {
            value.value = expanded;
            true
        } else {
            false
        }
    });
    let children = if depth < MAX_DEPTH {
        node.children
            .iter()
            .map(|child| resolve(child, &path, active, &style, rules, edits, skin, depth + 1))
            .collect()
    } else {
        Vec::new()
    };
    active.truncate(old);
    RenderNode {
        id: node.id,
        raw: raw.clone(),
        style,
        children,
    }
}

pub(super) fn load(root: &Path, source_root: &Path, path: &Path) -> Result<Document> {
    let relative = files::slash(path.strip_prefix(root).map_err(files::err)?);
    let mut loader = Loader {
        root,
        source_root,
        stack: BTreeSet::new(),
        warnings: BTreeSet::new(),
        rules: Vec::new(),
        sheets: BTreeMap::new(),
        nodes: 0,
        bytes: 0,
    };
    let source = loader.read(&relative)?;
    let is_uss = files::extension(path) == "uss";
    let mut node = if is_uss {
        loader.styles(&relative, &source);
        Node::new(Raw::new("UXML"), &relative)
    } else {
        loader.xml(&relative, Some(&source))?
    };
    assign_ids(&mut node, ElementId::default(), 0);
    let resolved = resolve(
        &node,
        &[],
        &mut Vec::new(),
        &Style::new(),
        &loader.rules,
        &Edits::new(),
        None,
        0,
    );
    let skins = discover_hud_skins(&node, &loader.rules);
    Ok(Document {
        authored: node,
        rules: loader.rules,
        root: resolved,
        skins,
        source,
        warnings: loader.warnings.into_iter().collect(),
        sheets: loader.sheets.len(),
        is_uss,
    })
}

pub(crate) fn direct_dependencies(root: &Path, path: &str) -> Vec<String> {
    fn xml_deps(node: &Raw, owner: &str, out: &mut BTreeSet<String>) {
        if let Some(rel) = local_ref(owner, node.attr("src"))
            .filter(|_| matches!(node.kind.as_str(), "Style" | "Template"))
        {
            out.insert(rel);
        }
        css_deps(node.attr("style"), owner, out);
        for child in &node.children {
            xml_deps(child, owner, out);
        }
    }
    fn css_deps(source: &str, owner: &str, out: &mut BTreeSet<String>) {
        let source = strip_comments(source);
        for part in source.match_indices("url(").take(256) {
            if let Some(path) = url_body(&source[part.0..]).and_then(|r| local_ref(owner, r)) {
                out.insert(path);
            }
        }
        for css in css_items(&source) {
            if let Css::Import(reference) = css {
                if let Some(relative) = local_ref(owner, reference) {
                    out.insert(relative);
                }
            }
        }
    }
    let mut deps = BTreeSet::new();
    if let Ok(source) = files::inside(root, path).and_then(|p| files::read_text(&p, FILE_LIMIT)) {
        if path.to_ascii_lowercase().ends_with(".uxml") {
            if let Ok(xml) = parse_xml(&source) {
                xml_deps(&xml, path, &mut deps);
            }
        } else {
            css_deps(&source, path, &mut deps);
        }
    }
    deps.into_iter().collect()
}
/// Standalone USS inspection retains unsupported selectors and authored
/// declarations, so pseudo-states remain searchable rather than disappearing.
pub(super) fn stylesheet_rules(source: &str, owner: &str) -> Vec<(String, Style)> {
    let source = strip_comments(source);
    css_items(&source)
        .filter_map(|item| match item {
            Css::Rule(selector, body) if !selector.is_empty() && selector.len() <= 2048 => {
                Some((selector.to_owned(), declarations(body, owner)))
            }
            _ => None,
        })
        .take(MAX_RULES)
        .collect()
}

pub(super) fn stylesheet_sample_style(values: &Style) -> Style {
    values
        .iter()
        .filter_map(|(key, value)| {
            if key.starts_with("--") {
                return None;
            }
            let mut paint_value = value.clone();
            paint_value.value = expand_vars(&value.value, values, 0, &mut 48)?;
            Some((key.clone(), paint_value))
        })
        .collect()
}

/// Exact referenced styles (and instantiated template documents) for reverse
/// discovery. Background images, uninstantiated templates and URLs are not edges.
pub(super) fn styles_and_templates(source: &str, owner: &str) -> Vec<String> {
    fn collect(
        node: &Raw,
        owner: &str,
        templates: &BTreeMap<&str, &str>,
        out: &mut BTreeSet<String>,
    ) {
        let dependency = match node.kind.as_str() {
            "Style" => Some((node.attr("src"), ".uss")),
            "Instance" => templates
                .get(node.attr("template"))
                .map(|src| (*src, ".uxml")),
            "Template" => return,
            _ => None,
        };
        if let Some((source, suffix)) = dependency {
            if let Some(path) =
                local_ref(owner, source).filter(|p| p.to_ascii_lowercase().ends_with(suffix))
            {
                out.insert(path);
            }
        }
        for child in &node.children {
            collect(child, owner, templates, out);
        }
    }
    let mut out = BTreeSet::new();
    if owner.to_ascii_lowercase().ends_with(".uxml") {
        if let Ok(raw) = parse_xml(source) {
            let templates = raw
                .children
                .iter()
                .filter(|node| node.kind == "Template")
                .map(|node| (node.attr("name"), node.attr("src")))
                .collect();
            collect(&raw, owner, &templates, &mut out);
        }
    } else {
        let source = strip_comments(source);
        for item in css_items(&source).take(MAX_RULES) {
            if let Css::Import(reference) = item
                && let Some(path) =
                    local_ref(owner, reference).filter(|p| p.to_ascii_lowercase().ends_with(".uss"))
            {
                out.insert(path);
            }
        }
    }
    out.into_iter().collect()
}
