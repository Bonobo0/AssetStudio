use super::{document::RenderNode, layout::num};
use eframe::egui::{Rect, Vec2, pos2};

/// Rectangles and UVs for a USS texture's 9-slice. Slice widths are in source
/// pixels; the optional scale and preview zoom control the destination widths.
/// Sprite import pixels-per-unit adjustments aren't applied to raw PNG textures.
pub(super) fn regions(
    node: &RenderNode,
    target: Rect,
    image: Vec2,
    zoom: f32,
) -> Option<[(Rect, Rect); 9]> {
    let [left, top, right, bottom] = ["left", "top", "right", "bottom"].map(|side| {
        num(node.prop(&format!("-unity-slice-{side}")))
            .unwrap_or(0.)
            .max(0.)
    });
    if left + top + right + bottom == 0. || image.x <= 0. || image.y <= 0. {
        return None;
    }
    let scale = num(node.prop("-unity-slice-scale")).unwrap_or(1.).max(0.) * zoom;
    let (x, u) = cuts(target.min.x, target.width(), image.x, left, right, scale);
    let (y, v) = cuts(target.min.y, target.height(), image.y, top, bottom, scale);
    Some(std::array::from_fn(|i| {
        let (row, col) = (i / 3, i % 3);
        (
            Rect::from_min_max(pos2(x[col], y[row]), pos2(x[col + 1], y[row + 1])),
            Rect::from_min_max(pos2(u[col], v[row]), pos2(u[col + 1], v[row + 1])),
        )
    }))
}

fn cuts(
    start: f32,
    target: f32,
    source: f32,
    first: f32,
    last: f32,
    scale: f32,
) -> ([f32; 4], [f32; 4]) {
    let source_cap = (source / (first + last).max(f32::EPSILON)).min(1.);
    let (first, last) = (first * source_cap, last * source_cap);
    let dest_cap = (target / ((first + last) * scale).max(f32::EPSILON)).min(1.) * scale;
    let end = start + target;
    let first_px = (start + first * dest_cap).min(end);
    let last_px = (end - last * dest_cap).max(first_px);
    let first_uv = (first / source).min(1.);
    let last_uv = (1. - last / source).max(first_uv);
    ([start, first_px, last_px, end], [0., first_uv, last_uv, 1.])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_studio::document::{self, Raw};
    use std::collections::BTreeMap;

    #[test]
    fn pack_cuts_keep_24_px_corners_and_preserve_texture_uvs() {
        let style = [
            ("-unity-slice-left", "48"),
            ("-unity-slice-right", "48"),
            ("-unity-slice-top", "24"),
            ("-unity-slice-bottom", "24"),
            ("-unity-slice-scale", "0.5px"),
        ]
        .into_iter()
        .map(|(k, v)| {
            (
                k.into(),
                document::Value {
                    value: v.into(),
                    owner: String::new(),
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
        let node = RenderNode {
            id: Default::default(),
            raw: Raw::default(),
            style,
            children: Vec::new(),
        };
        let bounds = Rect::from_min_max(pos2(10., 20.), pos2(410., 120.));
        let patches = regions(&node, bounds, Vec2::new(256., 128.), 1.).unwrap();
        assert_eq!(patches[0].0.size(), Vec2::new(24., 12.));
        assert_eq!(patches[0].1.size(), Vec2::new(48. / 256., 24. / 128.));
        assert_eq!(patches[4].0.size(), Vec2::new(352., 76.));
        let tiny = regions(
            &node,
            Rect::from_min_size(pos2(0., 0.), Vec2::new(8., 4.)),
            Vec2::new(12., 8.),
            1.,
        )
        .unwrap();
        assert!(tiny.iter().all(|(dst, uv)| dst.width() >= 0.
            && dst.height() >= 0.
            && uv.width() >= 0.
            && uv.height() >= 0.));
    }
}
