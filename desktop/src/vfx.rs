//! Native Unity particle preview. A deterministic, independent reimplementation
//! of the commonly serialized Shuriken settings, not an invocation of Unity.
use crate::look::{Rig, sample_particle_lighting};
use crate::looks::{self, LookDetails, LookEntry, LookKind, Scope, YDoc};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2, pos2, vec2};
use std::collections::{BTreeSet, HashMap};
use std::f32::consts::{PI, TAU};
use std::fs;
use std::ops::{Add, Mul, Sub};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

const MAX_BIRTHS: usize = 30_000;
const MAX_DRAWN: usize = 1_800;
const MAX_TIMELINE: f32 = 30.0;
type Rgba = [f32; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct V3(f32, f32, f32);
impl Add for V3 {
    type Output = Self;
    fn add(self, r: Self) -> Self {
        Self(self.0 + r.0, self.1 + r.1, self.2 + r.2)
    }
}
impl Sub for V3 {
    type Output = Self;
    fn sub(self, r: Self) -> Self {
        self + r * -1.
    }
}
impl Mul<f32> for V3 {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        Self(self.0 * s, self.1 * s, self.2 * s)
    }
}
impl V3 {
    const ONE: Self = Self(1., 1., 1.);
    const Z: Self = Self(0., 0., 1.);
    fn dot(self, r: Self) -> f32 {
        self.0 * r.0 + self.1 * r.1 + self.2 * r.2
    }
    fn cross(self, r: Self) -> Self {
        Self(
            self.1 * r.2 - self.2 * r.1,
            self.2 * r.0 - self.0 * r.2,
            self.0 * r.1 - self.1 * r.0,
        )
    }
    fn component_mul(self, r: Self) -> Self {
        Self(self.0 * r.0, self.1 * r.1, self.2 * r.2)
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn norm(self) -> Self {
        let len = self.len();
        if len > 1e-6 {
            self * (1. / len)
        } else {
            Self::Z
        }
    }
    fn array(self) -> [f32; 3] {
        [self.0, self.1, self.2]
    }
}
#[derive(Clone, Copy, Debug)]
struct Q(f32, f32, f32, f32);
impl Default for Q {
    fn default() -> Self {
        Self(0., 0., 0., 1.)
    }
}
impl Q {
    fn rotate(self, v: V3) -> V3 {
        let xyz = V3(self.0, self.1, self.2);
        let twice = xyz.cross(v) * 2.;
        v + twice * self.3 + xyz.cross(twice)
    }
    fn mul(self, r: Self) -> Self {
        Self(
            self.3 * r.0 + self.0 * r.3 + self.1 * r.2 - self.2 * r.1,
            self.3 * r.1 - self.0 * r.2 + self.1 * r.3 + self.2 * r.0,
            self.3 * r.2 + self.0 * r.1 - self.1 * r.0 + self.2 * r.3,
            self.3 * r.3 - self.0 * r.0 - self.1 * r.1 - self.2 * r.2,
        )
    }
    fn euler(d: V3) -> Self {
        let (x, cx) = (d.0 * PI / 360.).sin_cos();
        let (y, cy) = (d.1 * PI / 360.).sin_cos();
        let (z, cz) = (d.2 * PI / 360.).sin_cos();
        Self(0., y, 0., cy)
            .mul(Self(x, 0., 0., cx))
            .mul(Self(0., 0., z, cz))
    }
}
#[derive(Clone, Copy, Debug)]
struct Transform {
    pos: V3,
    rot: Q,
    scale: V3,
}
impl Default for Transform {
    fn default() -> Self {
        Self {
            pos: V3::default(),
            rot: Q::default(),
            scale: V3::ONE,
        }
    }
}
impl Transform {
    fn at(self, p: V3) -> V3 {
        self.pos + self.rot.rotate(self.scale.component_mul(p))
    }
    fn child(self, r: Self) -> Self {
        Self {
            pos: self.at(r.pos),
            rot: self.rot.mul(r.rot),
            scale: self.scale.component_mul(r.scale),
        }
    }
}

fn number(value: Option<&str>, fallback: f32) -> f32 {
    value
        .and_then(|v| v.parse().ok())
        .filter(|x: &f32| x.is_finite())
        .unwrap_or(fallback)
}
fn integer(value: Option<&str>, fallback: i32) -> i32 {
    value.and_then(|v| v.parse().ok()).unwrap_or(fallback)
}
fn inside(doc: &YDoc<'_>, block: Option<&Scope>, level: usize, k: &str, default: f32) -> f32 {
    number(block.and_then(|b| doc.value(b.clone(), level, k)), default)
}
fn component(pairs: &[(&str, f64)], key: &str, default: f32) -> f32 {
    pairs
        .iter()
        .find(|pair| pair.0 == key)
        .map(|pair| pair.1 as f32)
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}
fn vector(value: Option<&str>, default: V3) -> V3 {
    let Some(pairs) = value.and_then(looks::tuple) else {
        return default;
    };
    V3(
        component(&pairs, "x", default.0),
        component(&pairs, "y", default.1),
        component(&pairs, "z", default.2),
    )
}
fn quaternion(value: Option<&str>) -> Q {
    let Some(pairs) = value.and_then(looks::tuple) else {
        return Q::default();
    };
    let q = Q(
        component(&pairs, "x", 0.),
        component(&pairs, "y", 0.),
        component(&pairs, "z", 0.),
        component(&pairs, "w", 1.),
    );
    let magnitude = (q.0 * q.0 + q.1 * q.1 + q.2 * q.2 + q.3 * q.3).sqrt();
    if magnitude > 1e-6 && magnitude.is_finite() {
        Q(
            q.0 / magnitude,
            q.1 / magnitude,
            q.2 / magnitude,
            q.3 / magnitude,
        )
    } else {
        Q::default()
    }
}
fn rgba(value: Option<&str>) -> Rgba {
    let Some(pairs) = value.and_then(looks::tuple) else {
        return [1.; 4];
    };
    [
        component(&pairs, "r", 1.),
        component(&pairs, "g", 1.),
        component(&pairs, "b", 1.),
        component(&pairs, "a", 1.),
    ]
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
    (b - a) * t + a
}
fn mix_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| mix(a[i], b[i], t))
}
fn multiply(a: Rgba, b: Rgba) -> Rgba {
    std::array::from_fn(|i| a[i] * b[i])
}
fn local_id(s: Option<&str>) -> Option<&str> {
    s?.strip_prefix("{fileID: ")?.strip_suffix('}')
}

#[derive(Clone, Copy, Default, Debug)]
struct Key {
    time: f32,
    value: f32,
    incoming: f32,
    outgoing: f32,
}
#[derive(Clone, Debug)]
struct Curve {
    mode: i32,
    max: f32,
    min: f32,
    high: Vec<Key>,
    low: Vec<Key>,
}
impl Curve {
    fn constant(x: f32) -> Self {
        Self {
            mode: 0,
            max: x,
            min: x,
            high: vec![],
            low: vec![],
        }
    }
    fn parse(doc: &YDoc<'_>, parent: Scope, level: usize, name: &str, default: f32) -> Self {
        let Some(block) = doc.block(parent, level, name) else {
            return Self::constant(default);
        };
        let level = level + 2;
        let mode = integer(doc.value(block.clone(), level, "minMaxState"), 0);
        let max = number(doc.value(block.clone(), level, "scalar"), default);
        let min = number(doc.value(block.clone(), level, "minScalar"), max);
        let parse_keys = |k| {
            let Some(keys) = doc
                .block(block.clone(), level, k)
                .and_then(|b| doc.block(b, level + 2, "m_Curve"))
            else {
                return Vec::new();
            };
            let mut result: Vec<Key> = Vec::new();
            for i in keys {
                let Some((key, value)) = doc.key(i, level + 4) else {
                    continue;
                };
                if key == "time" {
                    result.push(Key {
                        time: number(Some(value), 0.),
                        ..Default::default()
                    });
                } else if let Some(last) = result.last_mut() {
                    match key {
                        "value" => last.value = number(Some(value), 0.),
                        "inSlope" => last.incoming = number(Some(value), 0.),
                        "outSlope" => last.outgoing = number(Some(value), 0.),
                        _ => {}
                    }
                }
            }
            result.sort_by(|a, b| a.time.total_cmp(&b.time));
            result
        };
        Self {
            mode,
            max,
            min,
            high: if matches!(mode, 1 | 2) {
                parse_keys("maxCurve")
            } else {
                vec![]
            },
            low: if mode == 2 {
                parse_keys("minCurve")
            } else {
                vec![]
            },
        }
    }
    fn sample(&self, t: f32, random: f32) -> f32 {
        let evaluate = |keys: &[Key]| {
            let Some(first) = keys.first() else {
                return 1.;
            };
            if t <= first.time {
                return first.value;
            }
            for span in keys.windows(2) {
                let (a, b) = (span[0], span[1]);
                if t <= b.time {
                    let width = b.time - a.time;
                    if width <= 1e-6 {
                        return b.value;
                    }
                    let r = (t - a.time) / width;
                    let (r2, r3) = (r * r, r * r * r);
                    return (2. * r3 - 3. * r2 + 1.) * a.value
                        + (r3 - 2. * r2 + r) * width * a.outgoing
                        + (-2. * r3 + 3. * r2) * b.value
                        + (r3 - r2) * width * b.incoming;
                }
            }
            keys.last().map_or(1., |last| last.value)
        };
        match self.mode {
            1 => self.max * evaluate(&self.high),
            2 => self.max * mix(evaluate(&self.low), evaluate(&self.high), random),
            3 => mix(self.min, self.max, random),
            _ => self.max,
        }
    }
    fn integral(&self, until: f32, random: f32) -> f32 {
        if self.mode == 0 || self.mode == 3 {
            return until * self.sample(0., random);
        }
        (0..5)
            .map(|i| self.sample(until * (i as f32 + 0.5) / 5., random))
            .sum::<f32>()
            * until
            / 5.
    }
    fn upper(&self) -> f32 {
        let mode = self.mode;
        if mode == 0 {
            return self.max.abs();
        }
        if mode == 3 {
            return self.min.abs().max(self.max.abs());
        }
        let keys_max = self
            .high
            .iter()
            .chain(&self.low)
            .map(|key| key.value.abs() + key.incoming.abs().max(key.outgoing.abs()) * 0.15)
            .fold(0.0_f32, |a, b| a.max(b));
        self.max.abs() * keys_max.max(1.)
    }
}
#[derive(Clone, Default, Debug)]
struct Gradient {
    colors: Vec<(f32, Rgba)>,
    alpha: Vec<(f32, f32)>,
    fixed: bool,
}
impl Gradient {
    fn parse(doc: &YDoc<'_>, parent: Scope, level: usize, name: &str) -> Self {
        let Some(block) = doc.block(parent, level, name) else {
            return Self::default();
        };
        let level = level + 2;
        let n = |k| integer(doc.value(block.clone(), level, k), 0).clamp(0, 8) as usize;
        let value = |i| rgba(doc.value(block.clone(), level, &format!("key{i}")));
        let fraction = |key: &str| number(doc.value(block.clone(), level, key), 0.) / 65_535.;
        let mut colors = (0..n("m_NumColorKeys"))
            .map(|i| (fraction(&format!("ctime{i}")), value(i)))
            .collect::<Vec<_>>();
        let mut alpha = (0..n("m_NumAlphaKeys"))
            .map(|i| (fraction(&format!("atime{i}")), value(i)[3]))
            .collect::<Vec<_>>();
        colors.sort_by(|a, b| a.0.total_cmp(&b.0));
        alpha.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self {
            colors,
            alpha,
            fixed: integer(doc.value(block, level, "m_Mode"), 0) == 1,
        }
    }
    fn sample_track<T: Copy>(
        keys: &[(f32, T)],
        t: f32,
        default: T,
        fixed: bool,
        mix: impl Fn(T, T, f32) -> T,
    ) -> T {
        if let Some(&(first, v)) = keys.first() {
            if t <= first {
                return v;
            }
            for pair in keys.windows(2) {
                let ((a, av), (b, bv)) = (pair[0], pair[1]);
                if t < b {
                    return if fixed || b - a < 1e-6 {
                        av
                    } else {
                        mix(av, bv, (t - a) / (b - a))
                    };
                }
            }
            return keys.last().map_or(default, |(_, v)| *v);
        }
        default
    }
    fn sample(&self, t: f32) -> Rgba {
        let mut color = Self::sample_track(&self.colors, t, [1.; 4], self.fixed, mix_rgba);
        color[3] = Self::sample_track(&self.alpha, t, 1., self.fixed, mix);
        color
    }
}
#[derive(Clone, Debug)]
struct ColorRamp {
    mode: i32,
    max: Rgba,
    min: Rgba,
    high: Gradient,
    low: Gradient,
}
impl Default for ColorRamp {
    fn default() -> Self {
        Self {
            mode: 0,
            max: [1.; 4],
            min: [1.; 4],
            high: Gradient::default(),
            low: Gradient::default(),
        }
    }
}
impl ColorRamp {
    fn parse(doc: &YDoc<'_>, parent: Scope, level: usize, name: &str) -> Self {
        let Some(block) = doc.block(parent, level, name) else {
            return Self::default();
        };
        let level = level + 2;
        let mode = integer(doc.value(block.clone(), level, "minMaxState"), 0);
        let max = rgba(doc.value(block.clone(), level, "maxColor"));
        let min = rgba(doc.value(block.clone(), level, "minColor"));
        let high = Gradient::parse(doc, block.clone(), level, "maxGradient");
        let low = Gradient::parse(doc, block, level, "minGradient");
        Self {
            mode,
            min,
            max,
            high,
            low,
        }
    }
    fn sample(&self, t: f32, r: f32) -> Rgba {
        match self.mode {
            1 => self.high.sample(t),
            2 => mix_rgba(self.min, self.max, r),
            3 => mix_rgba(self.low.sample(t), self.high.sample(t), r),
            4 => self.high.sample(r),
            _ => self.max,
        }
    }
}
fn seed(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}
struct Random(u64);
impl Random {
    fn next(&mut self) -> f32 {
        self.0 = seed(self.0);
        ((self.0 >> 40) as f32) / 16_777_216.
    }
    fn signed(&mut self) -> f32 {
        self.next() * 2. - 1.
    }
    fn sphere(&mut self) -> V3 {
        let z = self.signed();
        let r = (1. - z * z).sqrt();
        let (y, x) = (self.next() * TAU).sin_cos();
        V3(x * r, y * r, z)
    }
}

#[derive(Clone, Debug)]
struct SpawnShape {
    kind: i32,
    radius: f32,
    thickness: f32,
    angle: f32,
    length: f32,
    random_direction: f32,
    spherical_amount: f32,
    random_position: f32,
    transform: Transform,
}
impl SpawnShape {
    fn parse(doc: &YDoc<'_>) -> Self {
        let block = doc.block(doc.root(), 2, "ShapeModule");
        let v = |name| {
            block
                .as_ref()
                .and_then(|scope| doc.value(scope.clone(), 4, name))
        };
        let radius_block = block.clone().and_then(|b| doc.block(b, 4, "radius"));
        let radius = inside(doc, radius_block.as_ref(), 6, "value", 0.);
        Self {
            kind: if v("enabled") == Some("1") {
                integer(v("type"), 0)
            } else {
                -1
            },
            radius: radius.max(0.),
            thickness: number(v("radiusThickness"), 1.).clamp(0., 1.),
            angle: number(v("angle"), 25.).to_radians(),
            length: number(v("length"), 1.),
            random_direction: number(v("randomDirectionAmount"), 0.).clamp(0., 1.),
            spherical_amount: number(v("sphericalDirectionAmount"), 0.).clamp(0., 1.),
            random_position: number(v("randomPositionAmount"), 0.).max(0.),
            transform: Transform {
                pos: vector(v("m_Position"), V3::default()),
                rot: Q::euler(vector(v("m_Rotation"), V3::default())),
                scale: vector(v("m_Scale"), V3::ONE),
            },
        }
    }
    fn sample(&self, r: &mut Random) -> (V3, V3) {
        if self.kind < 0 {
            return (V3::default(), V3::Z);
        }
        let theta = r.next() * TAU;
        let (sy, sx) = theta.sin_cos();
        let radial = (1. - self.thickness) + self.thickness * r.next().sqrt();
        let circular = V3(sx, sy, 0.);
        let (mut p, mut d) = match self.kind {
            0..=3 => {
                let mut d = r.sphere();
                if self.kind >= 2 {
                    d.2 = d.2.abs();
                }
                let rad = if matches!(self.kind, 1 | 3) {
                    1.
                } else {
                    1. - self.thickness + self.thickness * r.next().cbrt()
                };
                (d * (rad * self.radius), d)
            }
            4 | 7..=9 => {
                let along = if matches!(self.kind, 8 | 9) {
                    r.next() * self.length
                } else {
                    0.
                };
                let rad = if matches!(self.kind, 7 | 9) {
                    1.
                } else {
                    radial
                };
                let (s, c) = (self.angle * rad).sin_cos();
                (
                    circular * ((self.radius + along * self.angle.tan().clamp(-4., 4.)) * rad)
                        + V3(0., 0., along),
                    (circular * s + V3::Z * c).norm(),
                )
            }
            5 | 15 | 16 => {
                let mut p = V3(r.signed(), r.signed(), r.signed()) * 0.5;
                if self.kind == 15 || self.kind == 16 {
                    let side = if r.next() > 0.5 { 0.5 } else { -0.5 };
                    match (r.next() * 3.) as u8 {
                        0 => p.0 = side,
                        1 => p.1 = side,
                        _ => p.2 = side,
                    }
                    if self.kind == 16 {
                        p.2 = if p.2 >= 0. { 0.5 } else { -0.5 };
                    }
                }
                (p, V3::Z)
            }
            10 | 11 => {
                let rad = if self.kind == 11 { 1. } else { radial };
                (circular * (rad * self.radius), circular)
            }
            12 => (V3(r.signed() * self.radius, 0., 0.), V3::Z),
            17 => {
                let (sin, cos) = (r.next() * TAU).sin_cos();
                let donut = V3(circular.0 * cos, circular.1 * cos, sin);
                (circular * self.radius + donut * self.radius * 0.22, donut)
            }
            18 => (V3(r.signed(), r.signed(), 0.) * 0.5, V3::Z),
            _ => (V3::default(), V3::Z),
        };
        if self.spherical_amount > 0. && p.len() > 1e-6 {
            d = (d * (1. - self.spherical_amount) + p.norm() * self.spherical_amount).norm();
        }
        if self.random_direction > 0. {
            d = (d * (1. - self.random_direction) + r.sphere() * self.random_direction).norm();
        }
        if self.random_position > 0. {
            p = p + r.sphere() * (r.next() * self.random_position);
        }
        (self.transform.at(p), self.transform.rot.rotate(d))
    }
}

#[derive(Clone, Debug)]
struct Burst {
    time: f32,
    count: Curve,
    cycles: usize,
    interval: f32,
    probability: f32,
}
#[derive(Clone, Copy, Debug)]
struct Birth {
    time: f32,
    age_in_cycle: f32,
    random: u64,
}

#[derive(Clone, Debug)]
struct Atlas {
    tiles_x: usize,
    tiles_y: usize,
    frame: Curve,
    start: Curve,
    cycles: f32,
}
impl Atlas {
    fn uv(&self, t: f32, r: f32) -> Rect {
        let total = (self.tiles_x * self.tiles_y).max(1) as f32;
        let phase =
            (self.start.sample(0., r) + self.frame.sample(t, r) * self.cycles).rem_euclid(1.);
        let index = (phase * total).floor() as usize;
        let (x, y) = (index % self.tiles_x, index / self.tiles_x);
        let (w, h) = (1. / self.tiles_x as f32, 1. / self.tiles_y as f32);
        Rect::from_min_size(pos2(x as f32 * w, y as f32 * h), vec2(w, h))
    }
}
#[derive(Clone, Debug)]
struct SpriteMaterial {
    name: String,
    texture: Option<PathBuf>,
    texture_guid: Option<String>,
    tint: Rgba,
    additive: bool,
    lit: bool,
}
impl Default for SpriteMaterial {
    fn default() -> Self {
        Self {
            name: "Default particle sprite".into(),
            texture: None,
            texture_guid: None,
            tint: [1.; 4],
            additive: false,
            lit: false,
        }
    }
}
fn asset_guid_index(root: &Path) -> HashMap<String, PathBuf> {
    let mut index = HashMap::new();
    for path in looks::walk(root).unwrap_or_default() {
        if path.extension().and_then(|s| s.to_str()) != Some("meta") {
            continue;
        }
        let asset = path.with_extension("");
        if !fs::symlink_metadata(&asset).is_ok_and(|metadata| metadata.is_file())
            || !asset
                .canonicalize()
                .is_ok_and(|checked| checked.starts_with(root))
        {
            continue;
        }
        if let Some(guid) = crate::files::guid_from_meta(&path) {
            index.insert(guid, asset);
        }
    }
    index
}
fn read_material(path: Option<&PathBuf>, index: &HashMap<String, PathBuf>) -> SpriteMaterial {
    let Some(path) = path else {
        return SpriteMaterial::default();
    };
    let Ok(source) = looks::read_bounded(path) else {
        return SpriteMaterial::default();
    };
    let docs = looks::docs(&source);
    let Some(doc) = docs.iter().find(|doc| doc.id == "21") else {
        return SpriteMaterial::default();
    };
    let saved = doc.block(doc.root(), 2, "m_SavedProperties");
    let values = |list, key| doc.value(doc.block(saved.clone()?, 4, list)?, 4, key);
    let tex_list = saved.clone().and_then(|s| doc.block(s, 4, "m_TexEnvs"));
    let tex_guid = ["_BaseMap", "_MainTex"].into_iter().find_map(|key| {
        let block = doc.block(tex_list.clone()?, 4, key)?;
        let value = doc.value(block, 8, "m_Texture")?;
        looks::guids(value)
            .into_iter()
            .find(|guid| !guid.starts_with("0000000000000000"))
    });
    let texture = tex_guid.as_ref().and_then(|guid| index.get(guid).cloned());
    let name = doc.top("m_Name").unwrap_or("Material").to_owned();
    let shader_guids = looks::guids(doc.top("m_Shader").unwrap_or(""));
    let shader_guid = shader_guids.first().map(String::as_str);
    let lit = matches!(shader_guid, Some("b7839dad95683814aa64166edc107ae2"))
        || shader_guids
            .iter()
            .filter_map(|guid| index.get(guid))
            .any(|path| {
                looks::read_bounded(path).is_ok_and(|source| {
                    let lower = source.to_ascii_lowercase();
                    !lower.contains("unlit")
                        && (lower.contains("lightmode") || lower.contains("getmainlight"))
                })
            });
    SpriteMaterial {
        tint: rgba(
            values("m_Colors", "_BaseColor")
                .or_else(|| values("m_Colors", "_Color"))
                .or_else(|| values("m_Colors", "_TintColor")),
        ),
        additive: values("m_Floats", "_Blend") == Some("2") || name.ends_with("_Add"),
        name,
        texture,
        texture_guid: tex_guid,
        lit,
    }
}

#[derive(Clone, Debug)]
struct Emitter {
    name: String,
    transform: Transform,
    enabled: bool,
    looping: bool,
    prewarm: bool,
    engine_seed: u64,
    duration: f32,
    sim_speed: f32,
    delay: Curve,
    lifetime: Curve,
    speed: Curve,
    gravity: Curve,
    size: Curve,
    size_y: Option<Curve>,
    color: ColorRamp,
    start_rotation: Curve,
    shape: SpawnShape,
    rate: Curve,
    bursts: Vec<Burst>,
    max_live: usize,
    size_over: Curve,
    size_y_over: Option<Curve>,
    color_over: ColorRamp,
    rotation: Curve,
    velocity: [Curve; 3],
    orbital: [Curve; 3],
    radial: Curve,
    velocity_in_world: bool,
    velocity_multiplier: Curve,
    velocity_limit: Curve,
    dampen: f32,
    drag: Curve,
    force: [Curve; 3],
    force_in_world: bool,
    noise: Curve,
    noise_freq: f32,
    atlas: Option<Atlas>,
    renderer_mode: i32,
    sorting: i32,
    stretch: f32,
    stretch_scale: f32,
    material: usize,
    births: Vec<Birth>,
}
fn enabled_module(doc: &YDoc<'_>, module: &str) -> Option<Scope> {
    let scope = doc.block(doc.root(), 2, module)?;
    (doc.value(scope.clone(), 4, "enabled") == Some("1")).then_some(scope)
}
fn curve_in(doc: &YDoc<'_>, module: Option<&Scope>, name: &str, default: f32) -> Curve {
    module.map_or_else(
        || Curve::constant(default),
        |s| Curve::parse(doc, s.clone(), 4, name, default),
    )
}
fn curve_axes(doc: &YDoc<'_>, module: Option<&Scope>, names: [&str; 3]) -> [Curve; 3] {
    names.map(|k| curve_in(doc, module, k, 0.))
}
impl Emitter {
    fn parse(
        doc: &YDoc<'_>,
        renderer: Option<&YDoc<'_>>,
        name: String,
        transform: Transform,
        active: bool,
        material: usize,
    ) -> (Self, Vec<String>) {
        let mut limits = Vec::new();
        let initial = enabled_module(doc, "InitialModule");
        let emission = enabled_module(doc, "EmissionModule");
        let size_life = enabled_module(doc, "SizeModule");
        let color_life = enabled_module(doc, "ColorModule");
        let rotation = enabled_module(doc, "RotationModule");
        let velocity = enabled_module(doc, "VelocityModule");
        let clamp = enabled_module(doc, "ClampVelocityModule");
        let force = enabled_module(doc, "ForceModule");
        let noise = enabled_module(doc, "NoiseModule");
        let uv = enabled_module(doc, "UVModule");
        let shape = SpawnShape::parse(doc);
        let bursts = emission.clone().map_or_else(Vec::new, |scope| {
            looks::burst_scopes(doc, scope)
                .into_iter()
                .map(|b| Burst {
                    time: number(doc.value(b.clone(), 6, "time"), 0.).max(0.),
                    count: Curve::parse(doc, b.clone(), 6, "countCurve", 1.),
                    cycles: integer(doc.value(b.clone(), 6, "cycleCount"), 1).clamp(1, 128)
                        as usize,
                    interval: number(doc.value(b.clone(), 6, "repeatInterval"), 0.01).max(0.001),
                    probability: number(doc.value(b, 6, "probability"), 1.).clamp(0., 1.),
                })
                .collect()
        });
        let atlas = uv.and_then(|b| {
            if doc.value(b.clone(), 4, "mode").unwrap_or("0") != "0" {
                limits.push("Sprite-list UV animation".into());
                return None;
            }
            if doc.value(b.clone(), 4, "timeMode").unwrap_or("0") != "0"
                || doc.value(b.clone(), 4, "animationType").unwrap_or("0") != "0"
            {
                limits.push("UV speed/FPS modes and row selection".into());
            }
            Some(Atlas {
                tiles_x: integer(doc.value(b.clone(), 4, "tilesX"), 1).clamp(1, 64) as usize,
                tiles_y: integer(doc.value(b.clone(), 4, "tilesY"), 1).clamp(1, 64) as usize,
                start: Curve::parse(doc, b.clone(), 4, "startFrame", 0.),
                frame: Curve::parse(doc, b.clone(), 4, "frameOverTime", 0.),
                cycles: number(doc.value(b, 4, "cycles"), 1.).max(1.),
            })
        });
        for (module, title) in [
            ("CollisionModule", "Collision"),
            ("TriggerModule", "Trigger"),
            ("SubModule", "Sub emitter"),
            ("TrailModule", "Trails"),
            ("LightsModule", "Particle light spawning"),
            ("ExternalForcesModule", "External forces"),
            ("InheritVelocityModule", "Inherited emitter velocity"),
            ("LifetimeByEmitterSpeedModule", "Lifetime by emitter speed"),
            ("ColorBySpeedModule", "Color by speed"),
            ("SizeBySpeedModule", "Size by speed"),
            ("RotationBySpeedModule", "Rotation by speed"),
            ("CustomDataModule", "Custom data channels"),
        ] {
            if enabled_module(doc, module).is_some() {
                limits.push(title.into());
            }
        }
        if noise.is_some() {
            limits.push("Noise uses native sinusoidal approximation".into());
        }
        if clamp.is_some() {
            limits.push("Velocity clamp/drag are approximated".into());
        }
        if inside(doc, clamp.as_ref(), 4, "separateAxis", 0.) == 1. {
            limits.push("Per-axis velocity clamps".into());
        }
        if curve_in(doc, emission.as_ref(), "rateOverDistance", 0.).upper() > 0. {
            limits.push("Distance emission needs emitter motion (fixed preview emitter)".into());
        }
        if matches!(shape.kind, 6 | 13 | 14 | 19 | 20) {
            limits.push("Mesh / sprite emission geometry".into());
        }
        if doc
            .top("moveWithCustomTransform")
            .is_some_and(|x| x != "{fileID: 0}")
        {
            limits.push("Custom simulation-space transform".into());
        }
        let renderer_mode = integer(renderer.and_then(|d| d.top("m_RenderMode")), 0);
        if renderer_mode == 4 {
            limits.push("Mesh particles shown as billboards".into());
        }
        if renderer_mode == 2 || renderer_mode == 3 {
            limits.push("Horizontal / vertical billboards projected in desktop view".into());
        }
        let start_rotation = curve_in(doc, initial.as_ref(), "startRotation", 0.);
        let size = curve_in(doc, initial.as_ref(), "startSize", 1.);
        let size_y = (inside(doc, initial.as_ref(), 4, "size3D", 0.) == 1.)
            .then(|| curve_in(doc, initial.as_ref(), "startSizeY", 1.));
        let size_over = curve_in(doc, size_life.as_ref(), "curve", 1.);
        let size_y_over = (inside(doc, size_life.as_ref(), 4, "separateAxes", 0.) == 1.)
            .then(|| curve_in(doc, size_life.as_ref(), "y", 1.));
        let lifetime = curve_in(doc, initial.as_ref(), "startLifetime", 1.);
        let color = initial.clone().map_or_else(ColorRamp::default, |scope| {
            ColorRamp::parse(doc, scope, 4, "startColor")
        });
        let color_over = color_life.map_or_else(ColorRamp::default, |scope| {
            ColorRamp::parse(doc, scope, 4, "gradient")
        });
        (
            Self {
                name,
                transform,
                enabled: active
                    && renderer.is_none_or(|r| r.top("m_Enabled") != Some("0"))
                    && renderer_mode != 5,
                looping: doc.top("looping") == Some("1"),
                prewarm: doc.top("prewarm") == Some("1"),
                engine_seed: doc
                    .top("randomSeed")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0),
                duration: number(doc.top("lengthInSec"), 5.).clamp(0.01, 240.),
                sim_speed: number(doc.top("simulationSpeed"), 1.).clamp(0., 18.),
                delay: Curve::parse(doc, doc.root(), 2, "startDelay", 0.),
                lifetime,
                speed: curve_in(doc, initial.as_ref(), "startSpeed", 0.),
                gravity: curve_in(doc, initial.as_ref(), "gravityModifier", 0.),
                size,
                size_y,
                color,
                start_rotation,
                shape,
                rate: curve_in(doc, emission.as_ref(), "rateOverTime", 0.),
                bursts,
                max_live: inside(doc, initial.as_ref(), 4, "maxNumParticles", 1000.)
                    .clamp(0., MAX_DRAWN as f32) as usize,
                size_over,
                size_y_over,
                color_over,
                rotation: curve_in(doc, rotation.as_ref(), "curve", 0.),
                velocity: curve_axes(doc, velocity.as_ref(), ["x", "y", "z"]),
                orbital: curve_axes(doc, velocity.as_ref(), ["orbitalX", "orbitalY", "orbitalZ"]),
                radial: curve_in(doc, velocity.as_ref(), "radial", 0.),
                velocity_in_world: inside(doc, velocity.as_ref(), 4, "inWorldSpace", 0.) == 1.,
                velocity_multiplier: curve_in(doc, velocity.as_ref(), "speedModifier", 1.),
                velocity_limit: curve_in(doc, clamp.as_ref(), "magnitude", 1e8),
                dampen: inside(doc, clamp.as_ref(), 4, "dampen", 0.).clamp(0., 1.),
                drag: curve_in(doc, clamp.as_ref(), "drag", 0.),
                force: curve_axes(doc, force.as_ref(), ["x", "y", "z"]),
                force_in_world: inside(doc, force.as_ref(), 4, "inWorldSpace", 0.) == 1.,
                noise: curve_in(doc, noise.as_ref(), "strength", 0.),
                noise_freq: inside(doc, noise.as_ref(), 4, "frequency", 0.5).max(0.),
                atlas,
                renderer_mode,
                sorting: integer(renderer.and_then(|r| r.top("m_SortingOrder")), 0),
                stretch: number(renderer.and_then(|r| r.top("m_VelocityScale")), 0.),
                stretch_scale: number(renderer.and_then(|r| r.top("m_LengthScale")), 1.),
                material,
                births: vec![],
            },
            limits,
        )
    }
    fn schedule(&mut self, wall_end: f32, seed_value: u64, emitter: usize) -> bool {
        self.births.clear();
        if self.sim_speed <= 1e-5 || !self.enabled || self.max_live == 0 {
            return false;
        }
        let seed_value = seed(seed_value ^ seed(emitter as u64) ^ self.engine_seed);
        let delay = self
            .delay
            .sample(0., Random(seed_value).next())
            .clamp(0., 300.);
        let end_local = wall_end * self.sim_speed;
        let mut cycle = if self.looping && self.prewarm {
            -1_i32
        } else {
            0
        };
        let mut capped = false;
        let rate_time_step: f32 = 1. / 90.;
        // Deterministic order: bursts and rate share a cycle seed, with bounded work.
        while cycle <= 10_000 {
            let start = cycle as f32 * self.duration + delay;
            if start > end_local || self.births.len() >= MAX_BIRTHS {
                capped |= start <= end_local;
                break;
            }
            if cycle > 0 && !self.looping {
                break;
            }
            let mut random = Random(seed(seed_value ^ cycle as i64 as u64));
            let mut push = |when: f32, random: &mut Random| {
                if self.births.len() >= MAX_BIRTHS {
                    capped = true;
                    return;
                }
                if start + when <= end_local {
                    self.births.push(Birth {
                        time: (start + when) / self.sim_speed,
                        age_in_cycle: (when / self.duration).clamp(0., 1.),
                        random: seed(random.0),
                    });
                    let _ = random.next();
                }
            };
            for burst in &self.bursts {
                let cycle_limit = burst.cycles.min(128);
                for burst_cycle in 0..cycle_limit {
                    let t = burst.time + burst.interval * burst_cycle as f32;
                    if t > self.duration || random.next() > burst.probability {
                        continue;
                    }
                    let amount = burst
                        .count
                        .sample(t / self.duration, random.next())
                        .round()
                        .clamp(0., f32::min(2_000., self.max_live as f32))
                        as usize;
                    for _ in 0..amount {
                        push(t, &mut random);
                    }
                }
            }
            let remaining = (end_local - start).clamp(0., self.duration);
            if self.rate.upper() > 0. {
                let dice = random.next();
                let mut accumulated = 0.;
                let mut t = 0.;
                // Midpoint integration preserves increasing/decreasing emission curves.
                while t < remaining {
                    let dt = rate_time_step.min(remaining - t);
                    let amount = self
                        .rate
                        .sample((t + dt * 0.5) / self.duration, dice)
                        .clamp(0., 4_000.)
                        * dt;
                    if amount > 0. {
                        let before = accumulated;
                        accumulated += amount;
                        for emission_index in 1..=accumulated.floor().min(80.) as usize {
                            let fraction =
                                ((emission_index as f32 - before) / amount).clamp(0., 1.);
                            push(t + fraction * dt, &mut random);
                        }
                        accumulated = accumulated.fract();
                    }
                    t += dt;
                }
            }
            cycle += 1;
        }
        self.births.sort_by(|a, b| a.time.total_cmp(&b.time));
        capped
    }
    fn visible(&self, birth: Birth, t: f32) -> Option<Particle> {
        let seconds = (t - birth.time) * self.sim_speed;
        let mut random = Random(birth.random);
        let dice = random.next();
        let phase = birth.age_in_cycle;
        let life = self.lifetime.sample(phase, random.next()).clamp(0., 240.);
        if seconds < 0. || seconds >= life || !seconds.is_finite() {
            return None;
        }
        let fraction = seconds / life.max(1e-6);
        let (p0, direction) = self.shape.sample(&mut random);
        let rotation = self.start_rotation.sample(phase, random.next())
            + self.rotation.integral(fraction, dice) * life;
        let start_speed = self.speed.sample(phase, random.next());
        let mut speed = self.transform.rot.rotate(direction)
            * start_speed
            * self.velocity_multiplier.sample(fraction, dice);
        let limit = self.velocity_limit.sample(fraction, dice).abs();
        let damp = self.dampen;
        if self.dampen > 0. && speed.len() > limit {
            speed =
                speed * (mix(speed.len(), limit, 1. - (-seconds * 15. * damp).exp()) / speed.len());
        }
        let gravity = self.gravity.sample(phase, random.next()) * -9.81;
        let force = V3(
            self.force[0].sample(fraction, dice),
            self.force[1].sample(fraction, dice),
            self.force[2].sample(fraction, dice),
        );
        let force = if self.force_in_world {
            force
        } else {
            self.transform.rot.rotate(force)
        };
        let local_integral = V3(
            self.velocity[0].integral(fraction, dice),
            self.velocity[1].integral(fraction, dice),
            self.velocity[2].integral(fraction, dice),
        ) * life;
        let motion = if self.velocity_in_world {
            local_integral
        } else {
            self.transform.rot.rotate(local_integral)
        };
        let drag = self.drag.sample(fraction, dice).max(0.);
        let drag_time = if drag > 0.001 {
            (1. - (-drag * seconds).exp()) / drag
        } else {
            seconds
        };
        let acceleration = force + V3(0., gravity, 0.);
        let mut position = self.transform.at(p0)
            + speed * drag_time
            + motion
            + acceleration * (0.5 * seconds * seconds)
            + self.transform.rot.rotate(direction) * (self.radial.integral(fraction, dice) * life);
        let orbital = V3(
            self.orbital[0].integral(fraction, dice),
            self.orbital[1].integral(fraction, dice),
            self.orbital[2].integral(fraction, dice),
        ) * life;
        if orbital.len() > 1e-5 {
            position =
                self.transform.pos + Q::euler(orbital * 360.).rotate(position - self.transform.pos);
        }
        let noise = self.noise.sample(fraction, dice);
        if noise != 0. {
            let phase = dice * TAU;
            let f = seconds * self.noise_freq * TAU;
            position = position
                + V3(
                    (f + phase).sin() - phase.sin(),
                    (f * 1.3 + phase * 2.).sin() - (phase * 2.).sin(),
                    (f * 0.71 + phase * 3.).sin() - (phase * 3.).sin(),
                ) * (noise * 0.24);
        }
        let size0 = self.size.sample(phase, dice).abs();
        let x = (size0 * self.size_over.sample(fraction, dice) * self.transform.scale.0).abs();
        let y = (self
            .size_y
            .as_ref()
            .map_or(size0, |c| c.sample(phase, dice))
            * self
                .size_y_over
                .as_ref()
                .unwrap_or(&self.size_over)
                .sample(fraction, dice)
            * self.transform.scale.1)
            .abs();
        if ![position.0, position.1, position.2, x, y, rotation]
            .into_iter()
            .all(|v| v.is_finite())
        {
            return None;
        }
        Some(Particle {
            position,
            velocity: speed + acceleration * seconds,
            color: multiply(
                self.color.sample(phase, dice),
                self.color_over.sample(fraction, dice),
            ),
            size: vec2(x, y),
            rotation,
            fraction,
            dice,
        })
    }
}
#[derive(Clone, Copy, Debug)]
struct Particle {
    position: V3,
    velocity: V3,
    color: Rgba,
    size: Vec2,
    rotation: f32,
    fraction: f32,
    dice: f32,
}

#[derive(Default, Debug)]
struct Program {
    emitters: Vec<Emitter>,
    materials: Vec<SpriteMaterial>,
    limitations: BTreeSet<String>,
    max_time: f32,
    capped: bool,
}
impl Program {
    fn preview(
        source: &str,
        index: &HashMap<String, PathBuf>,
        guid: &str,
        seed: u64,
    ) -> Result<Self, String> {
        let (flattened, warnings) = crate::prefab::flatten(source, index, guid);
        let mut program = Self::parse(&flattened, index, seed).map_err(|error| {
            if warnings.is_empty() {
                error
            } else {
                format!(
                    "{error} ({})",
                    warnings.iter().cloned().collect::<Vec<_>>().join("; ")
                )
            }
        })?;
        program.limitations.extend(warnings);
        Ok(program)
    }
    fn parse(
        source: &str,
        index: &HashMap<String, PathBuf>,
        rng_seed: u64,
    ) -> Result<Self, String> {
        let docs = looks::docs(source);
        let transforms = docs
            .iter()
            .filter(|doc| doc.id == "4")
            .map(|doc| (doc.file_id, doc))
            .collect::<HashMap<_, _>>();
        let by_owner = transforms
            .values()
            .filter_map(|doc| Some((doc.object_id()?, *doc)))
            .collect::<HashMap<_, _>>();
        let objects = docs
            .iter()
            .filter(|doc| doc.id == "1")
            .map(|doc| (doc.file_id, doc))
            .collect::<HashMap<_, _>>();
        let renderers = docs
            .iter()
            .filter(|doc| doc.id == "199")
            .filter_map(|doc| Some((doc.object_id()?, doc)))
            .collect::<HashMap<_, _>>();
        let layers = |owner: &str| {
            let mut cursor = by_owner.get(owner).copied();
            let mut chain = Vec::new();
            let mut visited = BTreeSet::new();
            let mut active = objects
                .get(owner)
                .is_none_or(|doc| doc.top("m_IsActive") != Some("0"));
            while let Some(doc) = cursor.filter(|doc| visited.insert(doc.file_id)) {
                if chain.len() >= 64 {
                    break;
                }
                active &= doc
                    .object_id()
                    .and_then(|id| objects.get(id))
                    .is_none_or(|obj| obj.top("m_IsActive") != Some("0"));
                chain.push(Transform {
                    pos: vector(doc.top("m_LocalPosition"), V3::default()),
                    rot: quaternion(doc.top("m_LocalRotation")),
                    scale: vector(doc.top("m_LocalScale"), V3::ONE),
                });
                cursor = local_id(doc.top("m_Father")).and_then(|id| transforms.get(id).copied());
            }
            (
                chain
                    .into_iter()
                    .rev()
                    .fold(Transform::default(), Transform::child),
                active,
            )
        };
        let mut program = Self::default();
        let mut material_by_guid = HashMap::<String, usize>::new();
        for doc in docs.iter().filter(|doc| doc.id == "198" && !doc.stripped) {
            let owner = doc.object_id().unwrap_or("");
            let name = objects
                .get(owner)
                .and_then(|doc| doc.top("m_Name"))
                .unwrap_or("Particle emitter")
                .to_owned();
            let renderer = renderers.get(owner).copied();
            let guid = renderer
                .and_then(|r| {
                    r.block(r.root(), 2, "m_Materials").and_then(|m| {
                        m.into_iter()
                            .find_map(|line| looks::guids(r.lines[line].body).into_iter().next())
                    })
                })
                .unwrap_or_default();
            let material = *material_by_guid.entry(guid.clone()).or_insert_with(|| {
                let id = program.materials.len();
                program
                    .materials
                    .push(read_material(index.get(&guid), index));
                id
            });
            let (world, active) = layers(owner);
            let (emitter, limits) = Emitter::parse(doc, renderer, name, world, active, material);
            let moment = (emitter.duration + emitter.delay.upper() + emitter.lifetime.upper())
                / emitter.sim_speed.max(0.01);
            program.max_time =
                program
                    .max_time
                    .max(moment.max(if emitter.looping { 3. } else { 0.15 }));
            program.emitters.push(emitter);
            program.limitations.extend(limits);
        }
        if program.emitters.is_empty() {
            return Err(
                "No readable ParticleSystem components in this prefab or its sources.".into(),
            );
        }
        program.max_time = program.max_time.clamp(0.15, MAX_TIMELINE);
        program.schedule(rng_seed);
        Ok(program)
    }
    fn schedule(&mut self, rng_seed: u64) {
        let max = self.max_time;
        self.capped = false;
        for (i, emitter) in self.emitters.iter_mut().enumerate() {
            self.capped |= emitter.schedule(max, rng_seed, i);
        }
    }
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Camera {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    target: V3,
    scale: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.55,
            pitch: 0.32,
            zoom: 1.,
            target: V3::default(),
            scale: 4.,
        }
    }
}
impl Camera {
    fn axes(self) -> (V3, V3, V3) {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let eye = V3(sy * cp, sp, cy * cp);
        let right = V3(0., 1., 0.).cross(eye).norm();
        let up = eye.cross(right).norm();
        (right, up, eye)
    }
    fn fit(&mut self, program: &Program) {
        let mut bounds_min = V3(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut bounds_max = V3(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for e in &program.emitters {
            let p = e.transform.pos;
            let age = e.lifetime.upper().min(3.);
            let spread = e.speed.upper() * age * 0.68
                + e.size.upper() * 0.7
                + e.shape.radius
                + e.gravity.upper() * 4.9 * age * age * 0.45;
            let ext = spread.clamp(0.15, 22.);
            let values = p.array();
            if values.into_iter().all(|v| v.is_finite()) {
                bounds_min = V3(
                    bounds_min.0.min(p.0 - ext),
                    bounds_min.1.min(p.1 - ext),
                    bounds_min.2.min(p.2 - ext),
                );
                bounds_max = V3(
                    bounds_max.0.max(p.0 + ext),
                    bounds_max.1.max(p.1 + ext),
                    bounds_max.2.max(p.2 + ext),
                );
            }
        }
        if bounds_max.0.is_finite() {
            self.target = (bounds_min + bounds_max) * 0.5;
            self.scale = (bounds_max - bounds_min).len().clamp(1.5, 200.) * 0.61;
        }
    }
}
#[derive(Clone)]
struct Sprite {
    handle: egui::TextureHandle,
    substituted: bool,
    hdr: Rc<HdrSprite>,
}
struct HdrSprite {
    size: [usize; 2],
    pixels: Vec<[f32; 4]>,
}
impl HdrSprite {
    fn new(image: &egui::ColorImage) -> Self {
        // Bound the CPU preview texture size independently of the native GPU texture.
        let [w, h] = image.size;
        let scale = (256.0 / w.max(h).max(1) as f32).min(1.);
        let size = [
            (w as f32 * scale).round().max(1.) as usize,
            (h as f32 * scale).round().max(1.) as usize,
        ];
        let mut pixels = Vec::with_capacity(size[0] * size[1]);
        for y in 0..size[1] {
            for x in 0..size[0] {
                let sx = ((x as f32 + 0.5) * w as f32 / size[0] as f32) as usize;
                let sy = ((y as f32 + 0.5) * h as f32 / size[1] as f32) as usize;
                let [r, g, b, a] =
                    image.pixels[sy.min(h - 1) * w + sx.min(w - 1)].to_srgba_unmultiplied();
                let alpha = f32::from(a) / 255.;
                let linear = |c| crate::postfx::srgb_to_linear(f32::from(c) / 255.) * alpha;
                pixels.push([linear(r), linear(g), linear(b), alpha]);
            }
        }
        Self { size, pixels }
    }
}
fn procedural(name: &str) -> egui::ColorImage {
    const SIDE: usize = 64;
    let name = name.to_ascii_lowercase();
    let mut bytes = vec![255; SIDE * SIDE * 4];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let p = (x as f32 + 0.5) * 2. / SIDE as f32 - 1.;
            let q = (y as f32 + 0.5) * 2. / SIDE as f32 - 1.;
            let radius = (p * p + q * q).sqrt();
            let theta = q.atan2(p);
            let alpha = if name.contains("ring") || name.contains("bubble") {
                let ring = (-((radius - 0.68) / 0.10).powi(2)).exp();
                if name.contains("bubble") {
                    (ring * (0.52 + 0.2 * theta.sin())
                        + (-((p + 0.35).powi(2) + (q + 0.4).powi(2)) * 22.).exp() * 0.65)
                        .min(1.)
                } else {
                    ring
                }
            } else if name.contains("star") || name.contains("spark") || name.contains("snow") {
                let n = if name.contains("snow") {
                    6.
                } else if name.contains("star") {
                    5.
                } else {
                    4.
                };
                let spoke = theta.mul_add(n, 0.).cos().max(0.).powf(12.);
                (spoke * (1. - radius).max(0.).powf(0.55) + (-radius * radius * 35.).exp()).min(1.)
            } else if name.contains("shard") {
                let w = (1. - q.abs()).max(0.) * 0.49;
                ((w - p.abs()) * 18.).clamp(0., 1.)
            } else if name.contains("slash") {
                let distance = (q - (0.4 * p * p - 0.3)).abs();
                (-distance.powi(2) * 200.).exp() * (1. - p.abs()).max(0.).powf(0.7)
            } else if name.contains("frame") {
                let m = p.abs().max(q.abs());
                (-((m - 0.72) / 0.065).powi(2)).exp()
            } else if name.contains("smoke") || name.contains("puff") {
                let uneven = (theta * 5. + 0.3).cos() * 0.09 + (theta * 3. - 0.4).sin() * 0.08;
                (1. - (radius + uneven)).max(0.).powf(1.55) * 0.88
            } else {
                (-radius * radius * 6.).exp() * (1. - radius).clamp(0., 1.).sqrt()
            };
            bytes[(y * SIDE + x) * 4 + 3] = (alpha.clamp(0., 1.) * 255.).round() as u8;
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([SIDE, SIDE], &bytes)
}
const MAX_TEXTURE_BYTES: u64 = 20 * 1024 * 1024;
fn decode_png(path: &Path) -> Option<egui::ColorImage> {
    if fs::metadata(path).ok()?.len() > MAX_TEXTURE_BYTES {
        return None;
    }
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    if reader.format() != Some(image::ImageFormat::Png) {
        return None;
    }
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0 || height == 0 || width > 2048 || height > 2048 {
        return None;
    }
    let raw = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?
        .to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        raw.as_raw(),
    ))
}
fn sprites(ctx: &egui::Context, materials: &[SpriteMaterial]) -> Vec<Sprite> {
    let mut decoded = HashMap::<&Path, Option<Sprite>>::new();
    let mut fallback = HashMap::<&str, Sprite>::new();
    let upload = |name: &str, image| {
        let hdr = Rc::new(HdrSprite::new(&image));
        let handle = ctx.load_texture(
            format!("Native media studio · {name}"),
            image,
            egui::TextureOptions::LINEAR,
        );
        Sprite {
            handle,
            substituted: false,
            hdr,
        }
    };
    materials
        .iter()
        .map(|mat| {
            if let Some(path) = mat.texture.as_deref() {
                if let Some(sprite) = decoded
                    .entry(path)
                    .or_insert_with(|| decode_png(path).map(|image| upload(&mat.name, image)))
                {
                    return sprite.clone();
                }
            }
            let mut sprite = fallback
                .entry(mat.name.as_str())
                .or_insert_with(|| upload(&mat.name, procedural(&mat.name)))
                .clone();
            sprite.substituted = mat.texture_guid.is_some();
            sprite
        })
        .collect()
}
fn vertex_color(value: Rgba, additive: bool) -> Color32 {
    let tone = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let alpha = value[3].clamp(0., 1.);
    if additive {
        Color32::from_rgba_premultiplied(
            tone(value[0] * alpha),
            tone(value[1] * alpha),
            tone(value[2] * alpha),
            0,
        )
    } else {
        Color32::from_rgba_unmultiplied(tone(value[0]), tone(value[1]), tone(value[2]), tone(alpha))
    }
}

#[derive(Debug)]
struct Drawn {
    sorting: i32,
    depth: f32,
    center: Pos2,
    half_size: Vec2,
    rotation: f32,
    uv: Rect,
    color: Rgba,
    additive: bool,
    material: usize,
}
fn blend_hdr(target: &mut crate::postfx::Rgb, sprite: [f32; 4], tint: Rgba, additive: bool) {
    let alpha = tint[3].clamp(0., 1.);
    let keep = if additive { 1. } else { 1. - sprite[3] * alpha };
    for i in 0..3 {
        target[i] = target[i] * keep + sprite[i] * tint[i].clamp(0., 65_472.) * alpha;
    }
}

fn hdr_preview(
    rect: Rect,
    drawn: &[Drawn],
    textures: &[Sprite],
    fx: &crate::postfx::PostFx,
) -> Option<egui::ColorImage> {
    // The default preview remains GPU sprite meshes. When using post-effects, cap the
    // CPU buffer and its estimated pixel work; prefer a graceful bypass over a stalled UI.
    const BUDGET: f32 = 2_500_000.;
    let mut scale = (480. / rect.width()).min(300. / rect.height()).min(1.);
    let coverage: f32 = drawn
        .iter()
        .map(|item| {
            let extent = item.half_size.length();
            let bounds = rect.intersect(Rect::from_center_size(
                item.center,
                vec2(extent * 2., extent * 2.),
            ));
            bounds.width().max(0.) * bounds.height().max(0.)
        })
        .sum();
    scale = scale.min((BUDGET / coverage.max(1.)).sqrt());
    if scale < 0.10 || !scale.is_finite() {
        return None;
    }
    let w = (rect.width() * scale).round().max(1.) as usize;
    let h = (rect.height() * scale).round().max(1.) as usize;
    let background = crate::postfx::srgb_to_linear(23. / 255.);
    let mut hdr = vec![[background; 3]; w * h];
    for item in drawn {
        let Some(tex) = textures.get(item.material) else {
            continue;
        };
        let center = (item.center - rect.min) * scale;
        let half = item.half_size * scale;
        let (sin, cos) = item.rotation.sin_cos();
        let ex = cos.abs() * half.x + sin.abs() * half.y;
        let ey = sin.abs() * half.x + cos.abs() * half.y;
        let x0 = (center.x - ex).floor().clamp(0., w as f32) as usize;
        let y0 = (center.y - ey).floor().clamp(0., h as f32) as usize;
        let x1 = (center.x + ex).ceil().clamp(0., w as f32) as usize;
        let y1 = (center.y + ey).ceil().clamp(0., h as f32) as usize;
        let [tw, th] = tex.hdr.size;
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - center.y;
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - center.x;
                let u = ((dx * cos + dy * sin) / half.x + 1.) * 0.5;
                let v = ((-dx * sin + dy * cos) / half.y + 1.) * 0.5;
                if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                    continue;
                }
                let u = item.uv.min.x + u * item.uv.width();
                let v = item.uv.min.y + v * item.uv.height();
                let sample = crate::postfx::bilinear(
                    &tex.hdr.pixels,
                    tw,
                    th,
                    u * tw as f32 - 0.5,
                    v * th as f32 - 0.5,
                );
                blend_hdr(&mut hdr[y * w + x], sample, item.color, item.additive);
            }
        }
    }
    let bytes = crate::postfx::finish_rgba(&hdr, w, h, fx);
    Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &bytes))
}

fn draw_view(
    ui: &mut egui::Ui,
    session: &mut Session,
    rig: Option<&Rig>,
    fx: Option<&crate::postfx::PostFx>,
) -> usize {
    let width = ui.available_width().max(200.);
    // Keep the transport controls in view: the preview never takes more than
    // what's left of the visible area after the header and the two control rows.
    let room = (ui.clip_rect().height() - 190.).max(180.);
    let height = (width * 0.55).clamp(180., 520.).min(room);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), egui::Sense::drag());
    let response = response.on_hover_text("드래그: 회전 · 휠: 확대/축소");
    if response.dragged_by(egui::PointerButton::Primary) {
        let dt = ui.input(|i| i.pointer.delta());
        session.camera.yaw = (session.camera.yaw - dt.x * 0.009).rem_euclid(TAU);
        session.camera.pitch = (session.camera.pitch + dt.y * 0.009).clamp(-1.53, 1.53);
    }
    if response.hovered() {
        let delta = ui.input(|i| i.smooth_scroll_delta.y);
        if delta != 0. {
            session.camera.zoom = (session.camera.zoom * (delta * 0.0018).exp()).clamp(0.12, 20.);
        }
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 3., Color32::from_gray(23));
    let camera = session.camera;
    let (right, up, eye) = camera.axes();
    let ppu = height * camera.zoom / camera.scale;
    let project = |world: V3| {
        let d = world - camera.target;
        (
            rect.center() + vec2(d.dot(right) * ppu, -d.dot(up) * ppu),
            d.dot(eye),
        )
    };
    let draw_grid = |overlay: bool| {
        let grid = (camera.scale / 8.).log10().floor();
        let step = 10_f32.powf(grid);
        let y0 = camera.target.1 - (camera.scale * 0.35);
        let anchor = V3(
            (camera.target.0 / step).round() * step,
            y0,
            (camera.target.2 / step).round() * step,
        );
        let ground_extent = step * 10.;
        for i in -10..=10 {
            let offset = i as f32 * step;
            let a = anchor + V3(offset, 0., -ground_extent);
            let b = anchor + V3(offset, 0., ground_extent);
            let c = anchor + V3(-ground_extent, 0., offset);
            let d = anchor + V3(ground_extent, 0., offset);
            let style = egui::Stroke::new(
                1_f32,
                if overlay {
                    Color32::from_white_alpha(if i == 0 { 34 } else { 15 })
                } else if i == 0 {
                    Color32::from_gray(48)
                } else {
                    Color32::from_gray(31)
                },
            );
            painter.line_segment([project(a).0, project(b).0], style);
            painter.line_segment([project(c).0, project(d).0], style);
        }
    };
    let mut drawn = Vec::new();
    let full_uv = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
    for (i, emitter) in session.program.emitters.iter().enumerate() {
        if !session.visible_layers.get(i).copied().unwrap_or(true) || !emitter.enabled {
            continue;
        }
        let Some(mat) = session.program.materials.get(emitter.material) else {
            continue;
        };
        let max_life = emitter.lifetime.upper().clamp(0.01, 240.) / emitter.sim_speed.max(0.01);
        let lo = emitter
            .births
            .partition_point(|birth| birth.time < session.time - max_life);
        let hi = emitter
            .births
            .partition_point(|birth| birth.time <= session.time);
        let mut live = 0;
        for birth in emitter.births[lo..hi].iter().rev().copied() {
            if live >= emitter.max_live || drawn.len() >= MAX_DRAWN {
                break;
            }
            let Some(p) = emitter.visible(birth, session.time) else {
                continue;
            };
            live += 1;
            let (center, depth) = project(p.position);
            let mut half_size =
                (p.size * (ppu * 0.5)).clamp(vec2(0.18, 0.18), vec2(height * 1.6, height * 1.6));
            let mut rotation = p.rotation;
            match emitter.renderer_mode {
                1 => {
                    let screen = vec2(p.velocity.dot(right), -p.velocity.dot(up));
                    if screen.length_sq() > 0.0001 {
                        rotation = screen.y.atan2(screen.x) + PI * 0.5;
                    }
                    half_size.y = (half_size.y * emitter.stretch_scale.abs()
                        + screen.length() * emitter.stretch.abs() * ppu * 0.035)
                        .clamp(0.2, height * 1.6);
                }
                2 => {
                    half_size.y *= camera.pitch.sin().abs().clamp(0.06, 1.);
                }
                3 => {
                    half_size.x *= camera.yaw.cos().abs().clamp(0.12, 1.);
                }
                _ => {}
            }
            if !rect.expand(half_size.length()).contains(center) {
                continue;
            }
            let mut color = multiply(p.color, mat.tint);
            if let Some(rig) = rig.filter(|_| mat.lit && session.rig_lighting) {
                let lit = sample_particle_lighting(rig, p.position.array(), eye.array());
                color[0] *= lit[0];
                color[1] *= lit[1];
                color[2] *= lit[2];
            }
            if color[3] <= 0.002 {
                continue;
            }
            let uv = if session
                .textures
                .get(emitter.material)
                .is_some_and(|texture| !texture.substituted)
            {
                emitter
                    .atlas
                    .as_ref()
                    .map_or(full_uv, |atlas| atlas.uv(p.fraction, p.dice))
            } else {
                full_uv
            };
            drawn.push(Drawn {
                sorting: emitter.sorting,
                depth,
                center,
                half_size,
                rotation,
                uv,
                color,
                additive: mat.additive,
                material: emitter.material,
            });
        }
    }
    drawn.sort_by(|a, b| {
        a.sorting
            .cmp(&b.sorting)
            .then_with(|| a.depth.total_cmp(&b.depth))
    });
    let fx = fx.filter(|fx| fx.affects_frame());
    let hdr = fx.and_then(|fx| hdr_preview(rect, &drawn, &session.textures, fx));
    let skipped = fx.is_some() && hdr.is_none();
    if let Some(image) = hdr {
        match &mut session.filtered {
            Some(texture) if texture.size() == image.size => {
                texture.set_partial([0, 0], image, egui::TextureOptions::LINEAR);
            }
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                session.filtered = Some(ui.ctx().load_texture(
                    "vfx.postfx",
                    image,
                    egui::TextureOptions::LINEAR,
                ))
            }
        }
        if let Some(texture) = &session.filtered {
            painter.image(texture.id(), rect, full_uv, Color32::WHITE);
        }
        if session.grid {
            draw_grid(true);
        }
    } else {
        if fx.is_none() {
            session.filtered = None;
        }
        if session.grid {
            draw_grid(false);
        }
        // Merge adjacent quads with the same texture without changing transparent sort order.
        let mut batch: Option<egui::Mesh> = None;
        for item in &drawn {
            let Some(tex) = session.textures.get(item.material) else {
                continue;
            };
            if batch
                .as_ref()
                .is_some_and(|m| m.texture_id != tex.handle.id())
            {
                if let Some(old) = batch.take() {
                    painter.add(egui::Shape::mesh(old));
                }
            }
            let mesh = batch.get_or_insert_with(|| egui::Mesh::with_texture(tex.handle.id()));
            let (sin, cos) = item.rotation.sin_cos();
            let rotated = |x: f32, y: f32| item.center + vec2(x * cos - y * sin, x * sin + y * cos);
            let color = vertex_color(item.color, item.additive);
            let h = item.half_size;
            let uv = item.uv;
            let start = mesh.vertices.len() as u32;
            mesh.vertices.extend([
                egui::epaint::Vertex {
                    pos: rotated(-h.x, -h.y),
                    uv: uv.left_top(),
                    color,
                },
                egui::epaint::Vertex {
                    pos: rotated(h.x, -h.y),
                    uv: uv.right_top(),
                    color,
                },
                egui::epaint::Vertex {
                    pos: rotated(h.x, h.y),
                    uv: uv.right_bottom(),
                    color,
                },
                egui::epaint::Vertex {
                    pos: rotated(-h.x, h.y),
                    uv: uv.left_bottom(),
                    color,
                },
            ]);
            mesh.indices
                .extend([start, start + 1, start + 2, start, start + 2, start + 3]);
        }
        if let Some(mesh) = batch {
            painter.add(egui::Shape::mesh(mesh));
        }
    }
    if skipped {
        painter.text(
            rect.right_top() + vec2(-12., 9.),
            egui::Align2::RIGHT_TOP,
            "후처리 일시 생략",
            egui::FontId::proportional(11.),
            Color32::from_gray(165),
        );
    }
    drawn.len()
}

// Inactive drafts serialize only editor state, never the GUID index, simulated
// program, pixel buffers or GPU handles. Keep the original YAML snapshot so
// external changes do not silently rebase unsaved edits.
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    entry: LookEntry,
    details: LookDetails,
    #[serde(skip)]
    index: HashMap<String, PathBuf>,
    guid: String,
    #[serde(skip)]
    program: Program,
    #[serde(skip)]
    textures: Vec<Sprite>,
    #[serde(skip)]
    filtered: Option<egui::TextureHandle>,
    visible_layers: Vec<bool>,
    camera: Camera,
    time: f32,
    #[serde(skip, default = "Instant::now")]
    last: Instant,
    playing: bool,
    repeat: bool,
    playback_scale: f32,
    seed: u64,
    rig_lighting: bool,
    grid: bool,
    applied_values: Vec<String>,
    message: Option<Result<String, String>>,
}
impl Session {
    fn open(ctx: &egui::Context, root: &Path, path: &Path) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|e| format!("Workspace: {e}"))?;
        let path = path
            .canonicalize()
            .map_err(|e| format!("Particle asset: {e}"))?;
        let relative_path = path
            .strip_prefix(&root)
            .map_err(|_| "Particle asset is outside the workspace.")?
            .to_path_buf();
        let name = path
            .file_stem()
            .and_then(|part| part.to_str())
            .unwrap_or("Particle prefab")
            .to_owned();
        let entry = LookEntry {
            relative_path,
            name,
            kind: LookKind::Vfx,
        };
        let details = looks::inspect(&root, &entry)?;
        let index = asset_guid_index(&root);
        let source = details.source.as_deref().ok_or("Prefab source missing.")?;
        let guid = crate::files::meta_path(&path);
        let guid = guid
            .strip_prefix(&root)
            .ok()
            .and_then(|relative| crate::files::inside(&root, &crate::files::slash(relative)).ok())
            .and_then(|meta| crate::files::guid_from_meta(&meta))
            .unwrap_or_default();
        let program = Program::preview(source, &index, &guid, 1523)?;
        let applied_values = details
            .objects
            .iter()
            .flat_map(|obj| &obj.edits)
            .map(|field| field.value.clone())
            .collect();
        let textures = sprites(ctx, &program.materials);
        let visible_layers = vec![true; program.emitters.len()];
        let mut camera = Camera::default();
        camera.fit(&program);
        Ok(Self {
            entry,
            details,
            index,
            guid,
            program,
            textures,
            filtered: None,
            visible_layers,
            camera,
            time: 0.,
            last: Instant::now(),
            playing: true,
            repeat: true,
            playback_scale: 1.,
            seed: 1523,
            rig_lighting: true,
            grid: true,
            applied_values,
            message: None,
        })
    }
    fn restore_preview(&mut self, ctx: &egui::Context, root: &Path) {
        self.index = asset_guid_index(root);
        let mut applied = self.applied_values.clone();
        let exchange = |details: &mut LookDetails, values: &mut [String]| {
            for (field, value) in details
                .objects
                .iter_mut()
                .flat_map(|o| &mut o.edits)
                .zip(values)
            {
                std::mem::swap(&mut field.value, value);
            }
        };
        exchange(&mut self.details, &mut applied);
        let preview = looks::rendered_source(&self.details)
            .and_then(|source| Program::preview(&source, &self.index, &self.guid, self.seed));
        exchange(&mut self.details, &mut applied);
        match preview {
            Ok(program) => self.program = program,
            Err(error) => {
                // Dependencies may have disappeared while this draft was closed.
                // The edit and export controls still have the original snapshot.
                self.program = Program {
                    max_time: 1.,
                    ..Program::default()
                };
                self.playing = false;
                self.message = Some(Err(error));
            }
        }
        self.textures = sprites(ctx, &self.program.materials);
        self.visible_layers
            .resize(self.program.emitters.len(), true);
        self.time = self.time.min(self.program.max_time);
        self.last = Instant::now();
    }

    fn dirty(&self) -> bool {
        self.details
            .objects
            .iter()
            .flat_map(|obj| &obj.edits)
            .any(|field| field.changed())
    }
    fn refresh_assets(&mut self, ctx: &egui::Context, root: &Path) -> Result<(), String> {
        self.index = asset_guid_index(root);
        self.rebuild(ctx)
    }
    fn rebuild(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let draft = looks::rendered_source(&self.details)?;
        let next = Program::preview(&draft, &self.index, &self.guid, self.seed)?;
        self.textures = sprites(ctx, &next.materials);
        self.time = self.time.min(next.max_time);
        self.visible_layers.resize(next.emitters.len(), true);
        self.program = next;
        self.applied_values = self
            .details
            .objects
            .iter()
            .flat_map(|obj| &obj.edits)
            .map(|field| field.value.clone())
            .collect();
        Ok(())
    }
    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
        rig: Option<&Rig>,
        fx: Option<&mut crate::postfx::PostFx>,
        export_dir: Option<&Path>,
        protected: &[PathBuf],
    ) {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.09);
        self.last = now;
        if self.playing {
            self.time += dt * self.playback_scale;
            if self.time > self.program.max_time {
                if self.repeat {
                    self.time = self.time.rem_euclid(self.program.max_time);
                } else {
                    self.time = self.program.max_time;
                    self.playing = false;
                }
            }
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        let particle_count = draw_view(ui, self, rig, fx.as_deref());
        ui.horizontal_wrapped(|ui| {
            let label = if self.playing {
                "일시정지"
            } else {
                "재생"
            };
            if ui.add(crate::design::primary_button(ui, label)).clicked() {
                if self.time >= self.program.max_time {
                    self.time = 0.;
                }
                self.playing = !self.playing;
                self.last = Instant::now();
            }
            if ui.button("처음으로").clicked() {
                self.time = 0.;
            }
            if ui
                .button("한 프레임")
                .on_hover_text("1/60초 앞으로")
                .clicked()
            {
                self.playing = false;
                self.time = (self.time + 1. / 60.).min(self.program.max_time);
            }
            ui.spacing_mut().slider_width = (ui.available_width() - 70.).clamp(74., 390.);
            // Format only: `max_decimals` would round the stored time on every frame,
            // which egui reports as a change and would stop playback after one frame.
            let slider = egui::Slider::new(&mut self.time, 0.0..=self.program.max_time)
                .suffix(" s")
                .custom_formatter(|value, _| format!("{value:.3}"));
            if ui.add(slider).changed() {
                self.playing = false;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.playback_scale)
                    .range(0.05..=4.)
                    .speed(0.02)
                    .prefix("속도 ")
                    .suffix("×"),
            );
            if ui
                .add(
                    egui::DragValue::new(&mut self.seed)
                        .prefix("시드 ")
                        .speed(1.),
                )
                .changed()
            {
                self.program.schedule(self.seed);
            }
            if ui.button("화면에 맞춤").clicked() {
                self.camera.zoom = 1.;
                self.camera.fit(&self.program);
            }
            ui.separator();
            ui.checkbox(&mut self.repeat, "반복 재생");
            ui.checkbox(&mut self.grid, "격자");
            if rig.is_some() {
                let lit = self.program.materials.iter().any(|m| m.lit);
                ui.add_enabled(
                    lit,
                    egui::Checkbox::new(&mut self.rig_lighting, "조명 적용"),
                )
                .on_disabled_hover_text("Lit 머티리얼 없음");
            }
        });
        if let Some(fx) = fx {
            if crate::postfx::controls(ui, fx) {
                ui.ctx().request_repaint();
            }
        }
        let active = self.program.emitters.iter().filter(|e| e.enabled).count();
        let unavailable = self.textures.iter().filter(|t| t.substituted).count();
        let muted = crate::design::Palette::ui(ui).secondary;
        ui.label(
            egui::RichText::new(format!(
                "이미터 {active}/{} · 파티클 {particle_count}{}",
                self.program.emitters.len(),
                if self.program.capped {
                    " · 미리보기 한도"
                } else {
                    ""
                }
            ))
            .small()
            .color(muted),
        );
        if unavailable > 0 {
            crate::design::warning_small(ui, format!("대체 텍스처 {unavailable}개 사용 중"));
        }
        ui.collapsing("이미터", |ui| {
            for (i, emitter) in self.program.emitters.iter().enumerate() {
                if let Some(visible) = self.visible_layers.get_mut(i) {
                    let texture = self
                        .program
                        .materials
                        .get(emitter.material)
                        .map_or("기본", |m| m.name.as_str());
                    let text = format!(
                        "{} · {}{}",
                        emitter.name,
                        texture,
                        if emitter.enabled {
                            ""
                        } else {
                            " · 원본에서 비활성"
                        }
                    );
                    ui.add_enabled(emitter.enabled, egui::Checkbox::new(visible, text));
                }
            }
            ui.separator();
            if !self.program.limitations.is_empty() {
                ui.small(format!(
                    "미지원·근사: {}",
                    self.program
                        .limitations
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if ui.button("텍스처 다시 읽기").clicked() {
                self.message = Some(
                    self.refresh_assets(ui.ctx(), root)
                        .map(|_| "텍스처 새로고침 완료".into()),
                );
            }
        });
        ui.separator();
        let dirty = self.dirty();
        ui.horizontal_wrapped(|ui| {
            ui.strong(if dirty {
                "파티클 설정 · 미저장"
            } else {
                "파티클 설정"
            });
            if ui.button("미리보기에 적용").clicked() {
                self.message = Some(self.rebuild(ui.ctx()).map(|_| "적용 완료".into()));
            }
            if ui
                .add_enabled(dirty, egui::Button::new("변경 초기화"))
                .clicked()
            {
                for field in self
                    .details
                    .objects
                    .iter_mut()
                    .flat_map(|obj| &mut obj.edits)
                {
                    field.value.clone_from(&field.original);
                }
                self.message = Some(self.rebuild(ui.ctx()).map(|_| "초기화 완료".into()));
            }
            if ui
                .button("사본 내보내기…")
                .on_hover_text("참조 에셋은 복사하지 않음")
                .clicked()
            {
                let provisional = format!("{}_Studio.prefab", self.entry.name);
                let mut dialog = rfd::FileDialog::new()
                    .set_file_name(&provisional)
                    .add_filter("Unity prefab", &["prefab"]);
                if let Some(dir) = export_dir {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(path) = dialog.save_file() {
                    let path = if path.extension().is_none() {
                        path.with_extension("prefab")
                    } else {
                        path
                    };
                    self.message = Some(
                        crate::files::outside_sources(&path, protected)
                            .and_then(|()| looks::rendered_source(&self.details))
                            .and_then(|source| looks::export_copy(&path, &source))
                            .map(|_| format!("저장: {}", path.display())),
                    );
                }
            }
        });
        if let Some(message) = &self.message {
            match message {
                Ok(text) => {
                    ui.small(text);
                }
                Err(text) => {
                    ui.colored_label(ui.visuals().error_fg_color, text);
                }
            }
        }
        let pending = self
            .details
            .objects
            .iter()
            .flat_map(|obj| &obj.edits)
            .map(|field| field.value.as_str())
            .ne(self.applied_values.iter().map(String::as_str));
        if pending {
            crate::design::warning(ui, "미리보기에 적용되지 않은 변경");
        }
        for (n, object) in self.details.objects.iter_mut().enumerate() {
            egui::CollapsingHeader::new(&object.name)
                .id_salt((n, "vfx-field"))
                .default_open(n == 0)
                .show(ui, |ui| {
                    for (key, value) in &object.fields {
                        ui.small(format!("{key}: {value}"));
                    }
                    egui::Grid::new((n, "vfx-fields"))
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            for field in &mut object.edits {
                                let mut label = egui::RichText::new(&field.label);
                                if field.changed() {
                                    label = label.strong();
                                }
                                ui.label(label);
                                match field.rule {
                                    looks::Rule::Bool => {
                                        let mut enabled = field.value == "1";
                                        if ui.checkbox(&mut enabled, "").changed() {
                                            field.value = if enabled { "1" } else { "0" }.into();
                                        }
                                    }
                                    looks::Rule::Integer { min, max } => {
                                        let mut v = field.value.parse::<i64>().unwrap_or(min);
                                        if ui
                                            .add(egui::DragValue::new(&mut v).range(min..=max))
                                            .changed()
                                        {
                                            field.value = v.to_string();
                                        }
                                    }
                                    looks::Rule::Number { min, max } => {
                                        let mut v = field.value.parse::<f64>().unwrap_or(0.);
                                        if ui
                                            .add(
                                                egui::DragValue::new(&mut v)
                                                    .range(min..=max)
                                                    .speed(0.02),
                                            )
                                            .changed()
                                        {
                                            field.value = v.to_string();
                                        }
                                    }
                                    looks::Rule::Tuple => {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut field.value)
                                                .desired_width(210.),
                                        );
                                        if !field.valid() {
                                            ui.colored_label(
                                                ui.visuals().error_fg_color,
                                                "유한한 Unity 색/벡터 값을 입력하세요.",
                                            );
                                        }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
        }
    }
}

#[derive(Default)]
pub struct VfxStudio {
    selection: Option<PathBuf>,
    session: Option<Session>,
    drafts: HashMap<PathBuf, tempfile::TempPath>,
    error: Option<String>,
}
impl VfxStudio {
    pub fn loaded_path(&self) -> Option<&Path> {
        self.selection.as_deref()
    }

    pub fn dirty_at(&self, path: &Path) -> bool {
        self.selection.as_deref() == Some(path) && self.dirty()
    }
    fn dirty(&self) -> bool {
        self.session.as_ref().is_some_and(Session::dirty)
    }
    pub fn suspend(&mut self) -> Result<(), String> {
        if let Some((path, session)) = self.selection.as_ref().zip(self.session.as_ref()) {
            if session.dirty() {
                use std::io::{BufWriter, Write};
                let mut snapshot = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
                let mut out = BufWriter::new(snapshot.as_file_mut());
                serde_json::to_writer(&mut out, session).map_err(|e| e.to_string())?;
                out.flush().map_err(|e| e.to_string())?;
                drop(out);
                self.drafts.insert(path.clone(), snapshot.into_temp_path());
            }
        }
        self.selection = None;
        self.session = None;
        self.error = None;
        Ok(())
    }
    fn focus(
        &mut self,
        ctx: &egui::Context,
        root: &Path,
        selected: Option<&Path>,
    ) -> Result<(), String> {
        if self.selection.as_deref() == selected {
            return Ok(());
        }
        self.suspend()
            .map_err(|e| format!("편집 임시 저장 실패: {e}"))?;
        self.selection = selected.map(Path::to_owned);
        if let Some(path) = selected {
            let opened = if let Some(snapshot) = self.drafts.get(path) {
                let loaded = fs::File::open(snapshot.to_path_buf())
                    .map_err(|e| e.to_string())
                    .and_then(|file| {
                        serde_json::from_reader::<_, Session>(std::io::BufReader::new(file))
                            .map_err(|e| e.to_string())
                    });
                loaded.map(|mut draft| {
                    draft.restore_preview(ctx, root);
                    self.drafts.remove(path);
                    draft
                })
            } else {
                Session::open(ctx, root, path)
            };
            match opened {
                Ok(session) => self.session = Some(session),
                Err(error) => self.error = Some(error),
            }
        }
        Ok(())
    }
    pub fn reload(&mut self) {
        if let Some(path) = self.selection.take() {
            self.drafts.remove(&path);
        }
        self.session = None;
        self.error = None;
    }
}
pub fn ui(
    ui: &mut egui::Ui,
    state: &mut VfxStudio,
    root: &Path,
    selected: Option<&Path>,
    rig: Option<&Rig>,
    fx: Option<&mut crate::postfx::PostFx>,
    export_dir: Option<&Path>,
    protected: &[PathBuf],
) {
    if let Err(error) = state.focus(ui.ctx(), root, selected) {
        ui.colored_label(ui.visuals().error_fg_color, error);
        return;
    }
    if let Some(session) = &mut state.session {
        session.draw(ui, root, rig, fx, export_dir, protected);
    } else if let Some(error) = &state.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    } else {
        ui.label("선택한 프리팹 없음");
    }
}

#[cfg(test)]
pub(crate) fn fixture_prefab(looping: bool, rate: u16, times: &[f32]) -> String {
    let loop_value = u8::from(looping);
    let duration = if looping { 2.0 } else { 0.4 };
    let mut yaml = format!(
        r#"%YAML 1.1
--- !u!1 &1
GameObject:
  m_Name: TestEmitter
  m_IsActive: 1
--- !u!198 &2
ParticleSystem:
  m_GameObject: {{fileID: 1}}
  lengthInSec: {duration}
  simulationSpeed: 1
  looping: {loop_value}
  prewarm: {loop_value}
  InitialModule:
    enabled: 1
    startLifetime:
      scalar: 0.1
    startSpeed:
      scalar: 2
  SizeModule:
    enabled: 1
    curve:
      minMaxState: 1
      scalar: 1
      maxCurve:
        m_Curve:
        - serializedVersion: 3
          time: 0
          value: 1
          outSlope: 1
        - serializedVersion: 3
          time: 1
          value: 2
          inSlope: 1
  EmissionModule:
    enabled: 1
    rateOverTime:
      scalar: {rate}
    m_Bursts:
"#
    );
    for time in times {
        yaml.push_str(&format!("    - serializedVersion: 2\n      time: {time}\n      cycleCount: 1\n      probability: 1\n"));
    }
    yaml
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_prefab() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let path = root.join("Assets/Synthetic.prefab");
        fs::write(&path, fixture_prefab(false, 0, &[0.])).unwrap();
        (temp, root, path)
    }

    fn live_sprite_textures(ctx: &egui::Context) -> usize {
        ctx.tex_manager()
            .read()
            .allocated()
            .filter(|(_, meta)| meta.name.starts_with("Native media studio"))
            .count()
    }

    #[test]
    fn repeated_dirty_switches_save_edit_state_without_retaining_preview_resources() {
        let (_temp, root, first) = temporary_prefab();
        let ctx = egui::Context::default();
        let mut studio = VfxStudio::default();
        let mut retired = Vec::new();
        for i in 0..32 {
            let path = if i == 0 {
                first.clone()
            } else {
                let path = root.join(format!("Assets/P{i}.prefab"));
                fs::copy(&first, &path).unwrap();
                path
            };
            studio.focus(&ctx, &root, Some(&path)).unwrap();
            let active = studio.session.as_mut().unwrap();
            // Set one value but don't Apply; revisiting the draft must preserve
            // both the input and the old simulation state.
            let field = active
                .details
                .objects
                .iter_mut()
                .flat_map(|obj| &mut obj.edits)
                .find(|field| field.original == "2")
                .unwrap();
            field.value = "3".into();
            assert!(active.dirty());
            retired.extend(active.textures.iter().map(|sprite| sprite.handle.id()));
            assert_eq!(live_sprite_textures(&ctx), 1);
        }
        studio.focus(&ctx, &root, None).unwrap();
        let delta = ctx.tex_manager().write().take_delta();
        assert_eq!(live_sprite_textures(&ctx), 0);
        assert_eq!(delta.free, retired);
        assert_eq!(studio.drafts.len(), 32);
        let snapshot = studio.drafts[&first].to_path_buf();
        let content: serde_json::Value =
            serde_json::from_slice(&fs::read(&snapshot).unwrap()).unwrap();
        for key in ["index", "program", "textures", "filtered"] {
            assert!(content.get(key).is_none());
        }
        fs::write(&first, fixture_prefab(true, 99, &[])).unwrap();
        studio.focus(&ctx, &root, Some(&first)).unwrap();
        assert!(!snapshot.exists());
        let restored = studio.session.as_ref().unwrap();
        let fields = || restored.details.objects.iter().flat_map(|obj| &obj.edits);
        assert!(fields().any(|field| field.original == "2" && field.value == "3"));
        assert!(
            fields()
                .map(|f| &f.value)
                .ne(restored.applied_values.iter())
        );
        assert_eq!(restored.program.emitters.len(), 1);
        assert!(!restored.program.emitters[0].looping);
    }

    #[test]
    fn materials_reuse_a_single_png_and_hdr_buffer() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("atlas.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([255; 4]))
            .save(&path)
            .unwrap();
        let materials = (0..20)
            .map(|i| SpriteMaterial {
                name: format!("Material {i}"),
                texture: Some(path.clone()),
                ..SpriteMaterial::default()
            })
            .collect::<Vec<_>>();
        let ctx = egui::Context::default();
        let textures = sprites(&ctx, &materials);
        assert_eq!(live_sprite_textures(&ctx), 1);
        assert_eq!(
            ctx.tex_manager()
                .read()
                .meta(textures[0].handle.id())
                .unwrap()
                .bytes_used(),
            1024
        );
        assert!(
            textures
                .iter()
                .all(|sprite| Rc::ptr_eq(&textures[0].hdr, &sprite.hdr))
        );
        drop(textures);
        assert_eq!(live_sprite_textures(&ctx), 0);
    }

    const LEAF: &str = "11111111111111111111111111111111";
    const MID: &str = "22222222222222222222222222222222";
    const WRAPPER: &str = "33333333333333333333333333333333";

    fn put_prefab(root: &Path, name: &str, guid: &str, source: &str) -> PathBuf {
        let path = root.join(format!("Assets/{name}.prefab"));
        fs::write(&path, source).unwrap();
        fs::write(crate::files::meta_path(&path), format!("guid: {guid}\n")).unwrap();
        path
    }

    fn instance(id: i64, source: &str, parent: i64, properties: &[(i64, &str, &str)]) -> String {
        let mut text = format!(
            r#"--- !u!1001 &{id}
PrefabInstance:
  m_Modification:
    m_TransformParent: {{fileID: {parent}}}
    m_Modifications:
"#
        );
        for (target, property, value) in properties {
            text.push_str(&format!("    - target: {{fileID: {target}, guid: {source}, type: 3}}\n      propertyPath: {property}\n      value: {value}\n      objectReference: {{fileID: 0}}\n"));
        }
        text.push_str(&format!("    m_RemovedComponents: []\n    m_RemovedGameObjects: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {source}, type: 3}}\n"));
        text
    }

    fn stub(class: u16, id: i64, source: &str, target: i64, owner: i64) -> String {
        format!(
            "--- !u!{class} &{id} stripped\nComponent:\n  m_CorrespondingSourceObject: {{fileID: {target}, guid: {source}, type: 3}}\n  m_PrefabInstance: {{fileID: {owner}}}\n"
        )
    }

    fn hierarchy(file_id: i64, owner: i64, parent: i64, x: f32) -> String {
        format!(
            "--- !u!4 &{file_id}\nTransform:\n  m_GameObject: {{fileID: {owner}}}\n  m_Father: {{fileID: {parent}}}\n  m_LocalPosition: {{x: {x}, y: 0, z: 0}}\n  m_LocalScale: {{x: 1, y: 1, z: 1}}\n  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n"
        )
    }

    #[test]
    fn nested_wrappers_instantiate_particles_with_isolated_overrides_and_parent_pose() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let leaf = fixture_prefab(false, 0, &[0.]) + &hierarchy(3, 1, 0, 2.);
        put_prefab(&root, "Leaf", LEAF, &leaf);
        let middle = instance(
            40,
            LEAF,
            0,
            &[(1, "m_Name", "Middle Smoke"), (3, "m_LocalPosition.x", "3")],
        ) + &stub(4, 55, LEAF, 3, 40)
            + &stub(198, 56, LEAF, 2, 40);
        put_prefab(&root, "Mid", MID, &middle);
        let wrapper = hierarchy(3, 9, 0, 10.)
            + &instance(
                70,
                MID,
                3,
                &[
                    (55, "m_LocalPosition.x", "5"),
                    (56, "InitialModule.startLifetime.scalar", "0.35"),
                ],
            )
            + &instance(
                71,
                LEAF,
                0,
                &[
                    (1, "m_Name", "Second"),
                    (3, "m_LocalPosition.x", "-2"),
                    (1, "m_IsActive", "0"),
                ],
            )
            + &stub(198, 99, LEAF, 2, 71);
        let path = put_prefab(&root, "Wrapper", WRAPPER, &wrapper);
        // This name is discovered without a stripped ParticleSystem on its root.
        let only_reference = instance(80, MID, 0, &[]);
        let only_path = put_prefab(
            &root,
            "OnlyReference",
            "44444444444444444444444444444444",
            &only_reference,
        );
        assert!(looks::discover(&root).unwrap().iter().any(
            |entry| entry.kind == LookKind::Vfx && root.join(&entry.relative_path) == only_path
        ));

        let ctx = egui::Context::default();
        let mut session = Session::open(&ctx, &root, &path).unwrap();
        assert_eq!(
            session.program.emitters.len(),
            2,
            "stripped records are not additional emitters"
        );
        let middle = session
            .program
            .emitters
            .iter()
            .find(|e| e.name == "Middle Smoke")
            .unwrap();
        assert!((middle.transform.pos.0 - 15.).abs() < 0.001);
        assert!(
            middle.visible(middle.births[0], 0.2).is_some(),
            "the outer instance lengthened the particle lifetime"
        );
        let second = session
            .program
            .emitters
            .iter()
            .find(|e| e.name == "Second")
            .unwrap();
        assert_eq!(second.transform.pos.0, -2.);
        assert!(second.births.is_empty(), "this instance alone is inactive");
        assert!(
            session.program.limitations.is_empty(),
            "{:?}",
            session.program.limitations
        );
        session.rebuild(&ctx).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), wrapper);
    }

    #[test]
    fn cyclic_or_missing_nested_sources_do_not_hide_local_particles() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let source = fixture_prefab(false, 0, &[0.])
            + &instance(30, WRAPPER, 0, &[])
            + &instance(31, MID, 0, &[]);
        put_prefab(&root, "Cycle", WRAPPER, &source);
        let index = asset_guid_index(&root);
        let program = Program::preview(&source, &index, WRAPPER, 16).unwrap();
        assert_eq!(program.emitters.len(), 1);
        assert!(program.limitations.iter().any(|w| w.contains("cycle")));
        assert!(
            program
                .limitations
                .iter()
                .any(|w| w.contains("could not be loaded"))
        );
        let stripped = stub(198, 99, MID, 2, 7);
        assert!(Program::parse(&stripped, &index, 16).is_err());
    }

    #[test]
    fn prefab_parses_and_births_visible_particles() {
        let source = fixture_prefab(false, 0, &[0.]);
        let program = Program::parse(&source, &HashMap::new(), 16).unwrap();
        assert_eq!(program.emitters.len(), 1);
        let emitter = &program.emitters[0];
        assert_eq!(emitter.name, "TestEmitter");
        assert_eq!(emitter.bursts.len(), 1);
        assert_eq!(emitter.births.len(), 1);
        assert_eq!(emitter.births[0].time, 0.);
        assert!(emitter.visible(emitter.births[0], 0.035).is_some());
        assert!(emitter.visible(emitter.births[0], 0.2).is_none());
    }

    #[test]
    fn native_playback_rebuild_is_deterministic_and_curve_is_interpolated() {
        let source = fixture_prefab(false, 0, &[0.]);
        let mut program = Program::parse(&source, &HashMap::new(), 18).unwrap();
        let flash = &program.emitters[0];
        let birth = flash.births[0];
        let p = flash.visible(birth, 0.03).unwrap();
        assert!((flash.size_over.sample(0.3, 0.5) - 1.3).abs() < 0.002);
        program.schedule(18);
        let after = program.emitters[0]
            .visible(program.emitters[0].births[0], 0.03)
            .unwrap();
        assert_eq!(p.position, after.position);
        assert_eq!(p.size, after.size);
        program.schedule(19);
        assert_ne!(birth.random, program.emitters[0].births[0].random);
    }

    #[test]
    fn descendant_transform_and_prefab_draft_keep_source_intact() {
        let (_temp, root, path) = temporary_prefab();
        let entry = LookEntry {
            relative_path: path.strip_prefix(&root).unwrap().into(),
            name: "Synthetic".into(),
            kind: LookKind::Vfx,
        };
        let mut details = looks::inspect(&root, &entry).unwrap();
        let before = details.source.as_ref().unwrap().clone();
        let speed = details.objects[0]
            .edits
            .iter_mut()
            .find(|f| f.label == "Simulation speed")
            .unwrap();
        speed.value = "0.5".into();
        let draft = looks::rendered_source(&details).unwrap();
        assert!(draft.contains("  simulationSpeed: 0.5"));
        assert_eq!(fs::read_to_string(path).unwrap(), before);
        let program = Program::parse(&draft, &HashMap::new(), 24).unwrap();
        let flash = &program.emitters[0];
        assert!((flash.sim_speed - 0.5).abs() < 0.0001);
        assert!(flash.visible(flash.births[0], 0.15).is_some());
        let root = Transform {
            pos: V3(1., 2., 3.),
            rot: Q::euler(V3(0., 90., 0.)),
            scale: V3::ONE,
        };
        let child = root.child(Transform {
            pos: V3::Z,
            ..Default::default()
        });
        assert!((child.pos - V3(2., 2., 3.)).len() < 0.001);
    }

    #[test]
    fn continuous_emission_prewarms_and_repeats() {
        let program = Program::parse(&fixture_prefab(true, 22, &[]), &HashMap::new(), 29).unwrap();
        let emitter = &program.emitters[0];
        assert!(emitter.prewarm && emitter.looping);
        let continuous = emitter
            .births
            .iter()
            .filter(|b| b.time >= 0. && b.time < 2.)
            .count();
        assert!(
            (42..=45).contains(&continuous),
            "{continuous} births at 22/s"
        );
        assert!(
            emitter
                .births
                .iter()
                .any(|b| b.time < 0. && emitter.visible(*b, 0.).is_some())
        );
        assert!(emitter.births.iter().any(|b| b.time > 2.));
    }

    #[test]
    fn staggered_bursts_do_not_use_a_continuous_rate() {
        let program =
            Program::parse(&fixture_prefab(false, 0, &[0., 0.12]), &HashMap::new(), 123).unwrap();
        let emitter = &program.emitters[0];
        assert_eq!(emitter.bursts.len(), 2);
        assert_eq!(emitter.births.len(), 2);
        assert_eq!(emitter.rate.upper(), 0.);
        let second = emitter.births[1];
        assert!((second.time - emitter.births[0].time - 0.12).abs() < 0.0002);
        assert!(emitter.visible(second, second.time - 0.01).is_none());
        assert!(emitter.visible(second, second.time + 0.01).is_some());
    }
    #[test]
    fn egui_particle_panel_emits_native_sprite_meshes() {
        let (_temp, root, path) = temporary_prefab();
        let ctx = egui::Context::default();
        let mut studio = VfxStudio::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 650.))),
            ..Default::default()
        };
        let output = ctx.run(input.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::ui(ui, &mut studio, &root, Some(&path), None, None, None, &[])
            });
        });
        assert!(!output.textures_delta.set.is_empty());
        let session = studio
            .session
            .as_mut()
            .expect("the particle pane selected a real prefab");
        session.playing = false;
        session.time = 0.035;
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::ui(ui, &mut studio, &root, Some(&path), None, None, None, &[])
            });
        });
        assert!(output.shapes.iter().any(
            |entry| matches!(&entry.shape,egui::Shape::Mesh(mesh) if !mesh.indices.is_empty())
        ));
    }
    #[test]
    fn playback_keeps_running_across_frames() {
        let (_temp, root, path) = temporary_prefab();
        let ctx = egui::Context::default();
        let mut studio = VfxStudio::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 650.))),
            ..Default::default()
        };
        let frame = |studio: &mut VfxStudio| {
            let _ = ctx.run(input.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    super::ui(ui, studio, &root, Some(&path), None, None, None, &[])
                });
            });
        };
        frame(&mut studio);
        let session = studio.session.as_mut().expect("a real prefab");
        assert!(session.playing, "a newly opened prefab plays");
        // A time that is not a multiple of 1 ms, as real frame deltas produce.
        session.time = 0.012_345;
        session.last = Instant::now();
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(5));
            frame(&mut studio);
        }
        let session = studio.session.as_ref().unwrap();
        assert!(
            session.playing,
            "the timeline slider must not pause playback"
        );
        assert!(session.time > 0.012_345, "time advances while playing");
    }
    #[test]
    fn hdr_sprite_compositing_preserves_headroom_and_uploads_filtered_texture() {
        let mut pixel = [0.25; 3];
        blend_hdr(&mut pixel, [0.5, 0.5, 0.5, 0.5], [6., 2., 1., 0.5], true);
        assert_eq!(pixel, [1.75, 0.75, 0.5]); // No pre-post 8-bit clamp.
        let (_tmp, root, path) = temporary_prefab();
        let ctx = egui::Context::default();
        let mut studio = VfxStudio::default();
        let mut fx = crate::postfx::PostFx {
            enabled: true,
            bloom: 1.0,
            exposure: 1.0,
            ..Default::default()
        };
        let mut render = |studio: &mut VfxStudio| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 650.))),
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    super::ui(
                        ui,
                        studio,
                        &root,
                        Some(&path),
                        None,
                        Some(&mut fx),
                        None,
                        &[],
                    );
                });
            })
        };
        let _ = render(&mut studio);
        let session = studio.session.as_mut().unwrap();
        session.playing = false;
        session.time = 0.035;
        let output = render(&mut studio);
        let texture = studio.session.as_ref().unwrap().filtered.as_ref().unwrap();
        assert!(
            output
                .textures_delta
                .set
                .iter()
                .any(|(id, _)| *id == texture.id())
        );
    }

    #[test]
    fn additive_vertex_preserves_color_with_zero_alpha() {
        let pixel = vertex_color([1., 0.2, 0.01, 0.5], true);
        assert_eq!(pixel.a(), 0);
        assert!(pixel.r() > 120 && pixel.g() > 20);
        let regular = vertex_color([1., 0.2, 0.01, 0.5], false);
        assert!(regular.a() > 120);
    }
}
