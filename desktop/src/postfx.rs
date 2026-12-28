//! URP-inspired preview effects. Operates on linear floating-point RGB before
//! output encoding. Does not run Unity's camera/Volume stack or its GPU shaders.
use crate::looks::{self, YDoc};
use eframe::egui;
use serde::{Deserialize, Serialize};

pub(crate) type Rgb = [f32; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    #[default]
    None,
    Neutral,
    AcesApprox,
}
impl Tone {
    fn name(self) -> &'static str {
        match self {
            Self::None => "없음",
            Self::Neutral => "Neutral 근사",
            Self::AcesApprox => "ACES 근사",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostFx {
    pub enabled: bool,
    pub bloom: f32,
    pub threshold: f32,
    pub scatter: f32,
    pub bloom_clamp: f32,
    pub bloom_tint: Rgb,
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub filter: Rgb,
    pub tone: Tone,
    pub vignette: f32,
    pub vignette_color: Rgb,
    pub vignette_center: [f32; 2],
    pub smoothness: f32,
}
impl Default for PostFx {
    fn default() -> Self {
        Self {
            enabled: false,
            bloom: 0.,
            threshold: 0.9,
            scatter: 0.7,
            bloom_clamp: 65_472.,
            bloom_tint: [1.; 3],
            exposure: 0.,
            contrast: 0.,
            saturation: 0.,
            filter: [1.; 3],
            tone: Tone::None,
            vignette: 0.,
            vignette_color: [0.; 3],
            vignette_center: [0.5; 2],
            smoothness: 0.2,
        }
    }
}

impl PostFx {
    pub fn affects_frame(&self) -> bool {
        self.enabled
            && (self.bloom > 0.
                || self.vignette > 0.
                || self.exposure != 0.
                || self.contrast != 0.
                || self.saturation != 0.
                || self.filter != [1.; 3]
                || self.tone != Tone::None)
    }
}

pub fn controls(ui: &mut egui::Ui, fx: &mut PostFx) -> bool {
    let before = fx.clone();
    egui::CollapsingHeader::new("URP 후처리")
        .id_salt("urp-preview")
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut fx.enabled, "후처리 사용")
                    .on_hover_text("근사 미리보기 · Unity Volume 블렌딩 미적용");
                if ui.button("Bloom 샘플").clicked() {
                    *fx = PostFx {
                        enabled: true,
                        bloom: 0.55,
                        threshold: 0.65,
                        tone: Tone::AcesApprox,
                        ..PostFx::default()
                    };
                }
                if ui.button("초기화").clicked() {
                    *fx = PostFx::default();
                }
            });
            ui.add_enabled_ui(fx.enabled, |ui| {
                ui.add(egui::Slider::new(&mut fx.bloom, 0.0..=3.0).text("Bloom 강도"));
                ui.add(egui::Slider::new(&mut fx.threshold, 0.0..=5.0).text("Bloom 임계값"));
                ui.add(egui::Slider::new(&mut fx.scatter, 0.0..=1.0).text("Bloom 퍼짐"));
                ui.add(egui::Slider::new(&mut fx.exposure, -8.0..=8.0).text("노출 (EV)"));
                ui.add(egui::Slider::new(&mut fx.contrast, -100.0..=100.0).text("대비"));
                ui.add(egui::Slider::new(&mut fx.saturation, -100.0..=100.0).text("채도"));
                ui.add(egui::Slider::new(&mut fx.vignette, 0.0..=1.0).text("비네트"));
                egui::ComboBox::from_id_salt("preview-tonemap")
                    .selected_text(fx.tone.name())
                    .show_ui(ui, |ui| {
                        for tone in [Tone::None, Tone::Neutral, Tone::AcesApprox] {
                            ui.selectable_value(&mut fx.tone, tone, tone.name());
                        }
                    });
            });
        });
    *fx != before
}

fn bounded(value: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(lo, hi)
    } else {
        fallback
    }
}

pub fn srgb_to_linear(x: f32) -> f32 {
    let x = x.max(0.);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

pub fn encode(x: f32) -> u8 {
    let x = bounded(x, 0., 1., 0.);
    ((if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    }) * 255.)
        .round() as u8
}

fn tone_map(x: f32, mode: Tone) -> f32 {
    let x = x.clamp(0., 65_472.);
    match mode {
        Tone::None => x,
        Tone::Neutral => {
            let curve = |x: f32| {
                ((x * (0.2 * x + 0.24) + 0.002) / (x * (0.2 * x + 0.4) + 0.03)) - 0.002 / 0.03
            };
            curve(x) / curve(5.3)
        }
        // Fitted display curve, not the Unity/ACES reference color transforms.
        Tone::AcesApprox => x * (2.51 * x + 0.03) / (x * (2.43 * x + 0.59) + 0.14),
    }
}
fn luma(rgb: Rgb) -> f32 {
    rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722
}

fn blur(input: &[Rgb], output: &mut [Rgb], w: usize, h: usize, radius: usize, horizontal: bool) {
    let (major, minor) = if horizontal { (w, h) } else { (h, w) };
    let idx = |p, s| if horizontal { s * w + p } else { p * w + s };
    let inv = 1. / (radius * 2 + 1) as f32;
    for s in 0..minor {
        let mut sum = [0.; 3];
        for j in 0..=radius * 2 {
            let p = j.saturating_sub(radius).min(major - 1);
            let pixel = input[idx(p, s)];
            for c in 0..3 {
                sum[c] += pixel[c];
            }
        }
        for p in 0..major {
            output[idx(p, s)] = sum.map(|c| c * inv);
            let from = input[idx(p.saturating_sub(radius), s)];
            let to = input[idx((p + radius + 1).min(major - 1), s)];
            for c in 0..3 {
                sum[c] += to[c] - from[c];
            }
        }
    }
}

fn bloom_buffer(frame: &[Rgb], w: usize, h: usize, settings: &PostFx) -> (Vec<Rgb>, usize, usize) {
    const STEP: usize = 4;
    let (bw, bh) = (w.div_ceil(STEP), h.div_ceil(STEP));
    let threshold = srgb_to_linear(bounded(settings.threshold, 0., 32., 0.9));
    let clamp = bounded(settings.bloom_clamp, 0., 65_472., 65_472.);
    let knee = (threshold * 0.5).max(0.0001);
    let mut pyramid = vec![[0.; 3]; bw * bh];
    for by in 0..bh {
        for bx in 0..bw {
            let mut sum = [0.; 3];
            let mut n = 0.;
            for y in by * STEP..((by + 1) * STEP).min(h) {
                for x in bx * STEP..((bx + 1) * STEP).min(w) {
                    let sample = frame[y * w + x].map(|c| bounded(c, 0., clamp, 0.));
                    let peak = sample[0].max(sample[1]).max(sample[2]);
                    let soft = (peak - threshold + knee).clamp(0., 2. * knee);
                    let weight =
                        (peak - threshold).max(soft * soft / (4. * knee)) / peak.max(0.0001);
                    for c in 0..3 {
                        sum[c] += sample[c] * weight;
                    }
                    n += 1.;
                }
            }
            pyramid[by * bw + bx] = sum.map(|x| x / n);
        }
    }
    let radius = (1.0 + bounded(settings.scatter, 0., 1., 0.7) * (bw.min(bh) as f32 * 0.125))
        .round() as usize;
    let mut temp = vec![[0.; 3]; bw * bh];
    for _ in 0..2 {
        blur(&pyramid, &mut temp, bw, bh, radius, true);
        blur(&temp, &mut pyramid, bw, bh, radius, false);
    }
    (pyramid, bw, bh)
}

pub fn bilinear<const N: usize>(data: &[[f32; N]], w: usize, h: usize, x: f32, y: f32) -> [f32; N] {
    let x = x.clamp(0., (w - 1) as f32);
    let y = y.clamp(0., (h - 1) as f32);
    let (ix, iy) = (x as usize, y as usize);
    let (fx, fy) = (x - ix as f32, y - iy as f32);
    let (jx, jy) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
    std::array::from_fn(|c| {
        let a = data[iy * w + ix][c];
        let b = data[iy * w + jx][c];
        let d = data[jy * w + ix][c];
        let e = data[jy * w + jx][c];
        (a + (b - a) * fx) * (1. - fy) + (d + (e - d) * fx) * fy
    })
}

pub fn finish_rgba(frame: &[Rgb], w: usize, h: usize, settings: &PostFx) -> Vec<u8> {
    if w == 0 || h == 0 || w > 2048 || h > 2048 || frame.len() != w * h {
        return Vec::new();
    }
    let intensity = bounded(settings.bloom, 0., 10., 0.);
    let active = settings.affects_frame();
    let bloom = (active && intensity > 0.).then(|| bloom_buffer(frame, w, h, settings));
    let exposure = 2_f32.powf(bounded(settings.exposure, -16., 16., 0.));
    let contrast = 1. + bounded(settings.contrast, -100., 100., 0.) / 100.;
    let saturation = 1. + bounded(settings.saturation, -100., 100., 0.) / 100.;
    let vignette = bounded(settings.vignette, 0., 1., 0.);
    let smooth = bounded(settings.smoothness, 0.01, 1., 0.2);
    let bloom_tint = settings.bloom_tint.map(|v| bounded(v, 0., 8., 1.));
    let filter = settings.filter.map(|v| bounded(v, 0., 16., 1.));
    let mut output = Vec::with_capacity(frame.len() * 4);
    for (i, &rgb) in frame.iter().enumerate() {
        let mut rgb = rgb.map(|v| bounded(v, 0., 65_472., 0.));
        if active {
            let x = (i % w) as f32 + 0.5;
            let y = (i / w) as f32 + 0.5;
            if let Some((map, bw, bh)) = &bloom {
                let glow = bilinear(
                    map,
                    *bw,
                    *bh,
                    x * (*bw as f32 / w as f32) - 0.5,
                    y * (*bh as f32 / h as f32) - 0.5,
                );
                for c in 0..3 {
                    rgb[c] += glow[c].max(0.) * intensity * bloom_tint[c];
                }
            }
            for c in 0..3 {
                rgb[c] *= exposure * filter[c];
                if (contrast - 1.).abs() > 1e-5 {
                    rgb[c] = 0.18 * (rgb[c] / 0.18).max(1e-6).powf(contrast);
                }
            }
            let luminance = luma(rgb);
            for c in &mut rgb {
                *c = tone_map(
                    (luminance + (*c - luminance) * saturation).max(0.),
                    settings.tone,
                );
            }
            if vignette > 0. {
                let dx = (x / w as f32 - bounded(settings.vignette_center[0], 0., 1., 0.5)) * 2.;
                let dy =
                    (1. - y / h as f32 - bounded(settings.vignette_center[1], 0., 1., 0.5)) * 2.;
                let distance = (dx * dx + dy * dy).sqrt();
                let f = ((distance - (1. - smooth)) / smooth).clamp(0., 1.);
                let amount = vignette * f * f * (3. - 2. * f);
                for (i, v) in rgb.iter_mut().enumerate() {
                    *v = *v * (1. - amount)
                        + bounded(settings.vignette_color[i], 0., 1., 0.) * amount;
                }
            }
        }
        output.extend([encode(rgb[0]), encode(rgb[1]), encode(rgb[2]), 255]);
    }
    output
}

const VOLUME_PROFILE: &str = "d7fd9488000d3734a9e00ee676215985";
const BLOOM: &str = "0b2db86121404754db890f4c8dfe81b2";
const ADJUSTMENTS: &str = "66f335fb1ffd8684294ad653bf1c7564";
const TONEMAPPING: &str = "97c23e3b12dc18c42a140437e53d3951";
const VIGNETTE: &str = "899c54efeace73346a0a16faa3afe726";

fn script(doc: &YDoc<'_>) -> Option<String> {
    (doc.id == "114")
        .then(|| {
            doc.top("m_Script")
                .and_then(|value| looks::guids(value).into_iter().next())
        })
        .flatten()
}
fn parameter<'a>(doc: &YDoc<'a>, name: &str) -> Option<&'a str> {
    let block = doc.block(doc.root(), 2, name)?;
    if !matches!(
        doc.value(block.clone(), 4, "m_OverrideState"),
        Some("1" | "true")
    ) {
        return None;
    }
    doc.value(block, 4, "m_Value")
}
fn scalar(doc: &YDoc<'_>, name: &str) -> Option<f32> {
    parameter(doc, name)?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}
fn tuple<const N: usize>(doc: &YDoc<'_>, name: &str, keys: [&str; N]) -> Option<[f32; N]> {
    let value = parameter(doc, name)?.trim_matches(['{', '}']);
    let mut out = [0.; N];
    for (i, key) in keys.into_iter().enumerate() {
        let raw = value.split(',').find_map(|part| {
            let (name, value) = part.split_once(':')?;
            (name.trim() == key).then_some(value.trim())
        })?;
        out[i] = raw.parse::<f32>().ok().filter(|x| x.is_finite())?;
    }
    Some(out)
}
fn ptr(text: &str) -> Option<&str> {
    let text = text.split_once("{fileID:")?.1;
    let id = text.split([',', '}']).next()?.trim();
    (!id.is_empty() && id != "0").then_some(id)
}

#[derive(Debug)]
pub struct Imported {
    pub fx: PostFx,
    pub applied: Vec<&'static str>,
    pub unsupported: usize,
}
pub fn profile(source: &str) -> Option<Imported> {
    let docs = looks::docs(source);
    let profile = docs
        .iter()
        .find(|doc| script(doc).as_deref() == Some(VOLUME_PROFILE))?;
    let ids = profile
        .block(profile.root(), 2, "components")?
        .filter_map(|i| ptr(profile.lines[i].body))
        .collect::<std::collections::BTreeSet<_>>();
    let mut result = Imported {
        fx: PostFx::default(),
        applied: Vec::new(),
        unsupported: 0,
    };
    macro_rules! copy {
        ($doc:expr,$key:literal,$target:ident,$fun:ident $(,$keys:expr)?) => {
            if let Some(x)=$fun($doc,$key $(,$keys)?) { result.fx.$target=x; }
        }
    }
    for doc in docs.iter().filter(|d| {
        d.id == "114" && ids.contains(d.file_id) && !matches!(d.top("active"), Some("0" | "false"))
    }) {
        match script(doc).as_deref() {
            Some(BLOOM) => {
                copy!(doc, "intensity", bloom, scalar);
                copy!(doc, "threshold", threshold, scalar);
                copy!(doc, "scatter", scatter, scalar);
                copy!(doc, "clamp", bloom_clamp, scalar);
                copy!(doc, "tint", bloom_tint, tuple, ["r", "g", "b"]);
                result.applied.push("Bloom");
            }
            Some(ADJUSTMENTS) => {
                copy!(doc, "postExposure", exposure, scalar);
                copy!(doc, "contrast", contrast, scalar);
                copy!(doc, "saturation", saturation, scalar);
                copy!(doc, "colorFilter", filter, tuple, ["r", "g", "b"]);
                if scalar(doc, "hueShift").is_some_and(|x| x != 0.) {
                    result.unsupported += 1;
                }
                result.applied.push("Color Adjustments");
            }
            Some(TONEMAPPING) => {
                result.fx.tone = match parameter(doc, "mode") {
                    Some("1") => Tone::Neutral,
                    Some("2") => Tone::AcesApprox,
                    _ => Tone::None,
                };
                result.applied.push("Tonemapping");
            }
            Some(VIGNETTE) => {
                copy!(doc, "intensity", vignette, scalar);
                copy!(doc, "smoothness", smoothness, scalar);
                copy!(doc, "color", vignette_color, tuple, ["r", "g", "b"]);
                copy!(doc, "center", vignette_center, tuple, ["x", "y"]);
                result.applied.push("Vignette");
            }
            _ => result.unsupported += 1,
        }
    }
    result.fx.enabled = !result.applied.is_empty();
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bloom_only_spreads_highlights_and_adjustments_follow_hdr_pass() {
        let (w, h) = (40, 40);
        let mut hdr = vec![[0.02; 3]; w * h];
        hdr[20 * w + 20] = [8.0, 2.0, 0.2];
        let fx = PostFx {
            enabled: true,
            bloom: 1.0,
            threshold: 1.0,
            tone: Tone::AcesApprox,
            ..Default::default()
        };
        let off = finish_rgba(&hdr, w, h, &PostFx::default());
        let on = finish_rgba(&hdr, w, h, &fx);
        let no_bloom = finish_rgba(
            &hdr,
            w,
            h,
            &PostFx {
                bloom: 0.,
                ..fx.clone()
            },
        );
        let neighbor = (20 * w + 22) * 4;
        assert!(
            on[neighbor] > no_bloom[neighbor],
            "light spread to a different pixel"
        );
        assert_eq!(off[(20 * w + 20) * 4], 255);
        assert_eq!(on[neighbor + 3], 255);
        let under = vec![[0.04; 3]; w * h];
        assert_eq!(
            finish_rgba(&under, w, h, &fx),
            finish_rgba(
                &under,
                w,
                h,
                &PostFx {
                    bloom: 0.,
                    ..fx.clone()
                }
            )
        );
        let exposed = finish_rgba(
            &under,
            w,
            h,
            &PostFx {
                exposure: 2.,
                ..fx.clone()
            },
        );
        assert!(exposed[0] > finish_rgba(&under, w, h, &fx)[0]);
        assert!(finish_rgba(&hdr, usize::MAX, h, &fx).is_empty());
    }

    #[test]
    fn volume_uses_only_listed_active_components_and_enabled_parameters() {
        let yaml = format!(
            r#"
--- !u!114 &5
MonoBehaviour:
  m_Script: {{fileID: 11500000, guid: {VOLUME_PROFILE}, type: 3}}
  components:
  - {{fileID: 10}}
  - {{fileID: -11}}
  - {{fileID: 12}}
--- !u!114 &10
MonoBehaviour:
  m_Script: {{fileID: 11500000, guid: {BLOOM}, type: 3}}
  active: 1
  intensity:
    m_OverrideState: 1
    m_Value: 1.2
  threshold:
    m_OverrideState: 0
    m_Value: 9
--- !u!114 &-11
MonoBehaviour:
  m_Script: {{fileID: 11500000, guid: {TONEMAPPING}, type: 3}}
  active: 1
  mode:
    m_OverrideState: 1
    m_Value: 2
--- !u!114 &12
MonoBehaviour:
  m_Script: {{fileID: 11500000, guid: {ADJUSTMENTS}, type: 3}}
  active: 0
  postExposure:
    m_OverrideState: 1
    m_Value: 9
--- !u!114 &13
MonoBehaviour:
  m_Script: {{fileID: 11500000, guid: {ADJUSTMENTS}, type: 3}}
  active: 1
  postExposure:
    m_OverrideState: 1
    m_Value: 3
"#
        );
        let resolved = profile(&yaml).unwrap();
        assert!(resolved.fx.affects_frame());
        assert_eq!(resolved.fx.bloom, 1.2);
        assert_eq!(resolved.fx.threshold, 0.9);
        assert_eq!(resolved.fx.tone, Tone::AcesApprox);
        assert_eq!(resolved.fx.exposure, 0.);
        assert_eq!(resolved.applied.len(), 2);
    }
}
