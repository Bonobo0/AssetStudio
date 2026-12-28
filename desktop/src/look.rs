//! Native CPU shader/lighting preview. Unity is never spawned.
use crate::looks::{self, LookDetails, LookEntry, LookKind, LookReferences};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path};

type Vec3 = [f32; 3];
const WHITE: Vec3 = [1.0; 3];
const BACK: Vec3 = [0.028, 0.037, 0.055];

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn neg(a: Vec3) -> Vec3 {
    scale(a, -1.0)
}
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    add(a, neg(b))
}
fn mul(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}
fn scale(a: Vec3, b: f32) -> Vec3 {
    [a[0] * b, a[1] * b, a[2] * b]
}
fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: Vec3) -> Vec3 {
    scale(a, 1.0 / dot(a, a).sqrt().max(0.00001))
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    add(scale(a, 1.0 - t), scale(b, t))
}
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a).max(0.0001)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn rotated(q: [f32; 4], v: Vec3) -> Vec3 {
    let t = scale(cross([q[0], q[1], q[2]], v), 2.0);
    add(v, add(scale(t, q[3]), cross([q[0], q[1], q[2]], t)))
}
fn radians(a: f32) -> f32 {
    a.to_radians()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShaderModel {
    ToonCharacter,
    ToonGhost,
    ToonSurface,
    Lambert,
    Unlit,
}
impl ShaderModel {
    fn label(self) -> &'static str {
        match self {
            Self::ToonCharacter => "Toon Character",
            Self::ToonGhost => "Toon Ghost",
            Self::ToonSurface => "Toon Surface",
            Self::Lambert => "Diffuse",
            Self::Unlit => "Unlit",
        }
    }
    fn from_source(source: &str) -> Option<Self> {
        let decl = source
            .lines()
            .find(|line| line.trim_start().starts_with("Shader \""))?;
        if decl.contains("Interlude/Toon Character") {
            Some(Self::ToonCharacter)
        } else if decl.contains("Interlude/Toon Ghost") {
            Some(Self::ToonGhost)
        } else if decl.contains("Interlude/Toon Surface") {
            Some(Self::ToonSurface)
        } else {
            None
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Material {
    pub model: ShaderModel,
    pub base: Vec3,
    pub shade: Vec3,
    pub rim: Vec3,
    pub emission: Vec3,
    pub threshold: f32,
    pub softness: f32,
    pub direct: f32,
    pub ambient: f32,
    pub max_light: f32,
    pub rim_strength: f32,
    pub rim_width: f32,
    pub spec_strength: f32,
    pub spec_size: f32,
    pub opacity: f32,
    pub rim_opacity: f32,
    pub outline: Vec3,
    pub outline_width: f32,
    pub outline_opacity: f32,
    pub tile_size: f32,
    pub blend_sharpness: f32,
    pub additional: f32,
}
impl Default for Material {
    fn default() -> Self {
        Self {
            model: ShaderModel::ToonCharacter,
            base: [0.45, 0.65, 0.94],
            shade: [0.86, 0.76, 0.84],
            rim: [1.0, 0.96, 0.9],
            emission: [0.0; 3],
            threshold: 0.05,
            softness: 0.05,
            direct: 0.72,
            ambient: 0.42,
            max_light: 1.0,
            rim_strength: 0.22,
            rim_width: 0.3,
            spec_strength: 0.0,
            spec_size: 0.95,
            opacity: 0.55,
            rim_opacity: 0.35,
            outline: [0.38, 0.26, 0.32],
            outline_width: 2.0,
            outline_opacity: 0.8,
            tile_size: 2.0,
            blend_sharpness: 6.0,
            additional: 0.9,
        }
    }
}
impl Material {
    fn property(&mut self, key: &str, raw: &str) {
        let color = || {
            if raw.trim_start().starts_with('{') {
                return vec_color(raw);
            }
            let rgb: Vec<f32> = raw
                .trim()
                .trim_matches(['(', ')'])
                .split(',')
                .filter_map(|s| finite(s.trim()))
                .collect();
            match rgb.as_slice() {
                [r, g, b, ..] => Some([*r, *g, *b]),
                _ => None,
            }
        };
        let f = || finite(raw.trim());
        macro_rules! set {
            ($field:ident,$parse:ident) => {
                if let Some(v) = $parse() {
                    self.$field = v;
                }
            };
        }
        match key {
            "_BaseColor" => set!(base, color),
            "_ShadeColor" => set!(shade, color),
            "_RimColor" => set!(rim, color),
            "_EmissionColor" => set!(emission, color),
            "_OutlineColor" => set!(outline, color),
            "_ShadeThreshold" => set!(threshold, f),
            "_ShadeSoftness" => set!(softness, f),
            "_DirectStrength" => set!(direct, f),
            "_AmbientStrength" => set!(ambient, f),
            "_AdditionalStrength" => set!(additional, f),
            "_MaxLight" => set!(max_light, f),
            "_RimStrength" => set!(rim_strength, f),
            "_RimWidth" => set!(rim_width, f),
            "_SpecStrength" => set!(spec_strength, f),
            "_SpecSize" => set!(spec_size, f),
            "_Opacity" => set!(opacity, f),
            "_RimOpacity" => set!(rim_opacity, f),
            "_OutlineOpacity" => set!(outline_opacity, f),
            "_OutlineWidth" => set!(outline_width, f),
            "_TileSize" => set!(tile_size, f),
            "_BlendSharpness" => set!(blend_sharpness, f),
            _ => {}
        }
    }
    pub fn from_shader(source: &str) -> Result<Self, String> {
        let model = ShaderModel::from_source(source)
            .ok_or_else(|| "지원하지 않는 셰이더 · 소스 열람만 가능".to_owned())?;
        let mut value = Self {
            model,
            ..Self::default()
        };
        let mut in_props = false;
        for line in source.lines() {
            let line = line.trim();
            if line == "Properties" {
                in_props = true;
                continue;
            }
            if !in_props {
                continue;
            }
            if line == "}" {
                break;
            }
            let Some((left, right)) = line.split_once('=') else {
                continue;
            };
            let Some((name, _)) = left
                .rsplit(']')
                .next()
                .and_then(|seg| seg.trim_start().split_once('('))
            else {
                continue;
            };
            value.property(name.trim(), right);
        }
        Ok(value)
    }
    pub fn apply_material(&mut self, source: &str) {
        for line in source.lines() {
            if let Some((key, value)) = line
                .trim()
                .strip_prefix("- _")
                .and_then(|s| s.split_once(':'))
            {
                self.property(&format!("_{key}"), value);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightKind {
    Directional,
    Point,
    Spot,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioLight {
    pub name: String,
    pub kind: LightKind,
    pub enabled: bool,
    pub direction: Vec3,
    pub position: Vec3,
    pub color: Vec3,
    pub intensity: f32,
    pub range: f32,
    pub outer_angle: f32,
    pub inner_angle: f32,
    pub shadow: bool,
}
impl Default for StudioLight {
    fn default() -> Self {
        Self {
            name: "Key Light".into(),
            kind: LightKind::Directional,
            enabled: true,
            direction: norm([0.55, -0.8, -0.6]),
            position: [-2.0, 3.0, 2.0],
            color: [1.0, 0.93, 0.82],
            intensity: 1.4,
            range: 10.0,
            outer_angle: 45.0,
            inner_angle: 27.0,
            shadow: true,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Rig {
    pub sky: Vec3,
    pub equator: Vec3,
    pub ground: Vec3,
    pub ambient: f32,
    pub flat: bool,
    pub lights: Vec<StudioLight>,
    pub skipped: usize,
}
impl Default for Rig {
    fn default() -> Self {
        Self {
            sky: [0.48, 0.56, 0.72],
            equator: [0.28, 0.35, 0.44],
            ground: [0.17, 0.19, 0.25],
            ambient: 0.9,
            flat: false,
            lights: vec![StudioLight::default()],
            skipped: 0,
        }
    }
}
fn finite(raw: &str) -> Option<f32> {
    raw.parse::<f32>().ok().filter(|f| f.is_finite())
}
fn keyed(raw: &str, k: &str) -> Option<f32> {
    raw.trim()
        .trim_matches(['{', '}'])
        .split(',')
        .filter_map(|s| s.split_once(':'))
        .find_map(|(key, value)| {
            if key.trim() == k {
                finite(value.trim())
            } else {
                None
            }
        })
}
fn vec_color(raw: &str) -> Option<Vec3> {
    Some([keyed(raw, "r")?, keyed(raw, "g")?, keyed(raw, "b")?])
}
fn vec_xyz(raw: &str) -> Option<Vec3> {
    Some([keyed(raw, "x")?, keyed(raw, "y")?, keyed(raw, "z")?])
}
fn value<'a>(doc: &'a str, key: &str) -> Option<&'a str> {
    doc.lines().find_map(|l| {
        l.strip_prefix("  ")
            .and_then(|l| l.strip_prefix(key))
            .and_then(|l| l.strip_prefix(':'))
            .map(str::trim)
    })
}
fn oid(raw: &str) -> Option<i64> {
    raw.trim()
        .trim_matches(['{', '}'])
        .split(',')
        .filter_map(|s| s.split_once(':'))
        .find_map(|(k, v)| {
            if k.trim() == "fileID" {
                v.trim().parse().ok()
            } else {
                None
            }
        })
}
#[derive(Clone, Copy)]
struct Transform {
    p: Vec3,
    q: [f32; 4],
    s: Vec3,
    parent: i64,
}
impl Default for Transform {
    fn default() -> Self {
        Self {
            p: [0.0; 3],
            q: [0.0, 0.0, 0.0, 1.0],
            s: WHITE,
            parent: 0,
        }
    }
}
fn transformation(d: &str) -> Transform {
    let raw = value(d, "m_LocalRotation").unwrap_or("");
    Transform {
        p: value(d, "m_LocalPosition")
            .and_then(vec_xyz)
            .unwrap_or([0.0; 3]),
        q: [
            keyed(raw, "x").unwrap_or(0.0),
            keyed(raw, "y").unwrap_or(0.0),
            keyed(raw, "z").unwrap_or(0.0),
            keyed(raw, "w").unwrap_or(1.0),
        ],
        s: value(d, "m_LocalScale").and_then(vec_xyz).unwrap_or(WHITE),
        parent: value(d, "m_Father").and_then(oid).unwrap_or(0),
    }
}
impl Rig {
    pub fn from_unity(source: &str) -> Result<Self, String> {
        if !source.trim_start().starts_with("%YAML") {
            return Err("Unity 텍스트 직렬화 장면/프리팹이 아닙니다.".into());
        }
        let mut rig = Self {
            lights: Vec::new(),
            ..Self::default()
        };
        let mut transforms = HashMap::<i64, Transform>::new();
        let mut objects = HashMap::<i64, i64>::new();
        let mut names = HashMap::<i64, (&str, bool)>::new();
        let mut lights = Vec::new();
        let mut has_rig = false;
        for doc in source.split("\n--- !u!").skip(1) {
            let Some((head, body)) = doc.split_once('\n') else {
                continue;
            };
            let mut pieces = head.split_whitespace();
            let class = pieces.next().unwrap_or("");
            let id = pieces
                .next()
                .and_then(|s| s.strip_prefix('&'))
                .and_then(|s| s.parse::<i64>().ok());
            match class {
                "104" => {
                    has_rig = true;
                    if let Some(c) = value(body, "m_AmbientSkyColor").and_then(vec_color) {
                        rig.sky = c;
                    }
                    if let Some(c) = value(body, "m_AmbientEquatorColor").and_then(vec_color) {
                        rig.equator = c;
                    }
                    if let Some(c) = value(body, "m_AmbientGroundColor").and_then(vec_color) {
                        rig.ground = c;
                    }
                    if let Some(f) = value(body, "m_AmbientIntensity").and_then(finite) {
                        rig.ambient = f;
                    }
                    rig.flat = value(body, "m_AmbientMode") == Some("3");
                }
                "1" => {
                    if let Some(id) = id {
                        names.insert(
                            id,
                            (
                                value(body, "m_Name").unwrap_or("Light"),
                                value(body, "m_IsActive") != Some("0"),
                            ),
                        );
                    }
                }
                "4" | "224" => {
                    if let Some(id) = id {
                        transforms.insert(id, transformation(body));
                        if let Some(go) = value(body, "m_GameObject").and_then(oid) {
                            objects.insert(go, id);
                        }
                    }
                }
                "108" => {
                    has_rig = true;
                    lights.push(body);
                }
                _ => {}
            }
        }
        if !has_rig {
            return Err("씬에 직렬화된 Light / RenderSettings가 없습니다.".into());
        }
        for body in lights {
            let kind = match value(body, "m_Type") {
                Some("0") => LightKind::Spot,
                Some("1") => LightKind::Directional,
                Some("2") => LightKind::Point,
                _ => {
                    rig.skipped += 1;
                    continue;
                }
            };
            if rig.lights.len() >= 32 {
                rig.skipped += 1;
                continue;
            }
            let go = value(body, "m_GameObject").and_then(oid).unwrap_or(0);
            let (name, mut active) = names.get(&go).copied().unwrap_or(("Light", true));
            let mut position = [0.0; 3];
            let mut direction = [0.0, 0.0, 1.0];
            let mut next = objects.get(&go).copied().unwrap_or(0);
            for _ in 0..64 {
                let Some(t) = transforms.get(&next) else {
                    break;
                };
                position = add(t.p, rotated(t.q, mul(t.s, position)));
                direction = rotated(t.q, direction);
                if let Some(p) = objects
                    .iter()
                    .find_map(|(g, id)| (*id == next).then_some(*g))
                {
                    active &= names.get(&p).map(|v| v.1).unwrap_or(true);
                }
                if t.parent == next {
                    break;
                }
                next = t.parent;
            }
            rig.lights.push(StudioLight {
                name: name.to_owned(),
                kind,
                enabled: active && value(body, "m_Enabled") != Some("0"),
                direction: norm(direction),
                position,
                color: value(body, "m_Color").and_then(vec_color).unwrap_or(WHITE),
                intensity: value(body, "m_Intensity").and_then(finite).unwrap_or(1.0),
                range: value(body, "m_Range").and_then(finite).unwrap_or(10.0),
                outer_angle: value(body, "m_SpotAngle").and_then(finite).unwrap_or(30.0),
                inner_angle: value(body, "m_InnerSpotAngle")
                    .and_then(finite)
                    .unwrap_or(21.0),
                shadow: body.split_once("  m_Shadows:").is_some_and(|(_, s)| {
                    s.lines().skip(1).take(2).any(|l| {
                        l.trim_start().starts_with("m_Type:") && !l.trim_end().ends_with(": 0")
                    })
                }),
            });
        }
        Ok(rig)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LookPreset {
    pub version: u32,
    pub material: Material,
    pub rig: Rig,
    pub azimuth: f32,
    pub post: crate::postfx::PostFx,
}
impl Default for LookPreset {
    fn default() -> Self {
        Self {
            version: 1,
            material: Material::default(),
            rig: Rig::default(),
            azimuth: 0.0,
            post: Default::default(),
        }
    }
}

/// Linear preview-only illumination shared with the native particle viewport.
/// Call only for particles whose material is lit.
pub fn sample_particle_lighting(rig: &Rig, p: Vec3, normal: Vec3) -> Vec3 {
    let n = norm(normal);
    let ambient = if rig.flat {
        rig.sky
    } else if n[1] >= 0.0 {
        mix(rig.equator, rig.sky, n[1])
    } else {
        mix(rig.equator, rig.ground, -n[1])
    };
    let mut total = scale(ambient, rig.ambient * 0.6);
    for l in rig
        .lights
        .iter()
        .take(32)
        .filter(|l| l.enabled && l.intensity > 0.0)
    {
        let (d, mut w) = if l.kind == LightKind::Directional {
            (neg(norm(l.direction)), 1.0)
        } else {
            let offset = sub(l.position, p);
            let distance = dot(offset, offset).sqrt().max(0.001);
            let x = distance / l.range.max(0.001);
            if x >= 1.0 {
                continue;
            }
            (
                scale(offset, 1.0 / distance),
                (1.0 - x * x).powi(2) / (1.0 + 0.28 * distance * distance),
            )
        };
        if l.kind == LightKind::Spot {
            w *= smooth(
                radians(l.outer_angle.max(0.1) * 0.5).cos(),
                radians(l.inner_angle.min(l.outer_angle) * 0.5).cos(),
                dot(neg(d), norm(l.direction)),
            );
        }
        total = add(
            total,
            scale(
                l.color,
                (0.25 + 0.75 * dot(n, d).max(0.0)) * l.intensity * w,
            ),
        );
    }
    total.map(|v| v.clamp(0.0, 2.0))
}
fn object_hit(origin: Vec3, ray: Vec3, r: f32) -> Option<f32> {
    let b = dot(origin, ray);
    let h = b * b - dot(origin, origin) + r * r;
    if h < 0.0 {
        return None;
    }
    let t = -b - h.sqrt();
    (t > 0.0001).then_some(t)
}
fn preview_shadow(p: Vec3, light: Vec3, max: f32) -> f32 {
    if object_hit(add(p, scale(light, 0.003)), light, 0.9).is_some_and(|t| t < max) {
        0.18
    } else {
        1.0
    }
}
fn illumination(p: Vec3, n: Vec3, view: Vec3, mat: &Material, rig: &Rig, ground: bool) -> Vec3 {
    let mix_ambient = if rig.flat {
        rig.sky
    } else if n[1] >= 0.0 {
        mix(rig.equator, rig.sky, n[1])
    } else {
        mix(rig.equator, rig.ground, -n[1])
    };
    let mut out = scale(mix_ambient, rig.ambient * mat.ambient);
    let mut rim = scale(
        mat.rim,
        (1.0 - smooth(0.0, mat.rim_width, dot(n, view).max(0.0))) * mat.rim_strength,
    );
    if ground {
        rim = [0.0; 3];
    }
    for l in rig
        .lights
        .iter()
        .take(32)
        .filter(|l| l.enabled && l.intensity > 0.0)
    {
        let (d, mut attenuation, max) = if l.kind == LightKind::Directional {
            (neg(norm(l.direction)), 1.0, f32::INFINITY)
        } else {
            let s = sub(l.position, p);
            let r = dot(s, s).sqrt().max(0.001);
            let x = r / l.range.max(0.001);
            if x >= 1.0 {
                continue;
            }
            (
                scale(s, 1.0 / r),
                (1.0 - x * x).powi(2) / (1.0 + 0.28 * r * r),
                r,
            )
        };
        if l.kind == LightKind::Spot {
            attenuation *= smooth(
                radians(l.outer_angle.max(0.1) * 0.5).cos(),
                radians(l.inner_angle.min(l.outer_angle) * 0.5).cos(),
                dot(neg(d), norm(l.direction)),
            );
        }
        if ground && l.shadow {
            attenuation *= preview_shadow(p, d, max);
        }
        let nd = dot(n, d);
        let cel = if ground || mat.model == ShaderModel::Lambert {
            nd.max(0.0)
        } else {
            smooth(
                mat.threshold - mat.softness,
                mat.threshold + mat.softness,
                nd,
            )
        };
        let direct = if l.kind == LightKind::Directional {
            mat.direct
        } else {
            mat.direct * mat.additional
        };
        let half = norm(add(view, d));
        let spec = if ground {
            0.0
        } else {
            smooth(mat.spec_size, mat.spec_size + 0.035, dot(half, n)) * mat.spec_strength * cel
        };
        let tint = if ground || mat.model == ShaderModel::Lambert {
            WHITE
        } else {
            mix(mat.shade, WHITE, cel)
        };
        out = add(
            out,
            scale(
                mul(l.color, tint),
                l.intensity * attenuation * (cel * direct + spec),
            ),
        );
    }
    out = out.map(|v| v.min(mat.max_light.max(0.01)));
    let mut albedo = mat.base;
    if ground {
        let k = ((p[0] * 1.8).floor() as i32 + (p[2] * 1.8).floor() as i32).rem_euclid(2);
        albedo = if k == 0 {
            [0.21, 0.23, 0.29]
        } else {
            [0.15, 0.18, 0.22]
        };
    } else if mat.model == ShaderModel::ToonSurface {
        let q = scale(p, 2.0 / mat.tile_size.max(0.04));
        let check = |a: f32, b: f32| {
            if ((a.floor() as i32) + (b.floor() as i32)).rem_euclid(2) == 0 {
                1.0
            } else {
                0.58
            }
        };
        let w = n.map(|v| v.abs().powf(mat.blend_sharpness.clamp(1.0, 16.0)));
        let v = (w[0] * check(q[1], q[2]) + w[1] * check(q[0], q[2]) + w[2] * check(q[0], q[1]))
            / (w[0] + w[1] + w[2]).max(0.000001);
        albedo = scale(albedo, v);
    }
    if !ground && mat.model == ShaderModel::Unlit {
        return add(albedo, mat.emission);
    }
    add(
        add(mul(albedo, out), rim),
        if ground { [0.0; 3] } else { mat.emission },
    )
}
fn pixel(x: f32, y: f32, preset: &LookPreset) -> Vec3 {
    let a = radians(preset.azimuth);
    let eye = [a.sin() * 3.8, 0.43, a.cos() * 3.8];
    let forward = norm(neg(eye));
    let side = norm(cross(forward, [0.0, 1.0, 0.0]));
    let up = cross(side, forward);
    let ray = norm(add(
        forward,
        add(scale(side, x * 0.43), scale(up, y * 0.43)),
    ));
    let floor = (-0.91 - eye[1]) / ray[1];
    let floor_color = if ray[1] < -0.01 && floor > 0.0 && floor < 14.0 {
        let p = add(eye, scale(ray, floor));
        mix(
            illumination(
                p,
                [0.0, 1.0, 0.0],
                neg(ray),
                &preset.material,
                &preset.rig,
                true,
            ),
            BACK,
            smooth(5.0, 14.0, floor) * 0.85,
        )
    } else {
        add(BACK, scale([0.017, 0.024, 0.037], y.clamp(0.0, 1.0)))
    };
    let m = &preset.material;
    if let Some(depth) = object_hit(eye, ray, 0.9) {
        let p = add(eye, scale(ray, depth));
        let n = norm(p);
        let view = neg(ray);
        let c = illumination(p, n, view, m, &preset.rig, false);
        if m.model == ShaderModel::ToonGhost {
            mix(
                floor_color,
                c,
                (m.opacity + (1.0 - dot(n, view).max(0.0)).powi(2) * m.rim_opacity).clamp(0.0, 1.0),
            )
        } else {
            c
        }
    } else if m.outline_width > 0.0
        && matches!(
            m.model,
            ShaderModel::ToonCharacter | ShaderModel::ToonGhost | ShaderModel::ToonSurface
        )
        && object_hit(eye, ray, 0.9 + m.outline_width * 0.009).is_some()
    {
        mix(
            floor_color,
            mul(m.outline, m.base),
            if m.model == ShaderModel::ToonGhost {
                m.outline_opacity.clamp(0.0, 1.0)
            } else {
                1.0
            },
        )
    } else {
        floor_color
    }
}
pub fn render_rgba(preset: &LookPreset, w: usize, h: usize) -> Vec<u8> {
    if w == 0 || h == 0 || w > 2048 || h > 2048 {
        return vec![];
    }
    let mut hdr = Vec::with_capacity(w * h);
    let aspect = w as f32 / h as f32;
    for y in 0..h {
        for x in 0..w {
            hdr.push(pixel(
                (2.0 * (x as f32 + 0.5) / w as f32 - 1.0) * aspect,
                1.0 - 2.0 * (y as f32 + 0.5) / h as f32,
                preset,
            ));
        }
    }
    crate::postfx::finish_rgba(&hdr, w, h, &preset.post)
}

#[derive(Default)]
pub struct LookStudio {
    pub preset: LookPreset,
    last_path: Option<std::path::PathBuf>,
    edited_preview: bool,
    source: String,
    note: String,
    texture: Option<egui::TextureHandle>,
    last_post: Option<crate::postfx::PostFx>,
    light: usize,
    entry: Option<LookEntry>,
    details: Option<LookDetails>,
    refs: Option<LookReferences>,
}
impl LookStudio {
    pub fn loaded_path(&self) -> Option<&Path> {
        self.last_path.as_deref()
    }

    pub fn dirty_at(&self, path: &Path) -> bool {
        self.last_path.as_deref() == Some(path) && self.dirty()
    }
    fn dirty(&self) -> bool {
        self.edited_preview
            || self.details.as_ref().is_some_and(|details| {
                details
                    .objects
                    .iter()
                    .flat_map(|object| &object.edits)
                    .any(|field| field.changed())
            })
    }

    fn clear_asset(&mut self) {
        self.last_path = None;
        self.edited_preview = false;
        self.source = String::new();
        self.note = String::new();
        self.entry = None;
        self.details = None;
        self.refs = None;
        self.texture = None;
        self.last_post = None;
    }

    pub fn suspend(&mut self) {
        // The shared look stays available to VFX; only asset-specific material
        // is released. A dirty inspector may remain, but never its texture.
        self.texture = None;
        if !self.dirty() {
            self.clear_asset();
        }
    }

    pub fn reload(&mut self) {
        self.clear_asset();
        let post = std::mem::take(&mut self.preset.post);
        self.preset = LookPreset {
            post,
            ..LookPreset::default()
        };
        self.texture = None;
    }

    pub fn focus(&mut self, root: &Path, path: Option<&Path>) {
        if self.last_path.as_deref() == path {
            return;
        }
        // All look previews use the same dimensions; overwrite the one texture
        // rather than discarding and recreating it for each selection.
        let texture = self.texture.take();
        self.clear_asset();
        self.texture = texture;
        self.last_path = path.map(Path::to_owned);
        if let Some(path) = path {
            match read_bounded(path) {
                Ok(source) => {
                    let mut profile_note = None;
                    let result = match path.extension().and_then(|s| s.to_str()).unwrap_or("") {
                        "shader" => {
                            Material::from_shader(&source).map(|m| self.preset.material = m)
                        }
                        "mat" => {
                            let material = material_shader(root, &source);
                            let exact_model = material.is_some();
                            self.preset.material = material.unwrap_or(Material {
                                model: ShaderModel::Lambert,
                                base: WHITE,
                                ..Material::default()
                            });
                            self.preset.material.apply_material(&source);
                            if exact_model {
                                Ok(())
                            } else {
                                Err("이 머티리얼은 Diffuse로 미리봅니다.".into())
                            }
                        }
                        "unity" | "prefab" => Rig::from_unity(&source).map(|r| self.preset.rig = r),
                        "json" => parse_preset(&source).map(|p| self.preset = p),
                        "asset" => match crate::postfx::profile(&source) {
                            Some(profile) => {
                                self.preset.post = profile.fx;
                                let applied = if profile.applied.is_empty() {
                                    "없음".into()
                                } else {
                                    profile.applied.join(", ")
                                };
                                profile_note = Some(format!(
                                    "Volume Profile · {applied} · 미지원 {}개",
                                    profile.unsupported
                                ));
                                Ok(())
                            }
                            None => Err("이 설정은 미리보기에 적용되지 않습니다.".into()),
                        },
                        _ => Err("이 유형은 소스 열람만 지원합니다.".to_owned()),
                    };
                    self.note = result.err().or(profile_note).unwrap_or_default();
                    if let Some(entry) = look_entry(root, path) {
                        if let Ok(details) = looks::inspect(root, &entry) {
                            self.details = Some(details);
                            self.entry = Some(entry);
                        }
                    }
                    if self
                        .details
                        .as_ref()
                        .and_then(|d| d.source.as_ref())
                        .is_none()
                    {
                        self.source = source;
                    }
                }
                Err(e) => self.note = e,
            }
        }
        self.light = 0;
    }
    fn paint(&mut self, ui: &egui::Ui, rect: egui::Rect, dirty: bool) {
        if self.texture.is_none() || dirty || self.last_post.as_ref() != Some(&self.preset.post) {
            self.last_post = Some(self.preset.post.clone());
            let rgba = render_rgba(&self.preset, 300, 180);
            let image = egui::ColorImage::from_rgba_unmultiplied([300, 180], &rgba);
            match &mut self.texture {
                Some(texture) => texture.set_partial([0, 0], image, egui::TextureOptions::LINEAR),
                None => {
                    self.texture = Some(ui.ctx().load_texture(
                        "studio.look.native",
                        image,
                        egui::TextureOptions::LINEAR,
                    ))
                }
            }
        }
        if let Some(t) = &self.texture {
            ui.painter().image(
                t.id(),
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                egui::Color32::WHITE,
            );
        }
    }
}
fn read_bounded(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(8 * 1024 * 1024 + 1);
    let mut contents = String::new();
    file.read_to_string(&mut contents)
        .map_err(|e| e.to_string())?;
    if contents.len() > 8 * 1024 * 1024 {
        return Err("미리보기 소스 크기가 8 MiB를 넘습니다.".into());
    }
    Ok(contents)
}
fn parse_preset(source: &str) -> Result<LookPreset, String> {
    let raw: serde_json::Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    if raw.get("version").and_then(|v| v.as_u64()) != Some(1)
        || raw.get("material").is_none()
        || raw.get("rig").is_none()
    {
        return Err("Game Assets Studio Look v1 형식이 아닙니다.".into());
    }
    let p: LookPreset = serde_json::from_value(raw).map_err(|e| e.to_string())?;
    if p.rig.lights.len() > 32 {
        return Err("광원은 최대 32개를 지원합니다.".into());
    }
    Ok(p)
}
pub fn save_preset(p: &LookPreset, path: &Path) -> Result<(), String> {
    use std::io::Write;
    let bytes = serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    if let Err(e) = file.write_all(&bytes) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(e.to_string());
    }
    Ok(())
}
pub fn load_preset(path: &Path) -> Result<LookPreset, String> {
    parse_preset(&read_bounded(path)?)
}

fn look_entry(root: &Path, path: &Path) -> Option<LookEntry> {
    let relative = path
        .canonicalize()
        .ok()?
        .strip_prefix(root.canonicalize().ok()?)
        .ok()?
        .to_path_buf();
    let suffix = relative.extension()?.to_str()?;
    let kind = match suffix {
        "shader" | "shadergraph" | "shadersubgraph" | "hlsl" | "cginc" | "compute" => {
            LookKind::Shader
        }
        "mat" => LookKind::Material,
        "unity" | "prefab" => LookKind::Scene,
        "asset" | "lighting" | "lightingdata" => LookKind::LightingAsset,
        _ => return None,
    };
    Some(LookEntry {
        name: relative.file_stem()?.to_string_lossy().into_owned(),
        relative_path: relative,
        kind,
    })
}
fn material_shader(root: &Path, source: &str) -> Option<Material> {
    let guid = value(source, "m_Shader")?
        .trim_matches(['{', '}'])
        .split(',')
        .filter_map(|s| s.split_once(':'))
        .find_map(|(k, v)| (k.trim() == "guid").then_some(v.trim()))?;
    if guid.len() != 32 || !guid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    // Unity Graphics URP shader .meta GUIDs; not a substitute for the actual HLSL.
    if guid == "0406db5a14f94604a8c57ccfbc9f3b46" {
        return Some(Material {
            model: ShaderModel::Unlit,
            base: WHITE,
            ..Material::default()
        });
    }
    if guid == "b7839dad95683814aa64166edc107ae2" {
        return Some(Material {
            model: ShaderModel::Lambert,
            base: WHITE,
            ..Material::default()
        });
    }
    let assets = crate::files::inside(root, "Assets").ok()?;
    for meta in crate::files::entries(&assets).filter(|p| {
        p.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".shader.meta")
        })
    }) {
        if crate::files::guid_from_meta(&meta).as_deref() == Some(guid) {
            let shader = meta.with_extension("");
            return Material::from_shader(&read_bounded(&shader).ok()?).ok();
        }
    }
    None
}
pub fn ui(
    ui: &mut egui::Ui,
    state: &mut LookStudio,
    root: &Path,
    path: Option<&Path>,
    export_dir: Option<&Path>,
    protected: &[std::path::PathBuf],
) {
    state.focus(root, path);
    if !state.note.is_empty() {
        ui.label(&state.note);
    }
    let width = ui.available_width().clamp(1., 660.);
    let (preview, response) =
        ui.allocate_exact_size(egui::vec2(width, width * 0.6), egui::Sense::hover());
    response.on_hover_text("룩 미리보기 · Unity 렌더링과 다를 수 있음");
    let mut changed = crate::postfx::controls(ui, &mut state.preset.post);
    ui.horizontal_wrapped(|ui| {
        if ui.button("프리셋 가져오기…").clicked() {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("Look preset", &["json"])
                .pick_file()
            {
                match load_preset(&p) {
                    Ok(value) => {
                        state.preset = value;
                        state.note.clear();
                        changed = true;
                    }
                    Err(e) => state.note = e,
                }
            }
        }
        if ui.button("프리셋 내보내기…").clicked() {
            let mut dialog = rfd::FileDialog::new()
                .add_filter("Look preset", &["json"])
                .set_file_name("look-studio.json");
            if let Some(dir) = export_dir {
                dialog = dialog.set_directory(dir);
            }
            if let Some(p) = dialog.save_file() {
                state.note = match crate::files::outside_sources(&p, protected)
                    .and_then(|()| save_preset(&state.preset, &p))
                {
                    Ok(()) => format!("저장: {}", p.display()),
                    Err(e) => e,
                };
            }
        }
        if ui.button("기본 조명").clicked() {
            state.preset.rig = Rig::default();
            changed = true;
        }
    });
    egui::CollapsingHeader::new("셰이더 / 머티리얼")
        .default_open(false)
        .show(ui, |ui| {
            let m = &mut state.preset.material;
            egui::ComboBox::from_id_salt("look.shader")
                .selected_text(m.model.label())
                .show_ui(ui, |ui| {
                    for p in [
                        ShaderModel::ToonCharacter,
                        ShaderModel::ToonGhost,
                        ShaderModel::ToonSurface,
                        ShaderModel::Lambert,
                        ShaderModel::Unlit,
                    ] {
                        changed |= ui.selectable_value(&mut m.model, p, p.label()).changed();
                    }
                });
            ui.horizontal(|ui| {
                ui.label("베이스");
                changed |= ui.color_edit_button_rgb(&mut m.base).changed();
                ui.label("그림자 틴트");
                changed |= ui.color_edit_button_rgb(&mut m.shade).changed();
                ui.label("림");
                changed |= ui.color_edit_button_rgb(&mut m.rim).changed();
                ui.label("발광");
                changed |= ui.color_edit_button_rgb(&mut m.emission).changed();
            });
            changed |= ui
                .add(egui::Slider::new(&mut m.threshold, -1.0..=1.0).text("명암 경계"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut m.softness, 0.001..=0.5).text("명암 부드러움"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut m.direct, 0.0..=2.0).text("직접광"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut m.ambient, 0.0..=2.0).text("주변광 반영"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut m.rim_strength, 0.0..=1.0).text("림 라이트 강도"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut m.rim_width, 0.01..=1.0).text("림 너비"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut m.spec_strength, 0.0..=1.0).text("광택"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut m.outline_width, 0.0..=6.0).text("외곽선"))
                .changed();
            if m.model == ShaderModel::ToonGhost {
                changed |= ui
                    .add(egui::Slider::new(&mut m.opacity, 0.0..=1.0).text("불투명도"))
                    .changed();
                changed |= ui
                    .add(egui::Slider::new(&mut m.rim_opacity, 0.0..=1.0).text("림 불투명도"))
                    .changed();
            } else if m.model == ShaderModel::ToonSurface {
                changed |= ui
                    .add(egui::Slider::new(&mut m.tile_size, 0.05..=6.0).text("테스트 타일 크기"))
                    .changed();
                changed |= ui
                    .add(egui::Slider::new(&mut m.blend_sharpness, 1.0..=16.0).text("투영 선명도"))
                    .changed();
            }
        });
    egui::CollapsingHeader::new("조명 / 주변광")
        .default_open(false)
        .show(ui, |ui| {
            let rig = &mut state.preset.rig;
            ui.horizontal(|ui| {
                ui.label("하늘");
                changed |= ui.color_edit_button_rgb(&mut rig.sky).changed();
                ui.label("수평");
                changed |= ui.color_edit_button_rgb(&mut rig.equator).changed();
                ui.label("지면");
                changed |= ui.color_edit_button_rgb(&mut rig.ground).changed();
                changed |= ui.checkbox(&mut rig.flat, "단색").changed();
            });
            changed |= ui
                .add(egui::Slider::new(&mut rig.ambient, 0.0..=3.0).text("주변광 강도"))
                .changed();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(rig.lights.len() < 32, egui::Button::new("광원 추가"))
                    .clicked()
                {
                    state.light = rig.lights.len();
                    rig.lights.push(StudioLight {
                        name: format!("Light {}", state.light + 1),
                        ..StudioLight::default()
                    });
                    changed = true;
                }
                if ui
                    .add_enabled(!rig.lights.is_empty(), egui::Button::new("선택 삭제"))
                    .clicked()
                {
                    rig.lights.remove(state.light.min(rig.lights.len() - 1));
                    state.light = state.light.saturating_sub(1);
                    changed = true;
                }
            });
            if rig.skipped > 0 {
                ui.small(format!("미리보기에서 생략된 광원 {}개", rig.skipped));
            }
            if !rig.lights.is_empty() {
                state.light = state.light.min(rig.lights.len() - 1);
                egui::ComboBox::from_id_salt("look.light")
                    .selected_text(&rig.lights[state.light].name)
                    .show_ui(ui, |ui| {
                        for (i, l) in rig.lights.iter().enumerate() {
                            ui.selectable_value(&mut state.light, i, &l.name);
                        }
                    });
                let l = &mut rig.lights[state.light];
                changed |= ui.checkbox(&mut l.enabled, "활성").changed();
                changed |= ui.checkbox(&mut l.shadow, "미리보기 그림자").changed();
                changed |= ui.text_edit_singleline(&mut l.name).changed();
                egui::ComboBox::from_id_salt("look.light.kind")
                    .selected_text(format!("{:?}", l.kind))
                    .show_ui(ui, |ui| {
                        for k in [LightKind::Directional, LightKind::Point, LightKind::Spot] {
                            changed |= ui
                                .selectable_value(&mut l.kind, k, format!("{k:?}"))
                                .changed();
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label("색상");
                    changed |= ui.color_edit_button_rgb(&mut l.color).changed();
                });
                changed |= ui
                    .add(egui::Slider::new(&mut l.intensity, 0.0..=12.0).text("강도"))
                    .changed();
                if l.kind != LightKind::Directional {
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut l.range)
                                .speed(0.1)
                                .prefix("범위 "),
                        )
                        .changed();
                    ui.horizontal(|ui| {
                        for (x, k) in l.position.iter_mut().zip(["X ", "Y ", "Z "]) {
                            changed |= ui
                                .add(egui::DragValue::new(x).speed(0.05).prefix(k))
                                .changed();
                        }
                    });
                }
                if l.kind != LightKind::Point {
                    ui.horizontal(|ui| {
                        for (x, k) in l.direction.iter_mut().zip(["방향 X ", "Y ", "Z "]) {
                            changed |= ui
                                .add(egui::DragValue::new(x).speed(0.025).prefix(k))
                                .changed();
                        }
                    });
                }
                if l.kind == LightKind::Spot {
                    changed |= ui
                        .add(egui::Slider::new(&mut l.inner_angle, 0.1..=170.0).text("내부 각"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut l.outer_angle, 0.2..=179.0).text("외부 각"))
                        .changed();
                }
            }
        });
    ui.horizontal(|ui| {
        ui.label("카메라 회전");
        ui.spacing_mut().slider_width = 240.;
        changed |= ui
            .add(egui::Slider::new(&mut state.preset.azimuth, -180.0..=180.0).suffix("°"))
            .changed();
    });
    state.edited_preview |= changed;
    state.paint(ui, preview, changed);
    if let (Some(entry), Some(details)) = (&state.entry, &mut state.details) {
        egui::CollapsingHeader::new("Unity 속성").show(ui, |ui| {
            for (key, val) in &details.summary {
                ui.small(format!("{key}: {val}"));
            }
            for include in details.includes.iter().take(16) {
                ui.small(format!("#include {include}"));
            }
            for (idx, obj) in details.objects.iter_mut().take(40).enumerate() {
                ui.push_id(idx, |ui| {
                    egui::CollapsingHeader::new(&obj.name)
                        .id_salt("look-object")
                        .show(ui, |ui| {
                            for (key, val) in &obj.fields {
                                ui.small(format!("{key}: {val}"));
                            }
                            for edit in &mut obj.edits {
                                ui.horizontal(|ui| {
                                    ui.label(&edit.label);
                                    ui.text_edit_singleline(&mut edit.value);
                                    if !edit.valid() {
                                        ui.colored_label(
                                            ui.visuals().error_fg_color,
                                            "형식 또는 범위 확인",
                                        );
                                    }
                                });
                            }
                        })
                });
            }
            ui.horizontal(|ui| {
                if ui.button("참조 찾기").clicked() {
                    match looks::references(root, entry, details) {
                        Ok(r) => state.refs = Some(r),
                        Err(e) => state.note = e,
                    }
                }
                if ui.button("미리보기에 적용").clicked() {
                    let result =
                        looks::rendered_source(details).and_then(|source| match entry.kind {
                            LookKind::Material => {
                                state.preset.material.apply_material(&source);
                                Ok(())
                            }
                            LookKind::Scene => {
                                Rig::from_unity(&source).map(|r| state.preset.rig = r)
                            }
                            _ => Err("이 유형은 미리보기에 적용할 수 없습니다.".into()),
                        });
                    state.note = match result {
                        Ok(()) => {
                            state.last_post = None;
                            "적용 완료".into()
                        }
                        Err(e) => e,
                    };
                }
                if ui.button("사본 내보내기…").clicked() {
                    let filename = entry
                        .relative_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let mut dialog =
                        rfd::FileDialog::new().set_file_name(format!("Edited-{filename}"));
                    if let Some(dir) = export_dir {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(p) = dialog.save_file() {
                        state.note = match crate::files::outside_sources(&p, protected)
                            .and_then(|()| looks::rendered_source(details))
                            .and_then(|s| looks::export_copy(&p, &s))
                        {
                            Ok(()) => format!("저장: {}", p.display()),
                            Err(e) => e,
                        };
                    }
                }
            });
            if let Some(r) = &state.refs {
                ui.small(format!(
                    "참조 {} · 미해결 {} · 사용처 {}",
                    r.resolved.len(),
                    r.unresolved.len(),
                    r.used_by.len()
                ));
                for (_, p) in r.resolved.iter().take(20) {
                    ui.label(p.display().to_string());
                }
                for p in r.used_by.iter().take(20) {
                    ui.label(format!("사용처: {}", p.display()));
                }
            }
        });
    }
    let source = state
        .details
        .as_ref()
        .and_then(|d| d.source.as_deref())
        .unwrap_or(&state.source);
    if !source.is_empty() {
        egui::CollapsingHeader::new("원본 소스").show(ui, |ui| {
            egui::ScrollArea::both()
                .id_salt("look.source")
                .max_height(240.0)
                .show(ui, |ui| {
                    let cap = source
                        .char_indices()
                        .nth(65536)
                        .map(|(i, _)| i)
                        .unwrap_or(source.len());
                    ui.label(egui::RichText::new(&source[..cap]).monospace());
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_known_shader_model_parameters_and_rejects_unknown() {
        let m=Material::from_shader("Shader \"Interlude/Toon Ghost\"\n{\nProperties\n{\n[HDR] _EmissionColor (\"E\", Color) = (0.4, 0.2, 0, 1)\n_Opacity (\"Opacity\", Range(0,1)) = 0.31\n}\n}").unwrap();
        assert_eq!(m.model, ShaderModel::ToonGhost);
        assert_eq!(m.opacity, 0.31);
        assert_eq!(m.emission, [0.4, 0.2, 0.0]);
        assert!(Material::from_shader("Shader \"Other/Shader\" {}").is_err());
    }
    #[test]
    fn point_light_parses_transform_and_parent_position() {
        let src = "%YAML 1.1\n--- !u!4 &99\nTransform:\n  m_LocalPosition: {x: 2, y: 0, z: 0}\n--- !u!4 &10\nTransform:\n  m_GameObject: {fileID: 1}\n  m_LocalPosition: {x: 0, y: 3, z: 2}\n  m_Father: {fileID: 99}\n--- !u!108 &9\nLight:\n  m_GameObject: {fileID: 1}\n  m_Enabled: 1\n  m_Type: 2\n  m_Color: {r: 0.7, g: 0.5, b: 0.3, a: 1}\n  m_Intensity: 2\n  m_Range: 5\n";
        let rig = Rig::from_unity(src).unwrap();
        assert_eq!(rig.lights[0].kind, LightKind::Point);
        assert_eq!(rig.lights[0].position, [2.0, 3.0, 2.0]);
        assert_eq!(rig.lights[0].range, 5.0);
    }
    #[test]
    fn local_material_guid_resolves_shader_in_arbitrary_asset_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let folder = root.join("Assets/Arbitrary/Art");
        std::fs::create_dir_all(&folder).unwrap();
        for (name, model) in [
            ("Toon Character", ShaderModel::ToonCharacter),
            ("Toon Ghost", ShaderModel::ToonGhost),
            ("Toon Surface", ShaderModel::ToonSurface),
        ] {
            let raw = format!("Shader \"Interlude/{name}\" {{ }}");
            let m = Material::from_shader(&raw).unwrap();
            assert_eq!(m.model, model);
        }
        std::fs::write(
            folder.join("Renamed.shader"),
            "Shader \"Interlude/Toon Ghost\" {}",
        )
        .unwrap();
        std::fs::write(
            folder.join("Renamed.shader.meta"),
            "guid: 44444444444444444444444444444444\n",
        )
        .unwrap();
        let ghost = "Material:\n  m_Shader: {fileID: 4800000, guid: 44444444444444444444444444444444, type: 3}\n";
        assert_eq!(
            material_shader(&root, ghost).unwrap().model,
            ShaderModel::ToonGhost
        );
        let particle = "Material:\n  m_Shader: {fileID: 4800000, guid: 0406db5a14f94604a8c57ccfbc9f3b46, type: 3}\n";
        assert_eq!(
            material_shader(&root, particle).unwrap().model,
            ShaderModel::Unlit
        );
        let mut rig = Rig::default();
        let lit = sample_particle_lighting(&rig, [0.0; 3], [0.0, 0.0, 1.0]);
        rig.lights[0].enabled = false;
        assert_ne!(
            lit,
            sample_particle_lighting(&rig, [0.0; 3], [0.0, 0.0, 1.0])
        );
    }
    #[test]
    fn spotlight_cone_and_point_range_limit_direct_lighting() {
        let mut rig = Rig {
            ambient: 0.0,
            lights: vec![StudioLight {
                kind: LightKind::Spot,
                position: [0.0, 0.0, 2.0],
                direction: [0.0, 0.0, -1.0],
                range: 4.0,
                outer_angle: 40.0,
                inner_angle: 25.0,
                ..StudioLight::default()
            }],
            ..Rig::default()
        };
        let facing = [0.0, 0.0, 1.0];
        assert!(sample_particle_lighting(&rig, [0.0, 0.0, 0.0], facing)[0] > 0.1);
        assert_eq!(
            sample_particle_lighting(&rig, [2.0, 0.0, 0.0], facing),
            [0.0; 3]
        );
        rig.lights[0].kind = LightKind::Point;
        assert!(sample_particle_lighting(&rig, [2.0, 0.0, 0.0], facing)[0] > 0.0);
        assert_eq!(
            sample_particle_lighting(&rig, [0.0, 0.0, -5.0], facing),
            [0.0; 3]
        );
    }
    #[test]
    fn preset_roundtrip_and_refuse_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("look.json");
        let original = LookPreset::default();
        save_preset(&original, &file).unwrap();
        let loaded = load_preset(&file).unwrap();
        assert_eq!(original.material.model, loaded.material.model);
        assert!(save_preset(&original, &file).is_err());
        assert!(parse_preset("{}").is_err());
    }
    #[test]
    fn native_frame_is_deterministic_and_reacts_to_light_and_shader_edits() {
        let mut p = LookPreset::default();
        let a = render_rgba(&p, 64, 48);
        assert_eq!(a.len(), 64 * 48 * 4);
        assert_eq!(a, render_rgba(&p, 64, 48));
        p.rig.lights[0].enabled = false;
        let b = render_rgba(&p, 64, 48);
        assert_ne!(a, b);
        p.material.model = ShaderModel::ToonGhost;
        assert_ne!(b, render_rgba(&p, 64, 48));
        assert!(render_rgba(&p, 4096, 4096).is_empty());
    }
}
