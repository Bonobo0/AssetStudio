//! Standalone, non-destructive PCM editing. Native playback and WAV export
//! share the same sample transform; neither needs Unity or an external player.
mod player;
mod wave;
use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};
use player::Player;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
pub use wave::inspect;
use wave::{Clip, Edit};

type Result<T> = std::result::Result<T, String>;
struct Job<T> {
    thread: Option<JoinHandle<Result<T>>>,
    cancel: Arc<AtomicBool>,
}

impl<T: Send + 'static> Job<T> {
    fn start(work: impl FnOnce(&AtomicBool) -> Result<T> + Send + 'static) -> Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&cancel);
        let thread = thread::Builder::new()
            .name("studio-audio".to_owned())
            .spawn(move || work(&signal))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            thread: Some(thread),
            cancel,
        })
    }

    fn poll(&mut self) -> Option<Result<T>> {
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.thread
                .take()?
                .join()
                .unwrap_or_else(|_| Err("Audio task failed.".into())),
        )
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(job) = self.thread.take() {
            let _ = job.join();
        }
    }
}

#[derive(Default)]
pub struct AudioPanel {
    path: PathBuf,
    load: Option<Job<Clip>>,
    clip: Option<Arc<Clip>>,
    edit: Option<Edit>,
    cursor: usize,
    transport: Option<Player>,
    looping: bool,
    bypass: bool,
    resume_after_drag: bool,
    notice: Option<Result<String>>,
}

impl AudioPanel {
    #[cfg(test)]
    pub(crate) fn clip_loaded(&self) -> bool {
        self.clip.is_some()
    }

    #[cfg(test)]
    pub(crate) fn set_test_gain(&mut self, gain: f32) {
        self.edit.as_mut().unwrap().gain_db = gain;
    }

    #[cfg(test)]
    pub(crate) fn test_frames(&self) -> usize {
        self.clip.as_ref().unwrap().info.frames
    }

    pub fn loaded_path(&self) -> Option<&Path> {
        (!self.path.as_os_str().is_empty()).then_some(self.path.as_path())
    }

    pub fn stop(&mut self) {
        self.transport = None;
        self.cursor = 0;
        self.resume_after_drag = false;
    }

    pub fn suspend(&mut self) {
        self.stop();
        // Retain a single dirty clip, including its original PCM if Unity
        // reimports the file while the user edits another category.
        if !self.dirty() {
            *self = Self::default();
        }
    }

    pub fn dirty_at(&self, path: &Path) -> bool {
        self.path == path && self.dirty()
    }
    fn dirty(&self) -> bool {
        self.clip
            .as_ref()
            .zip(self.edit)
            .is_some_and(|(clip, edit)| edit != Edit::full(clip.info))
    }

    fn open(&mut self, path: &Path) {
        self.stop();
        self.clip = None;
        self.edit = None;
        self.load = None;
        self.notice = None;
        self.path = path.to_owned();
        self.bypass = false;
        let source = path.to_owned();
        match Job::start(move |cancel| Clip::load(&source, cancel)) {
            Ok(job) => self.load = Some(job),
            Err(err) => self.notice = Some(Err(err)),
        }
    }

    fn playing(&self) -> bool {
        self.transport.is_some()
    }

    fn active_edit(&self, edit: Edit) -> Edit {
        if self.bypass {
            Edit {
                gain_db: 0.,
                fade_in: 0,
                fade_out: 0,
                ..edit
            }
        } else {
            edit
        }
    }

    fn play(&mut self, edit: Edit) {
        let Some(clip) = self.clip.clone() else {
            return;
        };
        let edit = self.active_edit(edit);
        let offset = self.cursor.min(edit.frames() - 1);
        self.notice = None;
        self.transport = None;
        match Player::start(clip, edit, offset, self.looping) {
            Ok(player) => self.transport = Some(player),
            Err(err) => self.notice = Some(Err(err)),
        }
    }

    fn advance(&mut self, edit: Edit) -> Result<()> {
        if let Some(player) = &mut self.transport {
            match player.poll(self.looping)? {
                Some(frame) => self.cursor = frame.min(edit.frames() - 1),
                None => self.stop(),
            }
        }
        Ok(())
    }

    pub fn show(&mut self, ui: &mut Ui, source: &Path, export_dir: &Path, protected: &[PathBuf]) {
        if self.path != source {
            self.open(source);
        }
        if let Some(job) = &mut self.load {
            if let Some(result) = job.poll() {
                self.load = None;
                match result {
                    Ok(clip) => {
                        self.edit = Some(Edit::full(clip.info));
                        self.clip = Some(Arc::new(clip));
                    }
                    Err(err) => self.notice = Some(Err(err)),
                }
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("파형 분석 중");
                });
                ui.ctx().request_repaint_after(Duration::from_millis(30));
                return;
            }
        }
        if let (Some(clip), Some(edit)) = (self.clip.clone(), self.edit) {
            self.editor(ui, &clip, edit, export_dir, protected);
        } else if ui.button("다시 읽기").clicked() {
            self.open(source);
        }
        match &self.notice {
            Some(Ok(msg)) => {
                ui.label(msg);
            }
            Some(Err(msg)) => {
                ui.colored_label(ui.visuals().error_fg_color, msg);
            }
            None => {}
        }
    }

    fn editor(
        &mut self,
        ui: &mut Ui,
        clip: &Clip,
        mut edit: Edit,
        export_dir: &Path,
        protected: &[PathBuf],
    ) {
        let info = clip.info;
        let rate = info.sample_rate;
        let seconds = |frames: usize| frames as f64 / f64::from(rate);
        if let Err(e) = self.advance(edit) {
            self.stop();
            self.notice = Some(Err(e));
        }
        ui.horizontal_wrapped(|ui| {
            ui.monospace(format!(
                "{}  ·  {} Hz  ·  {}-bit {}  ·  {}",
                time(info.duration()),
                rate,
                info.bits,
                if info.float { "FLOAT" } else { "PCM" },
                if info.channels == 1 { "MONO" } else { "STEREO" }
            ));
            if ui
                .small_button("다시 읽기")
                .on_hover_text("편집값 초기화 후 원본 다시 읽기")
                .clicked()
            {
                self.open(&self.path.clone());
            }
        });
        if self.clip.is_none() {
            return;
        }
        let display = self.active_edit(edit);
        let original = edit;
        let response = waveform(ui, clip, display, self.cursor)
            .on_hover_text("드래그: 탐색 · Shift+클릭: 시작 · Cmd/Ctrl+클릭: 끝");
        if response.drag_started() {
            self.resume_after_drag = self.playing();
            self.transport = None;
        }
        if response.clicked() || response.dragged() || response.drag_stopped() {
            if let Some(p) = response.interact_pointer_pos() {
                let t = ((p.x - response.rect.left()) / response.rect.width()).clamp(0., 1.);
                let frame = ((f64::from(t) * info.frames as f64) as usize).min(info.frames - 1);
                if response.clicked() && ui.input(|i| i.modifiers.shift) {
                    edit.start = frame.min(edit.end - 1);
                } else if response.clicked() && ui.input(|i| i.modifiers.command) {
                    edit.end = (frame + 1).max(edit.start + 1);
                } else {
                    self.cursor = edit.offset_for(frame);
                    if response.clicked() && self.playing() {
                        self.play(edit);
                    }
                }
            }
        }
        if response.drag_stopped() && self.resume_after_drag {
            self.resume_after_drag = false;
            self.play(edit);
        }
        ui.horizontal_wrapped(|ui| {
            let label = if self.playing() {
                "일시정지"
            } else if self.cursor > 0 {
                "이어 재생"
            } else {
                "재생"
            };
            if ui
                .add_enabled(cfg!(feature = "native-audio"), egui::Button::new(label))
                .on_disabled_hover_text("이 빌드에서는 오디오 재생을 지원하지 않습니다.")
                .clicked()
            {
                if self.playing() {
                    self.transport = None;
                } else {
                    self.play(edit);
                }
            }
            if ui.button("정지").clicked() {
                self.stop();
            }
            ui.checkbox(&mut self.looping, "구간 반복");
            if ui
                .checkbox(&mut self.bypass, "게인·페이드 우회")
                .on_hover_text("미리듣기에만 적용")
                .changed()
                && self.playing()
            {
                self.play(edit);
            }
            let timecode = ui.monospace(format!(
                "{} / {}",
                time(seconds(self.cursor)),
                time(seconds(edit.frames()))
            ));
            if let Some(player) = &self.transport {
                timecode.on_hover_text(player.backend());
            }
        });
        ui.add_space(crate::design::SECTION_GAP - crate::design::CONTROL_GAP);
        crate::design::section_header(ui, "편집");
        crate::design::group(ui, |ui| {
            crate::design::form_row(ui, "구간", |ui| {
                ui.label("시작");
                frame_box(ui, &mut edit.start, 0, edit.end - 1, rate, 1.);
                ui.label("끝");
                frame_box(ui, &mut edit.end, edit.start + 1, info.frames, rate, 1.);
                if ui.button("전체 선택").clicked() {
                    edit.start = 0;
                    edit.end = info.frames;
                }
            });
            let n = edit.frames();
            crate::design::form_row(ui, "페이드", |ui| {
                ui.label("인");
                frame_box(ui, &mut edit.fade_in, 0, n, rate, 1000.);
                ui.label("아웃");
                frame_box(ui, &mut edit.fade_out, 0, n, rate, 1000.);
            });
            crate::design::form_row(ui, "게인", |ui| {
                ui.add(
                    egui::Slider::new(&mut edit.gain_db, -80.0..=24.0)
                        .step_by(0.1)
                        .suffix(" dB"),
                );
                if ui
                    .button("정규화")
                    .on_hover_text("선택 구간 −1 dBFS 피크 기준 · 최대 +24 dB")
                    .clicked()
                {
                    clip.normalize(&mut edit);
                }
            });
            crate::design::form_row(ui, "방향", |ui| {
                ui.checkbox(&mut edit.reverse, "역재생");
            });
            crate::design::form_row(ui, "", |ui| {
                if ui.button("초기화").clicked() {
                    edit = Edit::full(info);
                    self.bypass = false;
                    self.stop();
                }
            });
        });
        edit.clamp(info);
        if original != edit {
            self.stop();
            self.notice = None;
        }
        self.edit = Some(edit);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(crate::design::primary_button(ui, "WAV 내보내기…"))
                .clicked()
            {
                if let Some(result) = save_copy(clip, edit, &self.path, export_dir, protected) {
                    self.notice = Some(result);
                }
            }
            ui.small(format!("16-bit PCM · {}", time(seconds(edit.frames()))));
        });
        if self.playing() {
            ui.ctx().request_repaint_after(Duration::from_millis(25));
        }
    }
}

fn frame_box(ui: &mut Ui, v: &mut usize, min: usize, max: usize, rate: u32, units: f64) {
    let factor = units / f64::from(rate);
    let mut value = *v as f64 * factor;
    let ms = units > 1.;
    let control = egui::DragValue::new(&mut value)
        .speed(if ms { 1. } else { 0.005 })
        .range(min as f64 * factor..=max as f64 * factor)
        .fixed_decimals(if ms { 2 } else { 5 })
        .suffix(if ms { " ms" } else { " s" });
    if ui.add(control).changed() {
        *v = ((value / factor).round() as usize).clamp(min, max);
    }
}

fn time(seconds: f64) -> String {
    let total = (seconds * 1000.).round() as u64;
    format!(
        "{:02}:{:02}.{:03}",
        total / 60_000,
        (total / 1000) % 60,
        total % 1000
    )
}

fn save_copy(
    clip: &Clip,
    edit: Edit,
    source: &Path,
    export_dir: &Path,
    protected: &[PathBuf],
) -> Option<Result<String>> {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let mut dialog = rfd::FileDialog::new()
        .add_filter("WAV", &["wav"])
        .set_file_name(format!("{stem}-edit.wav"));
    if export_dir.is_dir() {
        dialog = dialog.set_directory(export_dir);
    }
    let mut output = dialog.save_file()?;
    if !output
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("wav"))
    {
        output.set_extension("wav");
    }
    Some(
        crate::files::outside_sources(&output, protected)
            .and_then(|()| clip.write_new(&output, edit, 0, &AtomicBool::new(false)))
            .map(|()| format!("WAV 저장됨: {}", output.display())),
    )
}

fn waveform(ui: &mut Ui, clip: &Clip, edit: Edit, cursor: usize) -> egui::Response {
    let info = clip.info;
    let (rect, response) = ui.allocate_exact_size(
        vec2(
            ui.available_width().max(80.),
            if info.channels == 2 { 178. } else { 145. },
        ),
        Sense::click_and_drag(),
    );
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = crate::design::Palette::ui(ui);
    let painter = ui.painter_at(rect);
    let x = |f: usize| rect.left() + rect.width() * f as f32 / info.frames as f32;
    let area = Rect::from_min_max(rect.left_top(), rect.right_bottom() - vec2(0., 21.));
    painter.rect_filled(rect, 4., p.sidebar);
    let selection = Rect::from_min_max(
        pos2(x(edit.start), area.top()),
        pos2(x(edit.end), area.bottom()),
    );
    painter.rect_filled(selection, 0., p.selection);
    let ch = usize::from(info.channels);
    let lane = area.height() / ch as f32;
    let col_count = (area.width().ceil() as usize).clamp(1, clip.peaks.len());
    let stroke_width = (area.width() / col_count as f32).clamp(1., 3.);
    let gain = edit.gain();
    let mut clips = false;
    for c in 0..ch {
        let mid = area.top() + lane * (c as f32 + 0.5);
        painter.line_segment(
            [pos2(area.left(), mid), pos2(area.right(), mid)],
            Stroke::new(1.0_f32, p.border),
        );
        for i in 0..col_count {
            let a = i * clip.peaks.len() / col_count;
            let b = (i + 1) * clip.peaks.len() / col_count;
            let mut low = 0_f32;
            let mut high = 0_f32;
            for point in &clip.peaks[a..b] {
                low = low.min(point[2 * c]);
                high = high.max(point[2 * c + 1]);
            }
            let frame = (i as u64 * info.frames as u64 / col_count as u64) as usize;
            let selected = (edit.start..edit.end).contains(&frame);
            let boost = if selected {
                gain * edit.fade(edit.offset_for(frame))
            } else {
                1.
            };
            let color = if !selected {
                p.secondary.gamma_multiply(0.55)
            } else if low.abs().max(high) * boost > 1. {
                clips = true;
                p.error
            } else {
                p.accent
            };
            let y = |value: f32| mid - (value * boost).clamp(-1., 1.) * lane * 0.43;
            let here = x(frame);
            painter.line_segment(
                [pos2(here, y(low)), pos2(here, y(high) - 0.6)],
                Stroke::new(stroke_width, color),
            );
        }
    }
    let mark = |here: f32, color: Color32| {
        painter.line_segment(
            [pos2(here, area.top()), pos2(here, area.bottom())],
            Stroke::new(1.5_f32, color),
        );
    };
    mark(x(edit.start), p.accent);
    mark(x(edit.end) - 0.5, p.accent);
    mark(x(edit.source_at(cursor.min(edit.frames() - 1))), p.ink);
    if clips {
        painter.text(
            area.right_top() + vec2(-6., 5.),
            Align2::RIGHT_TOP,
            "PEAK > 0 dB",
            FontId::monospace(11.),
            p.error,
        );
    }
    let ticks = (rect.width() / 100.).floor().clamp(1., 10.) as usize;
    for i in 0..=ticks {
        let t = i as f64 / ticks as f64;
        let align = if i == 0 {
            Align2::LEFT_CENTER
        } else if i == ticks {
            Align2::RIGHT_CENTER
        } else {
            Align2::CENTER_CENTER
        };
        let at = pos2(area.left() + area.width() * t as f32, rect.bottom() - 10.);
        painter.text(
            at,
            align,
            time(info.duration() * t),
            FontId::monospace(10.),
            p.secondary,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
