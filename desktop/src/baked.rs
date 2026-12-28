//! Read-only inspection of Unity's baked output in a local workspace.
use crate::{files, latest::Latest};
use eframe::egui;
use std::{
    collections::BTreeSet,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::Duration,
};

const MAX_IMAGE: u64 = 96 * 1024 * 1024;
const MAX_ROWS: usize = 1200;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Kind {
    LightingData,
    Color,
    Direction,
    Mask,
    Reflection,
    Probe,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::LightingData => "Lighting Data",
            Self::Color => "컬러 라이트맵",
            Self::Direction => "방향 라이트맵",
            Self::Mask => "섀도 마스크",
            Self::Reflection => "반사 프로브",
            Self::Probe => "베이크된 프로브 데이터",
        }
    }
}

#[derive(Clone, Debug)]
struct Artifact {
    path: String,
    kind: Kind,
    bytes: u64,
    priority: u8,
    lfs: bool,
}

#[derive(Default)]
struct Report {
    artifacts: Vec<Artifact>,
    external: BTreeSet<String>,
    resolved: BTreeSet<String>,
    capped: bool,
}

fn artifact_kind(path: &Path) -> Option<Kind> {
    let stem = path.file_stem()?.to_str()?.to_ascii_lowercase();
    let ext = files::extension(path);
    let texture = matches!(ext.as_str(), "exr" | "png" | "hdr");
    if ext == "lightingdata" || (ext == "asset" && stem.starts_with("lightingdata")) {
        Some(Kind::LightingData)
    } else if texture && (stem.contains("lightmap") || stem.contains("shadowmask")) {
        if stem.contains("shadowmask") || stem.ends_with("_mask") {
            Some(Kind::Mask)
        } else if stem.ends_with("_dir") || stem.contains("direction") {
            Some(Kind::Direction)
        } else {
            Some(Kind::Color)
        }
    } else if texture && (stem.contains("reflectionprobe") || stem.contains("reflectioncubemap")) {
        Some(Kind::Reflection)
    } else if matches!(ext.as_str(), "asset" | "bytes" | "brg")
        && (stem.starts_with("lightprobes") || stem.starts_with("probevolumebaked"))
    {
        Some(Kind::Probe)
    } else {
        None
    }
}

fn scene_data_guids(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| {
            let raw = line.trim().strip_prefix("m_LightingDataAsset:")?;
            let guid = raw.split_once("guid:")?.1.split([',', '}']).next()?.trim();
            if !files::is_guid(guid) || guid.starts_with("0000000000000000") {
                return None;
            }
            Some(guid.to_ascii_lowercase())
        })
        .collect()
}

fn scan(root: &Path, scene: Option<&Path>) -> files::Result<Report> {
    let root = root.canonicalize().map_err(files::err)?;
    let assets = files::inside(&root, "Assets")?;
    let scene = scene
        .filter(|path| files::extension(path) == "unity")
        .and_then(|path| path.strip_prefix(&root).ok())
        .map(|path| files::inside(&root, &files::slash(path)))
        .transpose()?;
    let mut result = Report {
        ..Default::default()
    };
    let scene_dir = scene.as_ref().map(|p| p.with_extension(""));
    if let Some(scene) = scene.as_ref() {
        // Unity puts the lighting settings in the scene header. Bound the read
        // rather than copying a whole scene into memory for one GUID.
        let mut data = Vec::new();
        fs::File::open(scene)
            .map_err(files::err)?
            .take(1024 * 1024)
            .read_to_end(&mut data)
            .map_err(files::err)?;
        result.external = scene_data_guids(&String::from_utf8_lossy(&data));
    }
    for path in files::entries(&assets) {
        let recognized = artifact_kind(&path);
        let guid = if !result.external.is_empty()
            && matches!(files::extension(&path).as_str(), "asset" | "lightingdata")
        {
            let rel = path.strip_prefix(&root).map_err(files::err)?;
            files::inside(&root, &format!("{}.meta", files::slash(rel)))
                .ok()
                .and_then(|meta| files::guid_from_meta(&meta))
        } else {
            None
        };
        let explicit = guid.filter(|id| result.external.contains(id));
        if let Some(guid) = explicit.as_ref() {
            result.resolved.insert(guid.clone());
        }
        let Some(kind) = explicit.as_ref().map(|_| Kind::LightingData).or(recognized) else {
            continue;
        };
        let Ok(rel) = path.strip_prefix(&root) else {
            continue;
        };
        let path_in_workspace = files::slash(rel);
        if files::inside(&root, &path_in_workspace).is_err() {
            continue;
        }
        let priority = if explicit.is_some() {
            0
        } else if scene_dir.as_ref().is_some_and(|dir| path.starts_with(dir)) {
            1
        } else {
            2
        };
        if result.artifacts.len() >= MAX_ROWS {
            result.capped = true;
            // Retain room for entries positively associated with the current scene.
            if priority == 2 {
                continue;
            }
            if let Some(i) = result.artifacts.iter().position(|a| a.priority == 2) {
                result.artifacts.swap_remove(i);
            } else {
                continue;
            }
        }
        let lfs = files::lfs_size(&path);
        result.artifacts.push(Artifact {
            path: path_in_workspace,
            kind,
            priority,
            lfs: lfs.is_some(),
            bytes: lfs
                .or_else(|| fs::metadata(&path).ok().map(|m| m.len()))
                .unwrap_or(0),
        });
    }
    result
        .artifacts
        .sort_by(|a, b| (a.priority, a.kind, &a.path).cmp(&(b.priority, b.kind, &b.path)));
    Ok(result)
}

fn exr_size(bytes: &[u8]) -> Option<[u32; 2]> {
    if bytes.get(..4)? != [0x76, 0x2f, 0x31, 0x01] {
        return None;
    }
    let mut header = bytes.get(8..)?;
    for _ in 0..128 {
        let name_end = header.iter().position(|b| *b == 0)?;
        if name_end == 0 {
            return None;
        }
        let name = &header[..name_end];
        header = &header[name_end + 1..];
        let type_end = header.iter().position(|b| *b == 0)?;
        let kind = &header[..type_end];
        header = &header[type_end + 1..];
        let len = u32::from_le_bytes(header.get(..4)?.try_into().ok()?) as usize;
        let value = header.get(4..4usize.checked_add(len)?)?;
        header = header.get(4usize.checked_add(len)?..)?;
        if name == b"dataWindow" && kind == b"box2i" && value.len() == 16 {
            let n = |i| -> Option<i64> {
                Some(i32::from_le_bytes(value.get(i..i + 4)?.try_into().ok()?) as i64)
            };
            let w = u32::try_from(n(8)? - n(0)? + 1).ok()?;
            let h = u32::try_from(n(12)? - n(4)? + 1).ok()?;
            if w > 0 && h > 0 {
                return Some([w, h]);
            }
        }
    }
    None
}

fn preview(root: &Path, artifact: &Artifact) -> files::Result<(egui::ColorImage, [u32; 2])> {
    let path = files::inside(root, &artifact.path)?;
    if files::lfs_size(&path).is_some() {
        return Err("Git LFS 본문이 없어 미리 볼 수 없습니다.".into());
    }
    if !matches!(files::extension(&path).as_str(), "png" | "exr" | "hdr") {
        return Err("이 파일 형식은 미리보기를 지원하지 않습니다.".into());
    }
    let bytes = files::read(&path, MAX_IMAGE)?;
    let hdr = matches!(files::extension(&path).as_str(), "exr" | "hdr");
    let dimensions = hdr.then(|| exr_size(&bytes)).flatten();
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(files::err)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(264 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|error| {
        if let Some([w, h]) = dimensions {
            format!("EXR {w}×{h} · 이 파일을 이미지로 열 수 없습니다: {error}")
        } else {
            error.to_string()
        }
    })?;
    let full = [image.width(), image.height()];
    if hdr {
        // Preview-specific mapping, not Unity's lightmap decode or exposure.
        let step = full[0].max(full[1]).div_ceil(1024).max(1);
        let wh = [
            full[0].div_ceil(step) as usize,
            full[1].div_ceil(step) as usize,
        ];
        let rgb = image.into_rgb32f();
        let mut rgba = Vec::with_capacity(wh[0] * wh[1] * 4);
        for y in 0..wh[1] {
            for x in 0..wh[0] {
                let rgb = rgb.get_pixel(x as u32 * step, y as u32 * step);
                for &linear in &rgb.0 {
                    let x = if linear.is_finite() {
                        linear.max(0.)
                    } else {
                        0.
                    };
                    let c = x / (1. + x);
                    let c = if c <= 0.0031308 {
                        c * 12.92
                    } else {
                        1.055 * c.powf(1. / 2.4) - 0.055
                    };
                    rgba.push((c * 255.).round() as u8);
                }
                rgba.push(255);
            }
        }
        Ok((egui::ColorImage::from_rgba_unmultiplied(wh, &rgba), full))
    } else {
        let pixels = image.thumbnail(1024, 1024);
        let wh = [pixels.width() as usize, pixels.height() as usize];
        let rgba = pixels.into_rgba8();
        Ok((
            egui::ColorImage::from_rgba_unmultiplied(wh, rgba.as_raw()),
            full,
        ))
    }
}

type Loaded = files::Result<(egui::ColorImage, [u32; 2])>;

#[derive(Default)]
pub struct Panel {
    root: PathBuf,
    scene: Option<PathBuf>,
    scan: Latest<files::Result<Report>>,
    report: Option<files::Result<Report>>,
    image: Latest<Loaded>,
    texture: Option<(egui::TextureHandle, [u32; 2])>,
    image_error: Option<String>,
    chosen: Option<String>,
}

impl Panel {
    fn clear_image(&mut self) {
        self.image.clear();
        self.texture = None;
        self.image_error = None;
        self.chosen = None;
    }

    // Keep the existing worker slots across tab/workspace switches; at most
    // one decode and one scan can remain outstanding even after a reset.
    pub fn reset(&mut self) {
        self.root = PathBuf::new();
        self.scene = None;
        self.scan.clear();
        self.report = None;
        self.clear_image();
    }

    fn start_scan(&mut self, ui: &egui::Ui) {
        let root = self.root.clone();
        let scene = self.scene.clone();
        self.report = None;
        self.clear_image();
        self.scan
            .request(ui.ctx(), move || scan(&root, scene.as_deref()));
    }

    fn start_image(&mut self, ui: &egui::Ui, item: Artifact) {
        let root = self.root.clone();
        self.chosen = Some(item.path.clone());
        self.texture = None;
        self.image_error = None;
        self.image.request(ui.ctx(), move || preview(&root, &item));
    }

    pub fn show(&mut self, ui: &mut egui::Ui, root: &Path, selected: Option<&Path>) {
        egui::CollapsingHeader::new("베이크된 조명").show(ui, |ui| {
            let scene = selected.filter(|path| files::extension(path) == "unity");
            let changed = self.root != root || self.scene.as_deref() != scene;
            if changed || ui.button("새로고침").clicked() {
                self.root = root.to_owned();
                self.scene = scene.map(Path::to_owned);
                self.start_scan(ui);
            }
            if let Some(result) = self.scan.take_ready(ui.ctx()) {
                match result {
                    Ok(report) => self.report = Some(report),
                    Err(TryRecvError::Disconnected) => {
                        self.report = Some(Err("베이크 파일 검색 실패".into()));
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
            if let Some(result) = self.image.take_ready(ui.ctx()) {
                match result {
                    Ok(result) => match result {
                        Ok((image, dimensions)) => {
                            self.texture = Some((
                                ui.ctx().load_texture(
                                    "baked-atlas",
                                    image,
                                    egui::TextureOptions::LINEAR,
                                ),
                                dimensions,
                            ))
                        }
                        Err(error) => self.image_error = Some(error),
                    },
                    Err(TryRecvError::Disconnected) => {
                        self.image_error = Some("이미지 열기 실패".into());
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
            if self.scan.busy() || self.image.busy() {
                ui.spinner();
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
            let mut open = None;
            match &self.report {
                Some(Ok(report)) => {
                    if report.external.len() > report.resolved.len() {
                        crate::design::warning_small(ui, "씬이 참조하는 Lighting Data 파일 누락");
                    }
                    if report.artifacts.is_empty() {
                        ui.weak("베이크 파일 없음");
                    }
                    if report.capped {
                        ui.weak("최대 1,200개 표시");
                    }
                    // Inside the detail scroll area the list would otherwise shrink to
                    // whatever is left of the viewport and show only a row and a half.
                    egui::ScrollArea::vertical()
                        .id_salt("baked-artifacts")
                        .max_height(204.)
                        .min_scrolled_height(204.)
                        .show(ui, |ui| {
                            for (index, item) in report.artifacts.iter().enumerate() {
                                if index > 0 {
                                    ui.separator();
                                }
                                let ext = files::extension(Path::new(&item.path));
                                let desc = match item.priority {
                                    0 => "씬 참조",
                                    1 => "씬 폴더",
                                    _ => "프로젝트",
                                };
                                let label = format!(
                                    "{} · {} · {:.1} KiB{}",
                                    item.kind.label(),
                                    desc,
                                    item.bytes as f64 / 1024.,
                                    if item.lfs {
                                        " · LFS 원본 없음"
                                    } else {
                                        ""
                                    }
                                );
                                ui.horizontal(|ui| {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if !item.lfs
                                                && matches!(ext.as_str(), "png" | "exr" | "hdr")
                                                && ui.button("미리보기").clicked()
                                            {
                                                open = Some(item.clone());
                                            }
                                            ui.with_layout(
                                                egui::Layout::top_down(egui::Align::Min),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.y = 1.;
                                                    let path = Path::new(&item.path);
                                                    let name = path
                                                        .file_name()
                                                        .unwrap_or_default()
                                                        .to_string_lossy();
                                                    ui.add(
                                                        egui::Label::new(name.as_ref()).truncate(),
                                                    )
                                                    .on_hover_text(&item.path);
                                                    ui.weak(label);
                                                },
                                            );
                                        },
                                    );
                                });
                            }
                        });
                }
                Some(Err(err)) => {
                    ui.label(err);
                }
                None => {}
            }
            if let Some(item) = open {
                self.start_image(ui, item);
            }
            if let Some(name) = &self.chosen {
                crate::design::path_label(ui, Path::new(name));
            }
            if let Some(error) = &self.image_error {
                ui.label(error);
            }
            if let Some((texture, [width, height])) = &self.texture {
                let size = texture.size_vec2();
                let factor = (ui.available_width() / size.x).min(440. / size.y).min(1.);
                ui.image((texture.id(), size * factor));
                ui.weak(format!("{width} × {height}"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_lighting_settings_and_matches_scene_outputs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let scene = root.join("Assets/Sample.unity");
        let folder = root.join("Assets/Sample");
        fs::create_dir_all(&folder).unwrap();
        let id = "5541218a78934f51be51112211221122";
        fs::write(folder.join("Custom.asset"), b"Unity binary").unwrap();
        fs::write(folder.join("Custom.asset.meta"), format!("guid: {id}\n")).unwrap();
        fs::write(folder.join("LightingSettings.asset"), b"configuration").unwrap();
        fs::write(folder.join("DefaultVolumeProfile.asset"), b"configuration").unwrap();
        fs::write(
            &scene,
            format!("m_LightingDataAsset: {{fileID: 1, guid: {id}, type: 2}}\n"),
        )
        .unwrap();
        let map = folder.join("Lightmap-0_comp_light.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([33, 60, 90, 255]))
            .save(&map)
            .unwrap();
        let lfs = folder.join("Lightmap-0_comp_dir.exr");
        fs::write(
            &lfs,
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 10240\n",
                "a".repeat(64)
            ),
        )
        .unwrap();
        let report = scan(&root, Some(&scene)).unwrap();
        assert_eq!(report.artifacts.len(), 3);
        assert_eq!(report.artifacts[0].priority, 0);
        assert_eq!(report.artifacts[0].kind, Kind::LightingData);
        let png = report
            .artifacts
            .iter()
            .find(|x| x.path.ends_with(".png"))
            .unwrap();
        assert_eq!(preview(&root, png).unwrap().1, [4, 2]);
        let exr = report
            .artifacts
            .iter()
            .find(|x| x.path.ends_with(".exr"))
            .unwrap();
        assert!(exr.lfs);
        assert!(preview(&root, exr).is_err());
        assert!(scene_data_guids("m_LightingDataAsset: {fileID: 20201, guid: 0000000000000000f000000000000000, type: 0}").is_empty());
    }

    #[test]
    fn exr_header_validates_dimensions_without_decode() {
        let mut data = vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0];
        data.extend_from_slice(b"dataWindow\0box2i\0");
        data.extend_from_slice(&16u32.to_le_bytes());
        for value in [-2_i32, -1, 29, 6] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        data.push(0);
        assert_eq!(exr_size(&data), Some([32, 8]));
        assert_eq!(exr_size(&data[..20]), None);
    }
}

#[cfg(test)]
#[test]
fn hdr_atlas_preserves_channel_order_and_radiance() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("Assets")).unwrap();
    let path = root.join("Assets/Lightmap-0_comp_light.exr");
    image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
        4,
        2,
        image::Rgb([2.0, 1.0, 0.25]),
    ))
    .save(&path)
    .unwrap();
    let report = scan(&root, None).unwrap();
    assert_eq!(report.artifacts.len(), 1);
    let (image, size) = preview(&root, &report.artifacts[0]).unwrap();
    assert_eq!(size, [4, 2]);
    let [r, g, b, _] = image.pixels[0].to_array();
    assert!(
        (r as i32 - 213).abs() <= 1 && (g as i32 - 188).abs() <= 1 && (b as i32 - 124).abs() <= 1,
        "{r},{g},{b}"
    );
}
