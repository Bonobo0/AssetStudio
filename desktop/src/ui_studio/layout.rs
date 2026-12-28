use super::document::RenderNode as Node;
use eframe::egui::{self, Pos2, Rect, Vec2, vec2};

#[derive(Clone, Copy, Default)]
pub(super) struct Edges {
    pub t: f32,
    pub r: f32,
    pub b: f32,
    pub l: f32,
}
impl Edges {
    fn sum(self) -> Vec2 {
        vec2(self.l + self.r, self.t + self.b)
    }
    pub(super) fn inner(self, r: Rect) -> Rect {
        let min = r.min + vec2(self.l, self.t);
        let max = (r.max - vec2(self.r, self.b)).max(min);
        Rect::from_min_max(min, max)
    }
}

pub(super) fn num(value: &str) -> Option<f32> {
    let value = value.trim().strip_suffix("px").unwrap_or(value.trim());
    value
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(-16384.0, 16384.0))
}

fn size(v: &str, available: f32) -> Option<f32> {
    if let Some(percent) = v.strip_suffix('%') {
        Some(available * num(percent)? / 100.)
    } else {
        num(v)
    }
}
fn sz(node: &Node, p: &str, available: f32) -> Option<f32> {
    size(node.prop(p), available)
}

pub(super) fn edge(n: &Node, key: &str, suffix: &str, basis: f32) -> Edges {
    let shorthand = if suffix.is_empty() {
        key.to_owned()
    } else {
        format!("{key}-{suffix}")
    };
    let parts = n
        .prop(&shorthand)
        .split_whitespace()
        .take(4)
        .map(|v| size(v, basis).unwrap_or(0.))
        .collect::<Vec<_>>();
    let mut list = match parts.as_slice() {
        [a] => [*a, *a, *a, *a],
        [a, b] => [*a, *b, *a, *b],
        [a, b, c] => [*a, *b, *c, *b],
        [a, b, c, d] => [*a, *b, *c, *d],
        _ => [0.; 4],
    };
    for (i, name) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
        let property = if suffix.is_empty() {
            format!("{key}-{name}")
        } else {
            format!("{key}-{name}-{suffix}")
        };
        if let Some(v) = sz(n, &property, basis) {
            list[i] = v;
        }
    }
    Edges {
        t: list[0],
        r: list[1],
        b: list[2],
        l: list[3],
    }
}
fn margin(n: &Node, width: f32) -> Edges {
    edge(n, "margin", "", width)
}
fn padding(n: &Node, width: f32) -> Edges {
    let e = edge(n, "padding", "", width);
    let b = edge(n, "border", "width", width);
    Edges {
        t: (e.t + b.t).max(0.),
        r: (e.r + b.r).max(0.),
        b: (e.b + b.b).max(0.),
        l: (e.l + b.l).max(0.),
    }
}

fn horizontal(n: &Node) -> bool {
    matches!(n.prop("flex-direction"), "row" | "row-reverse")
}
fn hidden(n: &Node) -> bool {
    n.prop("display") == "none"
}
fn absolute(n: &Node) -> bool {
    n.prop("position") == "absolute"
}
fn gap(n: &Node, row: bool, total: f32) -> f32 {
    sz(n, if row { "column-gap" } else { "row-gap" }, total)
        .or_else(|| sz(n, "gap", total))
        .unwrap_or(0.)
        .max(0.)
}
fn axis(v: Vec2, row: bool) -> f32 {
    if row { v.x } else { v.y }
}
fn axes(main: f32, cross: f32, row: bool) -> Vec2 {
    if row {
        vec2(main, cross)
    } else {
        vec2(cross, main)
    }
}

pub(super) fn text(n: &Node) -> &str {
    let attr = |key| n.raw.attr(key);
    match n.raw.kind.as_str() {
        "TextField" | "IntegerField" | "FloatField" | "DoubleField" => [
            attr("value"),
            attr("placeholder-text"),
            attr("label"),
            attr("text"),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or(""),
        "DropdownField" | "EnumField" => [
            attr("value"),
            attr("text"),
            attr("label"),
            attr("choices").split(',').next().unwrap_or(""),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or(""),
        _ => [attr("text"), attr("label")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(""),
    }
}

pub(super) fn font_px(n: &Node) -> f32 {
    num(n.prop("font-size")).unwrap_or(15.).clamp(4., 256.)
}

fn control_size(n: &Node) -> Vec2 {
    let text = text(n);
    let font = font_px(n);
    let w = text
        .lines()
        .map(|s| {
            s.chars()
                .take(1024)
                .map(|c| if c.is_ascii() { font * 0.55 } else { font })
                .sum::<f32>()
        })
        .fold(0., f32::max);
    let h = font * 1.25 * text.lines().count().clamp(1, 64) as f32;
    match n.raw.kind.as_str() {
        "Button" => vec2((w + 24.).max(72.), (h + 12.).max(30.)),
        "Toggle" => vec2((w + 30.).max(32.), (h + 8.).max(25.)),
        "TextField" | "IntegerField" | "FloatField" | "DoubleField" | "DropdownField"
        | "EnumField" => vec2((w + 30.).max(130.), (h + 10.).max(30.)),
        "Slider" | "SliderInt" | "MinMaxSlider" => vec2((w + 30.).max(140.), (h + 8.).max(26.)),
        "ProgressBar" => vec2((w + 24.).max(150.), (h + 8.).max(24.)),
        "Label" | "Foldout" => vec2(w, h),
        _ if !text.is_empty() => vec2(w, h),
        _ => Vec2::ZERO,
    }
}

fn clamp_size(n: &Node, value: Vec2, parent: Vec2) -> Vec2 {
    let min_x = sz(n, "min-width", parent.x).unwrap_or(0.).max(0.);
    let min_y = sz(n, "min-height", parent.y).unwrap_or(0.).max(0.);
    let max_x = sz(n, "max-width", parent.x).unwrap_or(16384.).max(min_x);
    let max_y = sz(n, "max-height", parent.y).unwrap_or(16384.).max(min_y);
    vec2(value.x.clamp(min_x, max_x), value.y.clamp(min_y, max_y))
}

fn intrinsic(n: &Node, parent: Vec2) -> Vec2 {
    let proposed = clamp_size(
        n,
        vec2(
            sz(n, "width", parent.x).unwrap_or(parent.x),
            sz(n, "height", parent.y).unwrap_or(parent.y),
        ),
        parent,
    );
    let pad = padding(n, proposed.x).sum();
    let room = (proposed - pad).max(Vec2::ZERO);
    let row = horizontal(n);
    let mut total: f32 = 0.;
    let mut cross: f32 = 0.;
    let mut count = 0;
    for child in n.children.iter().filter(|e| !hidden(e) && !absolute(e)) {
        let s = intrinsic(child, room) + margin(child, room.x).sum();
        total += axis(s, row);
        cross = cross.max(axis(s, !row));
        count += 1;
    }
    let content = control_size(n).max(axes(
        total + gap(n, row, axis(room, row)) * ((count as f32) - 1.).max(0.),
        cross,
        row,
    ));
    clamp_size(
        n,
        vec2(
            sz(n, "width", parent.x).unwrap_or(content.x + pad.x),
            sz(n, "height", parent.y).unwrap_or(content.y + pad.y),
        ),
        parent,
    )
}

#[derive(Debug)]
pub(super) struct Placed<'a> {
    pub node: &'a Node,
    pub rect: Rect,
    pub children: Vec<Placed<'a>>,
}

pub(super) fn fit(n: &Node, viewport: Vec2) -> Placed<'_> {
    place(n, Rect::from_min_size(Pos2::ZERO, viewport))
}

fn grow(n: &Node) -> f32 {
    num(n.prop("flex-grow"))
        .or_else(|| n.prop("flex").split_whitespace().next().and_then(num))
        .unwrap_or(0.)
        .max(0.)
}

fn shrink(n: &Node) -> f32 {
    num(n.prop("flex-shrink"))
        .or_else(|| n.prop("flex").split_whitespace().nth(1).and_then(num))
        .unwrap_or(1.)
        .max(0.)
}

fn place(n: &Node, rect: Rect) -> Placed<'_> {
    let area = padding(n, rect.width()).inner(rect);
    let area_size = area.size();
    let row = horizontal(n);
    let main = axis(area_size, row);
    let cross = axis(area_size, !row);
    let gap = gap(n, row, main);
    let reverse = n.prop("flex-direction").ends_with("-reverse");
    let wraps = matches!(n.prop("flex-wrap"), "wrap" | "wrap-reverse");
    let mut rows: Vec<Vec<Item<'_>>> = Vec::new();
    let mut current = Vec::new();
    let mut line_width = 0.;
    for child in n.children.iter().filter(|e| !hidden(e) && !absolute(e)) {
        let mar = margin(child, area_size.x);
        let dimensions = intrinsic(child, area_size);
        let basis = sz(child, "flex-basis", main).or_else(|| {
            child
                .prop("flex")
                .split_whitespace()
                .nth(2)
                .and_then(|v| size(v, main))
        });
        let basis = basis.unwrap_or(axis(dimensions, row)).max(0.);
        let span = basis + axis(mar.sum(), row);
        let extra_gap = if current.is_empty() { 0. } else { gap };
        if wraps && !current.is_empty() && line_width + extra_gap + span > main {
            rows.push(std::mem::take(&mut current));
            line_width = span;
        } else {
            line_width += span + extra_gap;
        }
        current.push(Item {
            child,
            basis,
            cross: axis(dimensions, !row),
            margin: mar,
        });
    }
    if !current.is_empty() {
        rows.push(current);
    }
    if n.prop("flex-wrap") == "wrap-reverse" {
        rows.reverse();
    }
    let mut children = Vec::new();
    let mut offset_cross = 0.;
    let single = rows.len() == 1;
    for mut line in rows {
        let line_cross = if single {
            cross
        } else {
            line.iter()
                .map(|e| e.cross + axis(e.margin.sum(), !row))
                .fold(0., f32::max)
        };
        let used = line
            .iter()
            .map(|e| e.basis + axis(e.margin.sum(), row))
            .sum::<f32>()
            + gap * (line.len().saturating_sub(1) as f32);
        let free = main - used;
        let flex = if free > 0. {
            line.iter().map(|e| grow(e.child)).sum::<f32>()
        } else {
            line.iter().map(|e| shrink(e.child) * e.basis).sum::<f32>()
        };
        for item in &mut line {
            let weight = if free > 0. {
                grow(item.child)
            } else {
                shrink(item.child) * item.basis
            };
            let adjusted = if flex > 0. {
                item.basis + free * weight / flex
            } else {
                item.basis
            };
            item.basis = axis(
                clamp_size(item.child, axes(adjusted, item.cross, row), area_size),
                row,
            );
        }
        let leftover = (main
            - (line
                .iter()
                .map(|e| e.basis + axis(e.margin.sum(), row))
                .sum::<f32>()
                + gap * (line.len().saturating_sub(1) as f32)))
            .max(0.);
        let len = line.len() as f32;
        let justify = n.prop("justify-content");
        let (mut current, gap_add) = match justify {
            "center" => (leftover / 2., 0.),
            "flex-end" => (leftover, 0.),
            "space-between" if len > 1. => (0., leftover / (len - 1.)),
            "space-around" => (leftover / (len * 2.), leftover / len),
            "space-evenly" => (leftover / (len + 1.), leftover / (len + 1.)),
            _ => (0., 0.),
        };
        if reverse {
            line.reverse();
            current = leftover - current;
            if gap_add > 0. {
                current = if justify == "space-between" {
                    0.
                } else if justify == "space-around" {
                    gap_add / 2.
                } else {
                    gap_add
                };
            }
        }
        for e in line {
            let align = match e.child.prop("align-self") {
                "" | "auto" => n.prop("align-items"),
                value => value,
            };
            let cross_start = if row { e.margin.t } else { e.margin.l };
            let cross_end = if row { e.margin.b } else { e.margin.r };
            let stretch = matches!(align, "" | "stretch")
                && sz(e.child, if row { "height" } else { "width" }, cross).is_none();
            let cross_size = if stretch {
                line_cross - cross_start - cross_end
            } else {
                e.cross
            };
            let dimensions = clamp_size(e.child, axes(e.basis, cross_size, row), area_size);
            let remaining = (line_cross - axis(dimensions, !row) - cross_start - cross_end).max(0.);
            let align_offset = match align {
                "center" => remaining / 2.,
                "flex-end" => remaining,
                _ => 0.,
            };
            current += if row { e.margin.l } else { e.margin.t };
            let at = area.min + axes(current, offset_cross + cross_start + align_offset, row);
            children.push(place(e.child, Rect::from_min_size(at, dimensions)));
            current += e.basis + if row { e.margin.r } else { e.margin.b };
            current += gap + gap_add;
        }
        offset_cross += line_cross;
    }
    // Unity's absolute children still render in the parent's stack without taking flex space.
    for child in n.children.iter().filter(|e| !hidden(e) && absolute(e)) {
        let mar = margin(child, area_size.x);
        let left = sz(child, "left", area_size.x);
        let right = sz(child, "right", area_size.x);
        let top = sz(child, "top", area_size.y);
        let bottom = sz(child, "bottom", area_size.y);
        let natural = intrinsic(child, area_size);
        let w = sz(child, "width", area_size.x)
            .or_else(|| Some(area_size.x - left? - right? - mar.l - mar.r))
            .unwrap_or(natural.x);
        let h = sz(child, "height", area_size.y)
            .or_else(|| Some(area_size.y - top? - bottom? - mar.t - mar.b))
            .unwrap_or(natural.y);
        let size = clamp_size(child, vec2(w, h), area_size);
        let x = left
            .map(|x| x + mar.l)
            .or_else(|| right.map(|x| area_size.x - x - size.x - mar.r))
            .unwrap_or(mar.l);
        let y = top
            .map(|y| y + mar.t)
            .or_else(|| bottom.map(|y| area_size.y - y - size.y - mar.b))
            .unwrap_or(mar.t);
        children.push(place(
            child,
            Rect::from_min_size(area.min + vec2(x, y), size),
        ));
    }
    // Preserve UXML paint order even with positions out of flow or a reversed direction.
    if absolute(n) || reverse || n.children.iter().any(absolute) {
        children.sort_by_key(|p| {
            n.children
                .iter()
                .position(|child| core::ptr::eq(child, p.node))
                .unwrap_or(usize::MAX)
        });
    }
    Placed {
        node: n,
        rect,
        children,
    }
}

struct Item<'a> {
    child: &'a Node,
    basis: f32,
    cross: f32,
    margin: Edges,
}

pub(super) fn position(area: Rect, point: Pos2, zoom: f32) -> Pos2 {
    area.min + point.to_vec2() * zoom
}
pub(super) fn screen(area: Rect, rect: Rect, zoom: f32) -> Rect {
    Rect::from_min_max(
        position(area, rect.min, zoom),
        position(area, rect.max, zoom),
    )
}

pub(super) fn color(value: &str) -> Option<egui::Color32> {
    let s = value.trim();
    let rgba = |r, g, b, a| egui::Color32::from_rgba_unmultiplied(r, g, b, a);
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        let pair = |i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
        let digit = |i| {
            u8::from_str_radix(hex.get(i..i + 1)?, 16)
                .ok()
                .map(|x| x * 17)
        };
        return match hex.len() {
            3 | 4 => Some(rgba(
                digit(0)?,
                digit(1)?,
                digit(2)?,
                digit(3).unwrap_or(255),
            )),
            6 | 8 => Some(rgba(pair(0)?, pair(2)?, pair(4)?, pair(6).unwrap_or(255))),
            _ => None,
        };
    }
    if let Some(list) = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut list = list.split(',').map(str::trim);
        let rgb = |s: &str| {
            if let Some(p) = s.strip_suffix('%') {
                Some((num(p)? * 2.55).round().clamp(0., 255.) as u8)
            } else {
                Some(num(s)?.round().clamp(0., 255.) as u8)
            }
        };
        let (r, g, b) = (rgb(list.next()?)?, rgb(list.next()?)?, rgb(list.next()?)?);
        let a = list
            .next()
            .map(|a| {
                if let Some(a) = a.strip_suffix('%') {
                    Some(num(a)? / 100.)
                } else {
                    num(a)
                }
            })
            .unwrap_or(Some(1.))?;
        return Some(rgba(r, g, b, (a * 255.).round().clamp(0., 255.) as u8));
    }
    Some(match s {
        "transparent" => egui::Color32::TRANSPARENT,
        "white" => egui::Color32::WHITE,
        "black" => egui::Color32::BLACK,
        "red" => egui::Color32::RED,
        "blue" => egui::Color32::BLUE,
        "green" => egui::Color32::from_rgb(0, 128, 0),
        "yellow" => egui::Color32::YELLOW,
        "magenta" => egui::Color32::from_rgb(255, 0, 255),
        "gray" | "grey" => egui::Color32::GRAY,
        _ => return None,
    })
}
