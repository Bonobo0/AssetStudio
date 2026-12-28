use crate::{audio, catalog, design, files, look, transfer, vfx, workspace};
use catalog::{Asset, Catalog, Kind, Labels};
use eframe::egui::{self, Align, Layout, RichText, containers::menu::MenuButton};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default, Serialize, Deserialize)]
struct Preferences {
    #[serde(default)]
    last_workspace: Option<PathBuf>,
    #[serde(default)]
    recent: Vec<PathBuf>,
    #[serde(default)]
    project_names: BTreeMap<PathBuf, String>,
    #[serde(default)]
    pause_sync: Vec<PathBuf>,
    #[serde(default)]
    catalog: BTreeMap<PathBuf, Labels>,
    #[serde(default)]
    last_kind: Kind,
}

impl Preferences {
    fn path() -> PathBuf {
        files::local_config().join("desktop.json")
    }

    fn registered_or_new(&self, path: &Path) -> bool {
        // A previously known workspace not in the switcher was removed from
        // the list; cwd autodiscovery must not silently register it again.
        !self.catalog.contains_key(path) || self.recent.iter().any(|root| root == path)
    }

    fn load() -> Self {
        files::read(&Self::path(), files::META_LIMIT)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Starred,
    Ready,
    Pending,
}

impl Filter {
    fn title(self) -> &'static str {
        match self {
            Self::All => "전체",
            Self::Starred => "즐겨찾기",
            Self::Ready => "사용 가능",
            Self::Pending => "원본 필요",
        }
    }
}

struct Notice {
    message: String,
    error: bool,
}

struct Running {
    label: String,
    inbox: mpsc::Receiver<files::Result<Finished>>,
}

struct Finished {
    message: String,
    selected: Option<String>,
    refresh: bool,
}

enum Request {
    Workspace,
    Open(PathBuf),
    Reload,
    Demos,
    Import,
    ImportBundle,
    ExportBundle(bool),
    ExportIndex,
    Pick(Asset),
    SetKind(Kind),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Observation {
    source: workspace::Stamp,
    copies: Option<workspace::Stamp>,
}

impl Observation {
    fn read(root: &Path, copies: Option<&Path>) -> files::Result<Self> {
        Ok(Self {
            source: workspace::Stamp::read(root)?,
            copies: copies.map(workspace::Stamp::read).transpose()?,
        })
    }

    fn for_asset(&self, asset: &Asset) -> &workspace::Stamp {
        if asset.workspace_copy {
            self.copies.as_ref().unwrap_or(&self.source)
        } else {
            &self.source
        }
    }
}

const POLL: Duration = Duration::from_secs(2);
const SETTLE: Duration = Duration::from_millis(450);

pub struct StudioApp {
    root: Option<PathBuf>,
    prefs: Preferences,
    copies: Option<PathBuf>,
    observe: Option<mpsc::Receiver<files::Result<Observation>>>,
    applied: Option<Observation>,
    pending: Option<Observation>,
    auto_scan: bool,
    watch_at: Instant,
    sync_error: Option<String>,
    sync_preview: bool,
    test_config: Option<tempfile::TempDir>,
    catalog: Catalog,
    scan: Option<mpsc::Receiver<files::Result<(Catalog, Option<Observation>)>>>,
    job: Option<Running>,
    kind: Kind,
    selection: Option<Asset>,
    next_selection: Option<String>,
    search: String,
    filter: Filter,
    notice: Option<Notice>,
    label_editor: String,
    audio: audio::AudioPanel,
    vfx: vfx::VfxStudio,
    look: look::LookStudio,
    baked: crate::baked::Panel,
    ui_studio: crate::ui_studio::Panel,
    persist: bool,
    smoke: Option<(Instant, u32, Arc<AtomicBool>)>,
    settings_open: bool,
    settings_error: Option<String>,
    forget_candidate: Option<PathBuf>,
    text_path: String,
}

impl StudioApp {
    pub fn new(ctx: &egui::Context, root: Option<PathBuf>, smoke: Option<Arc<AtomicBool>>) -> Self {
        design::style(ctx);
        design::fonts(ctx);
        let prefs = if smoke.is_some() {
            Preferences::default()
        } else {
            Preferences::load()
        };
        let root = root
            .or_else(|| {
                prefs
                    .last_workspace
                    .clone()
                    .filter(|p| catalog::eligible_root(p))
            })
            .or_else(|| catalog::find_root().filter(|root| prefs.registered_or_new(root)));
        let mut app = Self {
            root: None,
            kind: prefs.last_kind,
            prefs,
            copies: None,
            observe: None,
            applied: None,
            pending: None,
            auto_scan: false,
            watch_at: Instant::now(),
            sync_error: None,
            sync_preview: false,
            test_config: if smoke.is_some() {
                tempfile::tempdir().ok()
            } else {
                None
            },
            catalog: Catalog::default(),
            scan: None,
            job: None,
            selection: None,
            next_selection: None,
            search: String::new(),
            filter: Filter::All,
            notice: None,
            label_editor: String::new(),
            audio: Default::default(),
            vfx: Default::default(),
            look: Default::default(),
            baked: Default::default(),
            ui_studio: Default::default(),
            persist: smoke.is_none(),
            smoke: smoke.map(|result| (Instant::now(), 0, result)),
            settings_open: false,
            settings_error: None,
            forget_candidate: None,
            text_path: String::new(),
        };
        if let Some(root) = root {
            if let Err(e) = app.open_workspace(root) {
                app.notify(e, true);
            }
        }
        app
    }

    fn notify(&mut self, message: impl Into<String>, error: bool) {
        self.notice = Some(Notice {
            message: message.into(),
            error,
        });
    }

    fn persist(&mut self) {
        if self.persist {
            if let Err(e) = files::write_atomic(&Preferences::path(), &self.prefs) {
                self.notify(format!("환경 설정 저장 오류: {e}"), true);
            }
        }
    }

    fn open_workspace(&mut self, chosen: PathBuf) -> files::Result<()> {
        let path = chosen.canonicalize().map_err(files::err)?;
        if !catalog::eligible_root(&path) {
            return Err("Assets와 ProjectSettings가 있는 프로젝트 루트가 아닙니다.".into());
        }
        if self.job.is_some() {
            return Err("파일 작업 중에는 프로젝트를 바꿀 수 없습니다.".into());
        }
        let config = self
            .test_config
            .as_ref()
            .map(|t| t.path().to_owned())
            .unwrap_or_else(files::local_config);
        let copies = workspace::copies(&path, &config)?;
        self.clear_workspace();
        self.copies = Some(copies);
        self.prefs.catalog.entry(path.clone()).or_default();
        self.root = Some(path.clone());
        self.prefs.last_workspace = Some(path.clone());
        self.prefs.recent.retain(|p| p != &path);
        self.prefs.recent.insert(0, path.clone());
        self.prefs.recent.truncate(20);
        self.prefs
            .project_names
            .insert(path.clone(), workspace::name(&path));
        self.prefs
            .project_names
            .retain(|path, _| self.prefs.recent.contains(path));
        self.next_selection = None;
        self.start_scan(path);
        self.persist();
        Ok(())
    }

    fn clear_workspace(&mut self) {
        self.audio = Default::default();
        self.vfx = Default::default();
        self.look = Default::default();
        self.baked.reset();
        self.ui_studio.reset();
        self.root = None;
        self.selection = None;
        self.next_selection = None;
        self.label_editor.clear();
        self.catalog = Catalog::default();
        self.scan = None;
        self.copies = None;
        self.applied = None;
        self.pending = None;
        self.observe = None;
        self.auto_scan = false;
        self.sync_error = None;
        self.sync_preview = false;
        self.watch_at = Instant::now();
        self.search.clear();
        self.text_path.clear();
        self.filter = Filter::All;
    }

    fn forget_workspace(&mut self, root: &Path) -> files::Result<()> {
        if self.job.is_some() {
            return Err("파일 작업 중에는 등록을 해제할 수 없습니다.".into());
        }
        if !self.prefs.recent.iter().any(|path| path == root) {
            return Ok(());
        }
        let name = self.project_name(root);
        self.prefs.recent.retain(|path| path != root);
        self.prefs.project_names.remove(root);
        // Keep per-path tags, watcher settings and managed copies. Existing
        // roots remain in the export guard even when not in the switcher.
        self.prefs.catalog.entry(root.to_owned()).or_default();
        if self.prefs.last_workspace.as_deref() == Some(root) {
            self.prefs.last_workspace = None;
        }
        if self.root.as_deref() == Some(root) {
            self.clear_workspace();
        }
        self.notify(format!("{name} 등록 해제"), false);
        self.persist();
        Ok(())
    }

    fn start_scan(&mut self, path: PathBuf) {
        self.start_scan_at(path, None);
    }

    fn start_scan_at(&mut self, path: PathBuf, known: Option<Observation>) {
        let copies = self.copies.clone();
        let (sender, receiver) = mpsc::channel();
        self.auto_scan = known.is_some();
        thread::spawn(move || {
            let result = (|| {
                let stamp = if copies.is_some() {
                    Some(match known {
                        Some(stamp) => stamp,
                        None => Observation::read(&path, copies.as_deref())?,
                    })
                } else {
                    None
                };
                let catalog = workspace::scan(&path, copies.as_deref())?;
                Ok((catalog, stamp))
            })();
            let _ = sender.send(result);
        });
        self.scan = Some(receiver);
    }

    fn watching(&self) -> bool {
        self.copies.is_some()
            && self
                .root
                .as_ref()
                .is_some_and(|root| !self.prefs.pause_sync.contains(root))
    }

    fn protected(&self) -> Vec<PathBuf> {
        let mut roots = self.prefs.recent.clone();
        roots.extend(
            self.prefs
                .catalog
                .keys()
                .filter(|path| !self.prefs.recent.contains(path))
                .cloned(),
        );
        roots
    }

    fn preview_dirty(&self, item: &Asset) -> bool {
        let root = if item.workspace_copy {
            self.copies.as_deref()
        } else {
            self.root.as_deref()
        };
        let Some(path) = root
            .zip(files::relative(&item.path).ok())
            .map(|(root, rel)| root.join(rel))
        else {
            return false;
        };
        match item.kind {
            Kind::Vfx => self.vfx.dirty_at(&path),
            Kind::Sfx | Kind::Bgm => self.audio.dirty_at(&path),
            Kind::Shader | Kind::Lighting => self.look.dirty_at(&path),
            Kind::Ui => false,
        }
    }

    fn reload_preview(&mut self, item: &Asset) {
        match item.kind {
            Kind::Vfx => self.vfx.reload(),
            Kind::Sfx | Kind::Bgm => self.audio = Default::default(),
            Kind::Shader | Kind::Lighting => self.look.reload(),
            Kind::Ui => self.ui_studio.reset(),
        }
        self.sync_preview = false;
    }

    fn poll_source(&mut self, ctx: &egui::Context) {
        use mpsc::TryRecvError;
        if !self.watching() {
            self.observe = None;
            self.pending = None;
            return;
        }
        if self.scan.is_some() || self.job.is_some() {
            return;
        }
        if let Some(rx) = &self.observe {
            match rx.try_recv() {
                Ok(Ok(stamp)) => {
                    self.observe = None;
                    self.sync_error = None;
                    if self.applied.as_ref() == Some(&stamp) {
                        self.pending = None;
                    } else if self.pending.as_ref() == Some(&stamp) {
                        if let Some(root) = self.root.clone() {
                            self.pending = None;
                            self.start_scan_at(root, Some(stamp));
                        }
                    } else {
                        self.pending = Some(stamp);
                        self.watch_at = Instant::now() + SETTLE;
                    }
                }
                Ok(Err(error)) => {
                    self.observe = None;
                    self.pending = None;
                    self.sync_error = Some(error);
                }
                Err(TryRecvError::Disconnected) => {
                    self.observe = None;
                    self.pending = None;
                    self.sync_error = Some("원본 변경 확인 실패".into());
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let due = self.watch_at.saturating_duration_since(Instant::now());
        if self.observe.is_some() || self.scan.is_some() || self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        } else if due.is_zero() {
            if let Some(root) = self.root.clone() {
                let copies = self.copies.clone();
                let (tx, rx) = mpsc::channel();
                self.observe = Some(rx);
                self.watch_at = Instant::now() + POLL;
                thread::spawn(move || {
                    let _ = tx.send(Observation::read(&root, copies.as_deref()));
                });
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        } else {
            ctx.request_repaint_after(due);
        }
    }

    fn refresh_inactive_previews(&mut self, next: &Observation) {
        let (Some(old), Some(root)) = (&self.applied, &self.root) else {
            return;
        };
        let changed = |path: &Path, dependencies: bool| {
            let (old, new, rel) = if let Some((rel, old, new)) = self
                .copies
                .as_ref()
                .and_then(|p| path.strip_prefix(p).ok())
                .zip(old.copies.as_ref())
                .zip(next.copies.as_ref())
                .map(|((rel, old), new)| (rel, old, new))
            {
                (old, new, rel)
            } else if let Ok(rel) = path.strip_prefix(root) {
                (&old.source, &next.source, rel)
            } else {
                return false;
            };
            old.changed(new, rel) || (dependencies && old.visual_dependencies_changed(new))
        };
        if !self.kind.is_audio()
            && self
                .audio
                .loaded_path()
                .is_some_and(|path| !self.audio.dirty_at(path) && changed(path, false))
        {
            self.audio = Default::default();
        }
        if self.kind != Kind::Vfx
            && self
                .vfx
                .loaded_path()
                .is_some_and(|path| !self.vfx.dirty_at(path) && changed(path, true))
        {
            self.vfx.reload();
        }
        if !matches!(self.kind, Kind::Shader | Kind::Lighting)
            && self
                .look
                .loaded_path()
                .is_some_and(|path| !self.look.dirty_at(path) && changed(path, true))
        {
            self.look.reload();
        }
    }

    fn reselect_after_sync(&mut self, preferred: Option<String>, next: Option<Observation>) {
        if let Some(item) = self.selection.clone() {
            let same = self
                .catalog
                .items
                .iter()
                .find(|row| {
                    row.workspace_copy == item.workspace_copy
                        && row.id == item.id
                        && row.kind == item.kind
                })
                .cloned();
            let changed = match (&self.applied, &next) {
                (Some(old), Some(new)) => {
                    if item.kind == Kind::Ui && old.source.visual_dependencies_changed(&new.source)
                    {
                        self.ui_studio.reset();
                    }
                    let (old, new) = (old.for_asset(&item), new.for_asset(&item));
                    old.changed(new, Path::new(&item.path))
                        || (!item.kind.is_audio() && old.visual_dependencies_changed(new))
                }
                _ => false,
            };
            let moved = same
                .as_ref()
                .is_none_or(|new| new.path != item.path || new.ready != item.ready);
            if preferred.is_none() && (changed || moved) && self.preview_dirty(&item) {
                self.sync_preview = true;
                return;
            }
            if !self.sync_preview && (changed || moved) && !self.preview_dirty(&item) {
                self.reload_preview(&item);
            }
            if preferred.is_none() {
                if let Some(same) = same {
                    if moved {
                        self.set_selection(Some(same));
                    } else {
                        self.selection = Some(same);
                    }
                    return;
                }
            }
        }
        self.choose_default(preferred);
    }

    fn start_job(
        &mut self,
        label: &str,
        action: impl FnOnce(PathBuf) -> files::Result<Finished> + Send + 'static,
    ) {
        if let Some(path) = self.copies.clone() {
            if self.job.is_some() {
                return;
            }
            self.audio.stop();
            let (sender, inbox) = mpsc::channel();
            thread::spawn(move || {
                let _ = sender.send(action(path));
            });
            self.job = Some(Running {
                label: label.into(),
                inbox,
            });
            self.notice = None;
        }
    }

    fn set_selection(&mut self, new: Option<Asset>) {
        if self
            .selection
            .as_ref()
            .map(|p| (&p.path, p.ready, p.workspace_copy))
            != new.as_ref().map(|p| (&p.path, p.ready, p.workspace_copy))
        {
            self.audio.stop();
            if let Err(error) = self.vfx.suspend() {
                self.notify(format!("편집 임시 저장 실패: {error}"), true);
            }
            self.sync_preview = false;
            self.ui_studio.reset();
        }
        let ready = new.as_ref().is_some_and(|asset| asset.ready);
        if !self.kind.is_audio() || !ready {
            self.audio.suspend();
        }
        if !matches!(self.kind, Kind::Shader | Kind::Lighting) || !ready {
            self.look.suspend();
        }
        if self.kind != Kind::Lighting || !ready {
            self.baked.reset();
        }
        self.label_editor = new
            .as_ref()
            .and_then(|a| self.labels().get(&a.id))
            .map(|tag| tag.tags.clone())
            .unwrap_or_default();
        self.selection = new;
    }

    fn labels(&self) -> &Labels {
        static EMPTY: std::sync::LazyLock<Labels> = std::sync::LazyLock::new(Labels::new);
        self.root
            .as_ref()
            .and_then(|p| self.prefs.catalog.get(p))
            .unwrap_or(&EMPTY)
    }

    fn visible(&self) -> Vec<Asset> {
        let words: Vec<_> = self
            .search
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let labels = self.labels();
        self.catalog
            .items
            .iter()
            .filter(|a| {
                a.kind_with(labels) == self.kind
                    && match self.filter {
                        Filter::All => true,
                        Filter::Ready => a.ready,
                        Filter::Pending => !a.ready,
                        Filter::Starred => labels.get(&a.id).is_some_and(|x| x.favorite),
                    }
                    && a.matches(&words, labels)
            })
            .cloned()
            .collect()
    }

    fn choose_default(&mut self, preferred: Option<String>) {
        let labels = self.labels();
        let item = preferred
            .as_ref()
            .and_then(|path| {
                // Jobs that import prefer the managed copy, even if the source has the same name.
                self.catalog
                    .items
                    .iter()
                    .filter(|p| &p.path == path)
                    .max_by_key(|p| p.workspace_copy)
            })
            .cloned()
            .or_else(|| {
                self.catalog
                    .items
                    .iter()
                    .find(|p| p.kind_with(labels) == self.kind)
                    .cloned()
            });
        if let Some(x) = &item {
            self.kind = x.kind_with(self.labels());
        }
        self.set_selection(item);
    }

    fn collect(&mut self, ctx: &egui::Context) {
        use mpsc::TryRecvError;
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(Ok((catalog, stamp))) => {
                    self.catalog = catalog;
                    if let Some(labels) = self
                        .root
                        .as_ref()
                        .and_then(|path| self.prefs.catalog.get_mut(path))
                    {
                        for asset in &self.catalog.items {
                            let old = format!("path:{}", asset.path);
                            if old != asset.id && !labels.contains_key(&asset.id) {
                                if let Some(tag) = labels.remove(&old) {
                                    labels.insert(asset.id.clone(), tag);
                                }
                            }
                        }
                    }
                    self.scan = None;
                    let preferred = self.next_selection.take();
                    if let Some(stamp) = &stamp {
                        if self.applied.as_ref().is_some_and(|old| {
                            old.source.visual_dependencies_changed(&stamp.source)
                        }) {
                            self.baked.reset();
                        }
                        self.refresh_inactive_previews(stamp);
                    }
                    self.reselect_after_sync(preferred, stamp.clone());
                    if let Some(stamp) = stamp {
                        self.applied = Some(stamp);
                        self.sync_error = None;
                    }
                }
                Ok(Err(e)) => {
                    if self.auto_scan {
                        self.sync_error = Some(e);
                    } else {
                        self.notify(e, true);
                    }
                    self.scan = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.notify("에셋 검색이 예기치 않게 중단됐어요.", true);
                    self.scan = None;
                }
                Err(TryRecvError::Empty) => (),
            }
        }
        if let Some(job) = &self.job {
            match job.inbox.try_recv() {
                Ok(Ok(result)) => {
                    self.job = None;
                    self.notify(result.message, false);
                    if result.refresh {
                        self.next_selection = result.selected;
                        if let Some(root) = self.root.clone() {
                            self.start_scan(root);
                        }
                    }
                }
                Ok(Err(e)) => {
                    self.job = None;
                    self.notify(e, true);
                }
                Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    self.notify("작업이 예기치 않게 중단됐어요.", true);
                }
                Err(TryRecvError::Empty) => (),
            }
        }
        self.poll_source(ctx);
        if self.scan.is_some() || self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn request(&mut self, req: Request) -> files::Result<()> {
        match req {
            Request::Open(path) => self.open_workspace(path)?,
            Request::Workspace => {
                let mut dialog = rfd::FileDialog::new().set_title("Unity 프로젝트 열기");
                if let Some(root) = &self.root {
                    dialog = dialog.set_directory(root);
                }
                if let Some(path) = dialog.pick_folder() {
                    self.open_workspace(path)?;
                }
            }
            Request::Reload => {
                self.ui_studio.reset();
                self.pending = None;
                self.observe = None;
                self.watch_at = Instant::now();
                if let Some(root) = self.root.clone() {
                    self.start_scan(root);
                }
            }
            Request::Demos => {
                let music = self.kind == Kind::Bgm;
                self.start_job("데모 WAV 생성 중", move |root| {
                    let output = transfer::synthetic_audio(&root)?;
                    Ok(Finished {
                        message: "테스트 음원 생성 완료".into(),
                        selected: output.get(usize::from(music)).cloned(),
                        refresh: true,
                    })
                });
            }
            Request::Import => {
                let kind = self.kind;
                if let Some(paths) = rfd::FileDialog::new()
                    .set_title("파일 가져오기")
                    .add_filter(kind.label(), kind.ext())
                    .pick_files()
                {
                    self.import_files(paths);
                }
            }
            Request::ImportBundle => {
                if let Some(folder) = rfd::FileDialog::new()
                    .set_title("내보낸 .media-studio 폴더 선택")
                    .pick_folder()
                {
                    self.start_job("에셋 번들 검증 중", move |root| {
                        let (bundle, count) = transfer::import_bundle(&root, &folder)?;
                        Ok(Finished {
                            message: format!(
                                "번들 파일 {count}개 추가 · 미해결 참조 {}",
                                bundle.unresolved.len()
                            ),
                            selected: bundle.selection.first().cloned(),
                            refresh: true,
                        })
                    });
                }
            }
            Request::ExportBundle(list) => {
                let selected = if list {
                    self.visible()
                } else {
                    self.selection.iter().cloned().collect()
                };
                let selected: Vec<_> = selected.into_iter().filter(|a| a.ready).collect();
                if selected.is_empty() {
                    return Err("내보낼 에셋 없음".into());
                }
                let mut original = Vec::new();
                let mut copies = Vec::new();
                for item in &selected {
                    if item.workspace_copy {
                        copies.push(item.path.clone());
                    } else {
                        original.push(item.path.clone());
                    }
                }
                let name = if list {
                    self.kind.label()
                } else {
                    &selected[0].name
                };
                if let Some(folder) = rfd::FileDialog::new()
                    .set_title("Unity 에셋 번들을 저장할 부모 폴더")
                    .pick_folder()
                {
                    files::outside_sources(&folder, &self.protected())?;
                    let source_root = self.root.clone().ok_or("원본 폴더가 없습니다.")?;
                    let copy_root = self.copies.clone();
                    let mut exports = Vec::new();
                    if !original.is_empty() {
                        let suffix = if copies.is_empty() {
                            name.into()
                        } else {
                            format!("{name}-source")
                        };
                        exports.push((source_root, unique_bundle_path(&folder, &suffix), original));
                    }
                    if !copies.is_empty() {
                        let suffix = if exports.is_empty() {
                            name.into()
                        } else {
                            format!("{name}-copies")
                        };
                        exports.push((
                            copy_root.ok_or("작업 사본 폴더가 없습니다.")?,
                            unique_bundle_path(&folder, &suffix),
                            copies,
                        ));
                    }
                    self.start_job("의존성 수집과 번들 내보내기", move |_| {
                        let mut saved = Vec::new();
                        let result = (|| -> files::Result<Vec<String>> {
                            let mut lines = Vec::new();
                            for (root, target, paths) in exports {
                                let bundle = transfer::export_bundle(&root, &target, &paths)?;
                                lines.push(format!(
                                    "{}: 파일 {}개 · 미해결 참조 {}개",
                                    target.display(),
                                    bundle.files.len(),
                                    bundle.unresolved.len()
                                ));
                                saved.push(target);
                            }
                            Ok(lines)
                        })();
                        let lines = match result {
                            Ok(lines) => lines,
                            Err(e) => {
                                let exports: Vec<_> =
                                    saved.iter().map(|p| p.display().to_string()).collect();
                                return Err(if exports.is_empty() {
                                    e
                                } else {
                                    format!("{e}; 이미 생성한 번들: {}", exports.join(", "))
                                });
                            }
                        };
                        Ok(Finished {
                            message: lines.join("\n"),
                            selected: None,
                            refresh: false,
                        })
                    });
                }
            }
            Request::ExportIndex => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("현재 목록 JSON")
                    .set_file_name("media-catalog.json")
                    .add_filter("JSON", &["json"])
                    .save_file()
                {
                    files::outside_sources(&path, &self.protected())?;
                    #[derive(Serialize)]
                    struct Index {
                        kind: Kind,
                        items: Vec<Row>,
                    }
                    #[derive(Serialize)]
                    struct Row {
                        asset: Asset,
                        label: Option<catalog::Label>,
                    }
                    let data = Index {
                        kind: self.kind,
                        items: self
                            .visible()
                            .into_iter()
                            .map(|asset| Row {
                                label: self.labels().get(&asset.id).cloned(),
                                asset,
                            })
                            .collect(),
                    };
                    files::write_new(&path, &data)?;
                    self.notify(format!("카탈로그 저장: {}", path.display()), false);
                }
            }
            Request::Pick(asset) => {
                if !self.sync_preview
                    || self.selection.as_ref().is_none_or(|old| {
                        old.id != asset.id || old.workspace_copy != asset.workspace_copy
                    })
                {
                    self.set_selection(Some(asset));
                }
            }
            Request::SetKind(kind) => {
                if self.kind != kind {
                    self.kind = kind;
                    self.prefs.last_kind = kind;
                    self.search.clear();
                    self.filter = Filter::All;
                    self.choose_default(None);
                    self.persist();
                }
            }
        }
        Ok(())
    }

    fn import_files(&mut self, paths: Vec<PathBuf>) {
        let kind = self.kind;
        self.start_job("미디어 가져오기", move |root| {
            let assets = transfer::import_files(&root, &paths, kind)?;
            Ok(Finished {
                message: format!("에셋 {}개 추가", assets.len()),
                selected: assets.first().cloned(),
                refresh: true,
            })
        });
    }

    fn project_name(&self, root: &Path) -> String {
        self.prefs
            .project_names
            .get(root)
            .cloned()
            .unwrap_or_else(|| {
                root.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Unity 프로젝트".into())
            })
    }

    fn workspace_picker(&mut self, ui: &mut egui::Ui, intent: &mut Option<Request>) {
        let project = self
            .root
            .as_ref()
            .map(|root| self.project_name(root))
            .unwrap_or_else(|| "프로젝트 선택".into());
        let p = design::Palette::ui(ui);
        let clipped: String = project.chars().take(40).collect();
        let trigger = egui::Button::new(
            RichText::new(format!(
                // Room for the chevron painted below. A "▾" glyph isn't in the
                // bundled fonts and showed as an empty box on Windows/Linux.
                "{}{}     ",
                clipped,
                if clipped.len() < project.len() {
                    "…"
                } else {
                    ""
                }
            ))
            .size(11.0)
            .color(p.secondary),
        )
        .frame_when_inactive(false);
        let response = ui.add_enabled_ui(self.job.is_none(), |ui| {
            MenuButton::from_button(trigger).ui(ui, |ui| {
                let recent = self.prefs.recent.clone();
                for root in recent {
                    let active = self.root.as_ref() == Some(&root);
                    if ui
                        .selectable_label(active, self.project_name(&root))
                        .on_hover_text(root.display().to_string())
                        .clicked()
                    {
                        if !active {
                            *intent = Some(Request::Open(root));
                        }
                        ui.close();
                    }
                }
                if !self.prefs.recent.is_empty() {
                    ui.separator();
                }
                if ui.button("프로젝트 폴더 열기…").clicked() {
                    *intent = Some(Request::Workspace);
                    ui.close();
                }
                let open = self.root.is_some();
                if ui
                    .add_enabled(open, egui::Button::new("라이브러리 새로 고침"))
                    .clicked()
                {
                    *intent = Some(Request::Reload);
                    ui.close();
                }
                ui.separator();
                if ui.button("워크스페이스 설정…").clicked() {
                    self.settings_open = true;
                    self.settings_error = None;
                    ui.close();
                }
            })
        });
        let trigger = response.inner.0;
        let rect = trigger.rect;
        let color = if trigger.enabled() {
            p.secondary
        } else {
            ui.visuals().widgets.noninteractive.fg_stroke.color
        };
        design::chevron_down(
            ui.painter(),
            egui::pos2(rect.right() - 11.0, rect.center().y + 0.5),
            color,
        );
        if let Some(root) = &self.root {
            trigger.on_hover_text(root.display().to_string());
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, intent: &mut Option<Request>) {
        let ready = self.job.is_none();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("Asset Studio").strong().size(13.0));
                self.workspace_picker(ui, intent);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let item =
                    |text: &str| egui::Button::new(text.to_owned()).frame_when_inactive(false);
                ui.add_enabled_ui(self.root.is_some() && ready, |ui| {
                    MenuButton::from_button(item("내보내기")).ui(ui, |ui| {
                        let chosen = self.selection.is_some();
                        if ui
                            .add_enabled(chosen, egui::Button::new("선택한 에셋을 번들로…"))
                            .clicked()
                        {
                            *intent = Some(Request::ExportBundle(false));
                            ui.close();
                        }
                        if ui.button("검색 결과를 번들로…").clicked() {
                            *intent = Some(Request::ExportBundle(true));
                            ui.close();
                        }
                        if ui.button("검색 결과를 JSON으로…").clicked() {
                            *intent = Some(Request::ExportIndex);
                            ui.close();
                        }
                    });
                    MenuButton::from_button(item("가져오기")).ui(ui, |ui| {
                        if ui.button("파일 가져오기…").clicked() {
                            *intent = Some(Request::Import);
                            ui.close();
                        }
                        if ui.button("에셋 번들 가져오기…").clicked() {
                            *intent = Some(Request::ImportBundle);
                            ui.close();
                        }
                        if self.kind.is_audio() && ui.button("테스트 음원 만들기").clicked()
                        {
                            *intent = Some(Request::Demos);
                            ui.close();
                        }
                    });
                });
            });
        });
    }

    fn navigation(&mut self, ui: &mut egui::Ui, intent: &mut Option<Request>) {
        design::section_header(ui, "라이브러리");
        ui.add_space(2.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        for kind in Kind::ALL {
            let count = self
                .catalog
                .items
                .iter()
                .filter(|x| x.kind_with(self.labels()) == kind)
                .count();
            if design::source_row(ui, self.kind == kind, kind_title(kind), count).clicked() {
                *intent = Some(Request::SetKind(kind));
            }
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, intent: &mut Option<Request>) {
        let p = design::Palette::ui(ui);
        let rows = self.visible();
        ui.horizontal(|ui| {
            ui.label(RichText::new(kind_title(self.kind)).strong().size(15.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{}개", rows.len()))
                        .size(11.0)
                        .color(p.secondary),
                );
            });
        });
        let search_id = egui::Id::new("media-library-search");
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            ui.memory_mut(|m| m.request_focus(search_id));
        }
        ui.add_sized(
            [ui.available_width(), 26.0],
            egui::TextEdit::singleline(&mut self.search)
                .id(search_id)
                .margin(egui::Margin::symmetric(8, 5))
                .hint_text("검색"),
        )
        .on_hover_text("이름 또는 태그로 검색 (⌘F / Ctrl+F)");
        ui.horizontal(|ui| {
            ui.label(RichText::new("보기").color(p.secondary));
            egui::ComboBox::from_id_salt("media-filter")
                .selected_text(self.filter.title())
                .show_ui(ui, |ui| {
                    for filter in [Filter::All, Filter::Starred, Filter::Ready, Filter::Pending] {
                        ui.selectable_value(&mut self.filter, filter, filter.title());
                    }
                });
        });
        ui.add_space(2.0);
        if rows.is_empty() {
            if self.scan.is_none() {
                design::empty_state(
                    ui,
                    if self.search.is_empty() && self.filter == Filter::All {
                        "에셋 없음"
                    } else {
                        "검색 결과 없음"
                    },
                );
            }
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt(("library", self.kind.label()))
            .auto_shrink([false, false])
            .show_rows(ui, design::LIST_ROW, rows.len(), |ui, range| {
                for i in range {
                    let asset = &rows[i];
                    let chosen = self.selection.as_ref().is_some_and(|x| {
                        x.path == asset.path && x.workspace_copy == asset.workspace_copy
                    });
                    let star = self.labels().get(&asset.id).is_some_and(|tag| tag.favorite);
                    let subtitle = if asset.ready {
                        format!("{}  ·  {}", asset.subkind, asset.provenance)
                    } else {
                        format!("원본 필요  ·  {}", asset.subkind)
                    };
                    if design::list_row(ui, chosen, &asset.name, &subtitle, !asset.ready, star)
                        .on_hover_text(&asset.path)
                        .clicked()
                    {
                        *intent = Some(Request::Pick(asset.clone()));
                    }
                }
            });
    }

    fn save_tag(&mut self, item: &Asset, tag: catalog::Label) {
        if let Some(root) = self.root.clone() {
            let move_to = tag
                .category
                .filter(|kind| kind.is_audio())
                .unwrap_or(item.kind);
            self.prefs
                .catalog
                .entry(root)
                .or_default()
                .insert(item.id.clone(), tag);
            if item.kind.is_audio() {
                self.kind = move_to;
                self.prefs.last_kind = move_to;
            }
            self.persist();
        }
    }

    fn favorite_toggle(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.selection.clone() else {
            return;
        };
        let mut tag = self.labels().get(&item.id).cloned().unwrap_or_default();
        let p = design::Palette::ui(ui);
        let text = if tag.favorite {
            RichText::new("★ 즐겨찾기").color(p.warning)
        } else {
            RichText::new("☆ 즐겨찾기")
        };
        if ui
            .add(egui::Button::new(text).selected(tag.favorite))
            .on_hover_text(if tag.favorite {
                "즐겨찾기에서 제거"
            } else {
                "즐겨찾기에 추가"
            })
            .clicked()
        {
            tag.favorite = !tag.favorite;
            self.save_tag(&item, tag);
        }
    }

    fn details(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.selection.clone() else {
            return;
        };
        let p = design::Palette::ui(ui);
        let mut tag = self.labels().get(&item.id).cloned().unwrap_or_default();
        let before = tag.clone();
        design::group(ui, |ui| {
            design::form_row(ui, "위치", |ui| {
                ui.add(egui::Label::new(RichText::new(&item.path).color(p.ink)).truncate())
                    .on_hover_text(&item.path);
            });
            design::form_row(ui, "종류", |ui| {
                ui.label(format!("{}  ·  {}", item.subkind, item.provenance));
            });
            design::form_row(ui, "태그", |ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.label_editor)
                        .desired_width(200.0)
                        .hint_text("태그 추가"),
                );
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    tag.tags = self.label_editor.trim().chars().take(160).collect();
                }
                if self.label_editor.trim() != tag.tags && ui.button("저장").clicked() {
                    tag.tags = self.label_editor.trim().chars().take(160).collect();
                }
            });
            if item.kind.is_audio() {
                design::form_row(ui, "분류", |ui| {
                    egui::ComboBox::from_id_salt("audio-kind")
                        .selected_text(kind_title(item.kind_with(self.labels())))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut tag.category, Some(Kind::Sfx), "효과음");
                            ui.selectable_value(&mut tag.category, Some(Kind::Bgm), "배경음");
                            ui.selectable_value(&mut tag.category, None, "자동 분류");
                        });
                });
            }
        });
        if tag != before {
            self.save_tag(&item, tag);
        }
    }

    fn center(&mut self, ui: &mut egui::Ui, intent: &mut Option<Request>) {
        if let Some(notice) = &self.notice {
            if design::banner(ui, &notice.message, notice.error) {
                self.notice = None;
            }
            ui.add_space(4.0);
        }
        let Some(root) = self.root.clone() else {
            let p = design::Palette::ui(ui);
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.2).clamp(16., 92.));
                ui.label(
                    RichText::new("프로젝트 없음")
                        .size(20.0)
                        .strong()
                        .color(p.secondary),
                );
                if ui
                    .add(design::primary_button(ui, "Unity 프로젝트 열기…"))
                    .clicked()
                {
                    *intent = Some(Request::Workspace);
                }
            });
            return;
        };
        let p = design::Palette::ui(ui);
        if self.sync_preview {
            design::warning(ui, "원본이 변경되었습니다. 현재 편집은 유지됩니다.");
            if ui.button("편집을 버리고 최신 원본 열기").clicked() {
                if let Some(item) = self.selection.clone() {
                    self.reload_preview(&item);
                    self.reselect_after_sync(None, None);
                }
            }
        }
        let entry = self.selection.clone();
        let asset_root = entry
            .as_ref()
            .filter(|a| a.workspace_copy)
            .and(self.copies.as_ref())
            .unwrap_or(&root)
            .clone();
        let protected = self.protected();
        let selected = entry
            .as_ref()
            .filter(|a| a.ready)
            .and_then(|a| a.full_path(&asset_root).ok());
        let Some(entry) = entry else {
            design::empty_state(ui, "선택한 에셋 없음");
            if self.kind == Kind::Lighting {
                self.baked.show(ui, &root, None);
            }
            return;
        };
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                self.favorite_toggle(ui);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(
                        egui::Label::new(RichText::new(&entry.name).size(20.0).strong()).truncate(),
                    )
                    .on_hover_text(&entry.path);
                    if entry.ready {
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{}  ·  {}",
                                    entry.subkind, entry.provenance
                                ))
                                .color(p.secondary),
                            )
                            .truncate(),
                        );
                    }
                });
            });
        });
        egui::CollapsingHeader::new(RichText::new("정보").color(p.secondary))
            .id_salt("asset-inspector")
            .show(ui, |ui| self.details(ui));
        ui.add_space(4.0);
        if !entry.ready {
            design::warning(ui, "Git LFS 원본 없음");
            ui.monospace("git lfs pull")
                .on_hover_text("Unity 프로젝트 폴더에서 실행");
            return;
        }
        if self.kind.is_audio() {
            if let Some(path) = selected {
                if let Some(copies) = &self.copies {
                    self.audio
                        .show(ui, &path, &copies.join("Exports"), &protected);
                }
            }
        } else if self.kind == Kind::Vfx {
            vfx::ui(
                ui,
                &mut self.vfx,
                &asset_root,
                selected.as_deref(),
                Some(&self.look.preset.rig),
                Some(&mut self.look.preset.post),
                self.copies.as_ref().map(|p| p.join("Exports")).as_deref(),
                &protected,
            );
        } else if self.kind == Kind::Ui {
            if let Some(path) = selected {
                self.ui_studio.show(ui, &asset_root, &root, &path);
            }
        } else {
            look::ui(
                ui,
                &mut self.look,
                &asset_root,
                selected.as_deref(),
                self.copies.as_ref().map(|p| p.join("Exports")).as_deref(),
                &protected,
            );
            if self.kind == Kind::Lighting {
                self.baked.show(
                    ui,
                    &root,
                    if entry.workspace_copy {
                        None
                    } else {
                        selected.as_deref()
                    },
                );
            }
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        let p = design::Palette::ui(ui);
        ui.horizontal(|ui| {
            if let Some(job) = &self.job {
                ui.spinner();
                ui.label(RichText::new(&job.label).small());
            } else if self.scan.is_some() {
                ui.spinner();
                ui.label(RichText::new("라이브러리 읽는 중").small());
            } else {
                let s = if self.root.is_none() {
                    ""
                } else if self.watching() {
                    "자동 반영 켬"
                } else {
                    "자동 반영 끔"
                };
                if !s.is_empty() {
                    ui.label(RichText::new(s).small().color(p.secondary));
                }
            }
            if let Some(error) = &self.sync_error {
                design::warning_small(ui, "원본 변경 확인 실패").on_hover_text(error);
            }
            if !self.catalog.warnings.is_empty() {
                design::warning_small(ui, format!("검사 경고 {}개", self.catalog.warnings.len()))
                    .on_hover_text(
                        self.catalog
                            .warnings
                            .iter()
                            .take(8)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.catalog.missing_lfs > 0 {
                    ui.label(
                        RichText::new(format!("Git LFS 누락 {}개", self.catalog.missing_lfs))
                            .small()
                            .color(p.secondary),
                    );
                }
            });
        });
    }

    fn workspace_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        let mut apply = false;
        let mut browse = false;
        let mut watch = self.watching();
        let mut forget = None;
        let can_open = self.job.is_none();
        egui::Window::new("워크스페이스 설정")
            .open(&mut open)
            .default_width(450.)
            .min_width(350.)
            .max_width(620.)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    design::section_header(ui, "등록된 프로젝트");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        browse = ui
                            .add_enabled(can_open, egui::Button::new("폴더 열기…"))
                            .clicked();
                    });
                });
                design::group(ui, |ui| {
                    if self.prefs.recent.is_empty() {
                        ui.weak("등록된 프로젝트 없음");
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("registered-projects")
                            .max_height(170.)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (index, root) in self.prefs.recent.iter().enumerate() {
                                    if index != 0 {
                                        ui.separator();
                                    }
                                    ui.horizontal(|ui| {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add_enabled(
                                                        can_open,
                                                        egui::Button::new("등록 해제"),
                                                    )
                                                    .clicked()
                                                {
                                                    forget = Some(root.clone());
                                                }
                                                ui.with_layout(
                                                    Layout::top_down(Align::Min),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.y = 1.;
                                                        let name = self.project_name(root);
                                                        let name =
                                                            if self.root.as_ref() == Some(root) {
                                                                format!("{name} (현재)")
                                                            } else {
                                                                name
                                                            };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(name).strong(),
                                                            )
                                                            .truncate(),
                                                        );
                                                        design::path_label(ui, root);
                                                    },
                                                );
                                            },
                                        );
                                    });
                                }
                            });
                    }
                });
                if self.root.is_some() {
                    ui.add_space(design::SECTION_GAP - design::CONTROL_GAP);
                    design::section_header(ui, "현재 프로젝트");
                    design::group(ui, |ui| {
                        ui.checkbox(&mut watch, "원본 변경 자동 반영");
                        if let Some(copies) = &self.copies {
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("경로 복사").clicked() {
                                        ui.ctx().copy_text(copies.display().to_string());
                                    }
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.spacing_mut().item_spacing.y = 1.;
                                        ui.label("사본 폴더");
                                        design::path_label(ui, copies);
                                    });
                                });
                            });
                        }
                    });
                }
                egui::CollapsingHeader::new("경로로 열기").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let input = ui.add(
                            egui::TextEdit::singleline(&mut self.text_path)
                                .desired_width((ui.available_width() - 64.).max(100.))
                                .hint_text("Unity 프로젝트 폴더"),
                        );
                        let ready = can_open && !self.text_path.trim().is_empty();
                        apply = ui.add_enabled(ready, egui::Button::new("열기")).clicked()
                            || (ready
                                && input.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    });
                });
                if let Some(error) = &self.settings_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
        self.settings_open = open;
        if forget.is_some() {
            self.forget_candidate = forget;
        }
        if watch != self.watching() {
            if let Some(root) = self.root.clone() {
                self.prefs.pause_sync.retain(|p| p != &root);
                if !watch {
                    self.prefs.pause_sync.push(root);
                }
                self.watch_at = Instant::now();
                self.persist();
            }
        }
        let result = if browse {
            Some(self.request(Request::Workspace))
        } else if apply {
            Some(self.open_workspace(PathBuf::from(self.text_path.trim())))
        } else {
            None
        };
        if let Some(result) = result {
            self.settings_error = result.err();
        }
    }

    fn forget_description(&self, root: &Path) -> String {
        let name = self.project_name(root);
        let text = format!("{name}을(를) 목록에서 제거합니다. 원본과 저장한 사본은 유지됩니다.");
        if self.root.as_deref() == Some(root) {
            format!("{text}\n저장하지 않은 편집은 사라집니다.")
        } else {
            text
        }
    }

    fn confirm_forget(&mut self, root: &Path) {
        if let Err(error) = self.forget_workspace(root) {
            self.settings_error = Some(error);
        }
    }

    #[cfg(any(not(target_os = "macos"), test))]
    fn forget_window(&mut self, ctx: &egui::Context) {
        let Some(root) = self.forget_candidate.clone() else {
            return;
        };
        let dialog = egui::Modal::new(egui::Id::new("forget-workspace")).show(ctx, |ui| {
            ui.set_width(320.);
            ui.heading("프로젝트 등록 해제");
            ui.label(self.forget_description(&root));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let confirm = ui
                    .add_enabled(self.job.is_none(), egui::Button::new("등록 해제"))
                    .clicked();
                let cancel = ui.button("취소").clicked();
                (confirm, cancel)
            })
            .inner
        });
        let (confirm, cancel) = dialog.inner;
        if confirm || cancel || dialog.should_close() {
            self.forget_candidate = None;
        }
        if confirm {
            self.confirm_forget(&root);
        }
    }

    #[cfg(all(target_os = "macos", not(test)))]
    fn native_forget_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(root) = self.forget_candidate.take() else {
            return;
        };
        if self.job.is_some() {
            return;
        }
        // Make Cancel the default button; Return must not discard edits.
        let confirm = "등록 해제";
        let answer = rfd::MessageDialog::new()
            .set_parent(frame)
            .set_title("프로젝트 등록 해제")
            .set_description(self.forget_description(&root))
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(rfd::MessageButtons::OkCancelCustom(
                "취소".into(),
                confirm.into(),
            ))
            .show();
        if answer == rfd::MessageDialogResult::Custom(confirm.into()) {
            self.confirm_forget(&root);
        }
        ctx.request_repaint();
    }
}

impl eframe::App for StudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw_frame(ctx);
        #[cfg(all(target_os = "macos", not(test)))]
        self.native_forget_window(ctx, _frame);
    }
}

impl StudioApp {
    fn draw_frame(&mut self, ctx: &egui::Context) {
        self.collect(ctx);
        if self.job.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.notify("파일 작업 중에는 닫을 수 없습니다.", false);
        }
        let mut intent = None;
        let p = design::Palette::at(ctx);
        egui::TopBottomPanel::top("studio-header")
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(p.window)
                    .inner_margin(egui::Margin::symmetric(design::GUTTER, 5)),
            )
            .show(ctx, |ui| self.toolbar(ui, &mut intent));
        egui::TopBottomPanel::bottom("studio-status")
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(p.window)
                    .inner_margin(egui::Margin::symmetric(design::GUTTER, 3)),
            )
            .show(ctx, |ui| self.footer(ui));
        if self.root.is_some() {
            egui::SidePanel::left("studio-navigation")
                .resizable(false)
                .exact_width(146.0)
                .frame(
                    egui::Frame::new()
                        .fill(p.sidebar)
                        .inner_margin(egui::Margin::symmetric(8, 10)),
                )
                .show(ctx, |ui| self.navigation(ui, &mut intent));
            egui::SidePanel::left("studio-library")
                .resizable(true)
                .default_width(226.0)
                .min_width(176.0)
                .max_width(380.0)
                .frame(
                    egui::Frame::new()
                        .fill(p.content)
                        .inner_margin(egui::Margin::symmetric(8, 10)),
                )
                .show(ctx, |ui| self.sidebar(ui, &mut intent));
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.content)
                    .inner_margin(egui::Margin::same(design::GUTTER)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("studio-preview", self.kind.label()))
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.center(ui, &mut intent));
            });
        if let Some(intent) = intent {
            if let Err(e) = self.request(intent) {
                self.notify(e, true);
            }
        }
        self.workspace_window(ctx);
        #[cfg(any(not(target_os = "macos"), test))]
        self.forget_window(ctx);
        if self.root.is_some() && self.job.is_none() {
            let dropped = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect::<Vec<_>>()
            });
            if !dropped.is_empty() {
                self.import_files(dropped);
            }
        }
        if let Some((started, frames, result)) = &mut self.smoke {
            if self.scan.is_none() && !self.catalog.items.is_empty() {
                *frames += 1;
                if *frames == 3 {
                    result.store(true, Ordering::Relaxed);
                    println!(
                        "MEDIA_STUDIO_GUI_OK: {} catalog entries",
                        self.catalog.items.len()
                    );
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
            }
            if started.elapsed() > Duration::from_secs(30) {
                eprintln!("MEDIA_STUDIO_GUI_FAILED: catalog frame did not settle");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }
}

fn kind_title(kind: Kind) -> &'static str {
    match kind {
        Kind::Vfx => "파티클",
        Kind::Sfx => "효과음",
        Kind::Bgm => "배경음",
        Kind::Shader => "셰이더",
        Kind::Lighting => "조명",
        Kind::Ui => "UI Studio",
    }
}

fn unique_bundle_path(parent: &Path, name: &str) -> PathBuf {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let clean = if clean.trim().is_empty() {
        "Media"
    } else {
        clean.trim()
    };
    for i in 0..10_000 {
        let prefix = if i == 0 {
            clean.to_string()
        } else {
            format!("{clean}-{i}")
        };
        let dest = parent.join(prefix + ".media-studio");
        if !dest.exists() {
            return dest;
        }
    }
    parent.join(format!("{clean}-{}.media-studio", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn frame(ctx: &egui::Context, app: &mut StudioApp) -> usize {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 840.0),
            )),
            ..Default::default()
        };
        let output = ctx.run(raw, |ctx| app.draw_frame(ctx));
        ctx.tessellate(output.shapes, output.pixels_per_point).len()
    }

    fn select_path(app: &mut StudioApp, kind: Kind, asset: &str) {
        let row = app
            .catalog
            .items
            .iter()
            .find(|p| p.path.ends_with(asset))
            .expect(asset)
            .clone();
        app.request(Request::SetKind(kind)).unwrap();
        app.request(Request::Pick(row)).unwrap();
    }

    fn audio_frame(ctx: &egui::Context, app: &mut StudioApp) -> usize {
        let started = Instant::now();
        loop {
            let shapes = frame(ctx, app);
            if app.audio.clip_loaded() {
                return shapes;
            }
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "WAV panel did not load its fixture"
            );
            thread::sleep(Duration::from_millis(3));
        }
    }

    fn fixture_wav(path: &Path) {
        let samples = [0i16, 10000, -2000, 400, 1000, 2000, 0, 10];
        let count = (samples.len() * 2) as u32;
        let mut data = Vec::new();
        data.extend_from_slice(b"RIFF");
        data.extend_from_slice(&(36 + count).to_le_bytes());
        data.extend_from_slice(b"WAVEfmt ");
        data.extend_from_slice(&16u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes()); // PCM
        data.extend_from_slice(&1u16.to_le_bytes()); // mono
        data.extend_from_slice(&44100u32.to_le_bytes());
        data.extend_from_slice(&88200u32.to_le_bytes());
        data.extend_from_slice(&2u16.to_le_bytes());
        data.extend_from_slice(&16u16.to_le_bytes());
        data.extend_from_slice(b"data");
        data.extend_from_slice(&count.to_le_bytes());
        for sample in samples {
            data.extend_from_slice(&sample.to_le_bytes());
        }
        fs::write(path, data).unwrap();
    }

    fn wait_for(ctx: &egui::Context, app: &mut StudioApp, check: impl Fn(&StudioApp) -> bool) {
        let start = Instant::now();
        loop {
            app.watch_at = Instant::now(); // Same production monitor path, no real-time interval in tests.
            frame(ctx, app);
            if check(app) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(8),
                "Catalog condition not reached"
            );
            thread::sleep(Duration::from_millis(8));
        }
    }

    fn project(root: &Path) {
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
    }

    fn live_app(ctx: &egui::Context, root: &Path) -> StudioApp {
        let mut app = StudioApp::new(
            ctx,
            Some(root.to_owned()),
            Some(Arc::new(AtomicBool::new(false))),
        );
        app.smoke = None;
        app
    }

    #[test]
    fn unregister_active_and_inactive_projects_without_deleting_data() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().canonicalize().unwrap().join("A");
        let b = temp.path().canonicalize().unwrap().join("B");
        for root in [&a, &b] {
            fs::create_dir(root).unwrap();
            project(root);
            fixture_wav(&root.join("Assets/clip.wav"));
        }
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &a);
        wait_for(&ctx, &mut app, |a| a.catalog.items.len() == 1);
        let asset = app.catalog.items[0].clone();
        let mut label = catalog::Label::default();
        label.favorite = true;
        app.save_tag(&asset, label);
        let copies = app.copies.clone().unwrap();
        let imported = copies.join("Assets/imported.wav");
        fs::create_dir_all(imported.parent().unwrap()).unwrap();
        fixture_wav(&imported);

        app.open_workspace(b.clone()).unwrap();
        app.forget_workspace(&a).unwrap();
        assert_eq!(app.root.as_ref(), Some(&b));
        assert_eq!(app.prefs.recent, [b.clone()]);
        assert!(!app.prefs.registered_or_new(&a));
        assert!(app.protected().contains(&a));
        app.forget_workspace(&b).unwrap();
        let saved: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&app.prefs).unwrap()).unwrap();
        assert!(saved.last_workspace.is_none());
        assert!(saved.recent.is_empty());
        assert!(!saved.registered_or_new(&b));
        assert!(app.root.is_none() && app.scan.is_none() && app.selection.is_none());
        frame(&ctx, &mut app);
        assert!(app.catalog.items.is_empty());
        assert!(a.join("Assets/clip.wav").is_file());
        assert!(b.join("Assets/clip.wav").is_file());
        assert!(imported.is_file());
        app.open_workspace(a.clone()).unwrap();
        wait_for(&ctx, &mut app, |app| app.catalog.items.len() == 2);
        assert!(app.labels()[&asset.id].favorite);
        assert_eq!(app.copies.as_ref(), Some(&copies));
        assert_eq!(app.prefs.recent, [a]);
    }

    #[test]
    fn switching_look_items_updates_one_texture_in_place() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        for name in ["First", "Other"] {
            fs::write(
                root.join(format!("Assets/{name}.shader")),
                format!("Shader {name} {{}}"),
            )
            .unwrap();
        }
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |app| app.catalog.items.len() == 2);
        let render =
            |app: &mut StudioApp| ctx.run(egui::RawInput::default(), |ctx| app.draw_frame(ctx));
        let mut id = None;
        for i in 0..24 {
            let name = if i % 2 == 0 {
                "First.shader"
            } else {
                "Other.shader"
            };
            select_path(&mut app, Kind::Shader, name);
            let output = render(&mut app);
            let tex = ctx.tex_manager();
            let tex = tex.read();
            let live = *tex
                .allocated()
                .find(|(_, m)| m.name == "studio.look.native")
                .unwrap()
                .0;
            if let Some(expected) = id {
                assert_eq!(live, expected);
                assert!(!output.textures_delta.free.contains(&live));
                assert!(
                    output
                        .textures_delta
                        .set
                        .iter()
                        .any(|(id, delta)| *id == live && delta.pos == Some([0, 0]))
                );
            }
            id = Some(live);
        }
    }

    #[test]
    fn category_switch_releases_clean_audio_and_inactive_preview_textures() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        fixture_wav(&root.join("Assets/clip.wav"));
        fs::write(
            root.join("Assets/Effect.prefab"),
            vfx::fixture_prefab(true, 90, &[]),
        )
        .unwrap();
        fs::write(root.join("Assets/Test.shader"), r#"Shader "Test" {}"#).unwrap();
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |app| app.catalog.items.len() == 3);
        select_path(&mut app, Kind::Sfx, "clip.wav");
        audio_frame(&ctx, &mut app);
        assert!(app.audio.clip_loaded());
        for _ in 0..12 {
            select_path(&mut app, Kind::Vfx, "Effect.prefab");
            frame(&ctx, &mut app);
            assert!(!app.audio.clip_loaded());
            assert_eq!(ctx.tex_manager().read().num_allocated(), 2); // font + sprite
            select_path(&mut app, Kind::Shader, "Test.shader");
            frame(&ctx, &mut app);
            let tex = ctx.tex_manager();
            let tex = tex.read();
            assert_eq!(tex.num_allocated(), 2); // font + lit preview
            assert!(
                tex.allocated()
                    .all(|(_, m)| !m.name.starts_with("Native media studio"))
            );
        }
    }

    #[test]
    fn switching_projects_isolates_managed_imports_and_labels() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let a = root.join("a/Game");
        let b = root.join("b/Game");
        for folder in [&a, &b] {
            project(folder);
            fixture_wav(&folder.join("Assets/shared.wav"));
            fs::write(
                folder.join("Assets/shared.wav.meta"),
                "guid: 1234567890abcdef1234567890abcdef\n",
            )
            .unwrap();
        }
        let external = root.join("local-only.wav");
        fixture_wav(&external);
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &a);
        wait_for(&ctx, &mut app, |a| a.catalog.items.len() == 1);
        select_path(&mut app, Kind::Sfx, "shared.wav");
        let selected = app.selection.clone().unwrap();
        app.save_tag(
            &selected,
            catalog::Label {
                favorite: true,
                ..Default::default()
            },
        );
        app.import_files(vec![external]);
        wait_for(&ctx, &mut app, |a| {
            a.catalog
                .items
                .iter()
                .any(|row| row.workspace_copy && row.name == "local-only")
        });
        assert!(!a.join("Assets/MediaStudioDesktop").exists());
        let original_copies = app.copies.clone().unwrap();

        app.request(Request::Open(b.clone())).unwrap();
        wait_for(&ctx, &mut app, |a| a.catalog.items.len() == 1);
        assert!(!app.catalog.items[0].workspace_copy);
        assert!(!app.labels().contains_key(&selected.id));
        assert_ne!(app.copies.as_ref(), Some(&original_copies));

        app.request(Request::Open(a.clone())).unwrap();
        wait_for(&ctx, &mut app, |a| a.catalog.items.len() == 2);
        assert_eq!(app.prefs.recent, vec![a, b]);
        assert!(app.labels()[&selected.id].favorite);
        assert_eq!(app.copies.as_ref(), Some(&original_copies));
    }

    #[test]
    fn live_sync_keeps_dirty_preview_then_refreshes_and_tracks_guid_rename() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        let source = root.join("Assets/step.wav");
        fixture_wav(&source);
        fs::write(
            files::meta_path(&source),
            "guid: 1234567890abcdef1234567890abcdef\n",
        )
        .unwrap();
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |a| a.catalog.items.len() == 1);
        select_path(&mut app, Kind::Sfx, "step.wav");
        audio_frame(&ctx, &mut app);
        assert_eq!(app.audio.test_frames(), 8);
        app.audio.set_test_gain(6.0);
        let shot = root.join("Assets/shot.wav");
        let mut wav = fs::read(&source).unwrap();
        wav.extend_from_slice(&[0; 8]);
        wav[4..8].copy_from_slice(&60u32.to_le_bytes());
        wav[40..44].copy_from_slice(&24u32.to_le_bytes());
        fs::write(&source, &wav).unwrap();
        fs::rename(&source, &shot).unwrap();
        fs::rename(files::meta_path(&source), files::meta_path(&shot)).unwrap();
        wait_for(&ctx, &mut app, |a| {
            a.sync_preview && a.catalog.items[0].name == "shot"
        });
        assert_eq!(app.selection.as_ref().unwrap().name, "step");
        assert_eq!(app.audio.test_frames(), 8);
        let old = app.selection.clone().unwrap();
        app.reload_preview(&old);
        app.reselect_after_sync(None, None);
        audio_frame(&ctx, &mut app);
        assert_eq!(app.selection.as_ref().unwrap().name, "shot");
        assert_eq!(app.audio.test_frames(), 12);

        fs::remove_file(&shot).unwrap();
        wait_for(&ctx, &mut app, |a| a.catalog.items.is_empty());
        assert!(app.selection.is_none());
        assert!(!app.sync_preview);
    }

    #[test]
    fn lfs_pointer_unblocks_when_payload_appears() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        project(&root);
        let source = root.join("Assets/Footstep.wav");
        fs::write(
            &source,
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 60\n",
                "abc0".repeat(16)
            ),
        )
        .unwrap();
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |a| !a.catalog.items.is_empty());
        assert!(!app.catalog.items[0].ready);
        assert!(
            transfer::export_bundle(
                &root,
                &root.join("blocked"),
                &["Assets/Footstep.wav".into()]
            )
            .is_err()
        );
        fixture_wav(&source);
        wait_for(&ctx, &mut app, |a| a.catalog.items[0].ready);
    }

    #[test]
    fn repository_dropdown_below_title_switches_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let first = root.join("checkout-a");
        let second = root.join("checkout-b");
        for (path, name) in [(&first, "Project-I"), (&second, "Project-II")] {
            project(path);
            fs::create_dir(path.join(".git")).unwrap();
            fs::write(
                path.join(".git/config"),
                format!("[remote \"origin\"]\n  url = git@github.com:team/{name}.git\n"),
            )
            .unwrap();
        }
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &second);
        app.request(Request::Open(first.clone())).unwrap();

        fn text_pos(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<egui::Pos2> {
            fn matches(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::Shape::Text(t) if t.galley.job.text.trim_end() == label => {
                        Some(t.pos + t.galley.rect.center().to_vec2())
                    }
                    egui::Shape::Vec(children) => {
                        children.iter().find_map(|child| matches(child, label))
                    }
                    _ => None,
                }
            }
            shapes.iter().rev().find_map(|s| matches(&s.shape, label))
        }
        fn show(
            app: &mut StudioApp,
            ctx: &egui::Context,
            events: Vec<egui::Event>,
        ) -> egui::FullOutput {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 560.),
                )),
                events,
                ..Default::default()
            };
            ctx.run(raw, |ctx| app.draw_frame(ctx))
        }
        fn click(app: &mut StudioApp, ctx: &egui::Context, pos: egui::Pos2) -> egui::FullOutput {
            let _ = show(app, ctx, vec![egui::Event::PointerMoved(pos)]);
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = show(app, ctx, vec![click(true)]);
            show(app, ctx, vec![click(false)])
        }

        let _ = show(&mut app, &ctx, Vec::new());
        let output = show(&mut app, &ctx, Vec::new());
        let title = text_pos(&output.shapes, "Asset Studio").expect("toolbar title");
        let trigger = text_pos(&output.shapes, "Project-I").expect("repo switcher");
        assert!(trigger.y > title.y && trigger.x < title.x + 100.0);
        assert!(text_pos(&output.shapes, "워크스페이스").is_none());
        let _ = click(&mut app, &ctx, trigger);
        let opened = show(&mut app, &ctx, Vec::new());
        let row = text_pos(&opened.shapes, "Project-II").expect("second repo is in the dropdown");
        let _ = click(&mut app, &ctx, row);
        assert_eq!(app.root.as_ref(), Some(&second));

        let current = show(&mut app, &ctx, Vec::new());
        let trigger = text_pos(&current.shapes, "Project-II").expect("updated switcher");
        let _ = click(&mut app, &ctx, trigger);
        let opened = show(&mut app, &ctx, Vec::new());
        let settings = text_pos(&opened.shapes, "워크스페이스 설정…").expect("settings menu");
        let _ = click(&mut app, &ctx, settings);
        let opened = show(&mut app, &ctx, Vec::new());
        let remove = text_pos(&opened.shapes, "등록 해제").expect("registration action");
        let _ = click(&mut app, &ctx, remove);
        assert!(app.forget_candidate.is_some());
        let dialog = show(&mut app, &ctx, Vec::new());
        assert!(text_pos(&dialog.shapes, "프로젝트 등록 해제").is_some());
        let confirm = text_pos(&dialog.shapes, "등록 해제").expect("confirmation button");
        let _ = click(&mut app, &ctx, confirm);
        assert!(app.forget_candidate.is_none());
        assert_eq!(app.prefs.recent.len(), 1);
        assert!(first.is_dir() && second.is_dir());
    }

    #[test]
    fn redesigned_split_view_renders_in_both_appearances_at_minimum_size() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        fixture_wav(&root.join("Assets/Test.wav"));
        let ctx = egui::Context::default();
        let mut app = StudioApp::new(
            &ctx,
            Some(root.clone()),
            Some(Arc::new(AtomicBool::new(false))),
        );
        app.smoke = None;
        app.scan = None;
        app.catalog = catalog::scan(&root).unwrap();
        app.choose_default(None);
        app.settings_open = true;
        app.prefs
            .project_names
            .insert(root, "긴 프로젝트 이름 ".repeat(30));
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 560.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(raw, |ctx| app.draw_frame(ctx));
            assert_eq!(ctx.style().visuals.dark_mode, theme == egui::Theme::Dark);
            assert!(ctx.tessellate(output.shapes, output.pixels_per_point).len() > 3);
        }
    }

    #[test]
    fn all_asset_tabs_fit_the_minimum_window_in_both_appearances() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        let media = root.join("Assets");
        fixture_wav(&media.join("Step.wav"));
        fixture_wav(&media.join("Music_Loop.wav"));
        fs::write(
            media.join("Effect.prefab"),
            vfx::fixture_prefab(true, 24, &[]),
        )
        .unwrap();
        fs::write(media.join("Material.shader"), "Shader Test {}").unwrap();
        fs::write(
            media.join("Stage.unity"),
            "--- !u!1 &1\nGameObject:\n  m_Name: Stage\n",
        )
        .unwrap();
        fs::write(
            media.join("Screen.uxml"),
            r#"<ui:UXML xmlns:ui="UnityEngine.UIElements"><Style src="Theme.uss" /><ui:Label text="UI Studio" class="title"/></ui:UXML>"#,
        ).unwrap();
        fs::write(
            media.join("Theme.uss"),
            ".title { color: #369; font-size: 24px; }",
        )
        .unwrap();
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |app| app.catalog.items.len() == 7);
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            for (kind, name) in [
                (Kind::Vfx, "Effect.prefab"),
                (Kind::Sfx, "Step.wav"),
                (Kind::Bgm, "Music_Loop.wav"),
                (Kind::Shader, "Material.shader"),
                (Kind::Lighting, "Stage.unity"),
                (Kind::Ui, "Screen.uxml"),
                (Kind::Ui, "Theme.uss"),
            ] {
                select_path(&mut app, kind, name);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900., 560.),
                    )),
                    ..Default::default()
                };
                let output = ctx.run(input, |ctx| app.draw_frame(ctx));
                let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
                assert!(primitives.len() > 4, "{kind:?}");
                assert!(
                    primitives.iter().any(|p| p.clip_rect.width() >= 480.),
                    "{kind:?}: detail has room"
                );
            }
        }
    }

    #[test]
    fn linked_uss_changes_refresh_the_visible_uxml() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        fs::write(
            root.join("Assets/Main.uxml"),
            "<UXML><Style src='Theme.uss'/><Label name='title' class='title' text='Hello'/></UXML>",
        )
        .unwrap();
        let sheet = root.join("Assets/Theme.uss");
        fs::write(&sheet, ".title { color: blue; }").unwrap();
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |app| app.catalog.items.len() == 2);
        select_path(&mut app, Kind::Ui, "Main.uxml");
        wait_for(&ctx, &mut app, |app| {
            app.ui_studio.selected_property("title", "color") == Some("blue")
        });
        fs::write(&sheet, ".title { color: #abcdef; }").unwrap();
        wait_for(&ctx, &mut app, |app| {
            app.ui_studio.selected_property("title", "color") == Some("#abcdef")
        });
        assert_eq!(app.selection.as_ref().unwrap().name, "Main");
        assert_eq!(
            fs::read_to_string(sheet).unwrap(),
            ".title { color: #abcdef; }"
        );
    }

    #[test]
    fn asset_catalog_loads_volume_into_the_shared_preview_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        fs::write(
            root.join("Assets/ExampleVolume.asset"),
            r#"
--- !u!114 &1
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: d7fd9488000d3734a9e00ee676215985, type: 3}
  components:
  - {fileID: 7}
--- !u!114 &7
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: 0b2db86121404754db890f4c8dfe81b2, type: 3}
  active: 1
  intensity:
    m_OverrideState: 1
    m_Value: 1.3
"#,
        )
        .unwrap();
        fs::write(
            root.join("Assets/Particles.prefab"),
            vfx::fixture_prefab(false, 0, &[0.]),
        )
        .unwrap();
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |app| app.catalog.items.len() == 2);
        select_path(&mut app, Kind::Lighting, "/ExampleVolume.asset");
        assert!(frame(&ctx, &mut app) >= 3);
        assert_eq!(app.look.preset.post.bloom, 1.3);
        assert!(app.look.preset.post.affects_frame());
        select_path(&mut app, Kind::Vfx, "/Particles.prefab");
        assert!(frame(&ctx, &mut app) >= 3);
        assert_eq!(app.look.preset.post.bloom, 1.3);
    }

    #[test]
    fn local_native_egui_frames_and_audio_import() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        project(&root);
        fs::write(
            root.join("Assets/Particles.prefab"),
            vfx::fixture_prefab(false, 0, &[0.]),
        )
        .unwrap();
        fs::write(
            root.join("Assets/Preview.shader"),
            "Shader \"Interlude/Toon Surface\" {}",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Lighting.unity"),
            "%YAML 1.1\n--- !u!108 &1\nLight:\n  m_Enabled: 1\n  m_Type: 1\n  m_Intensity: 0.8\n",
        )
        .unwrap();
        let ctx = egui::Context::default();
        let mut app = live_app(&ctx, &root);
        wait_for(&ctx, &mut app, |app| app.catalog.items.len() == 3);
        select_path(&mut app, Kind::Vfx, "/Particles.prefab");
        assert!(frame(&ctx, &mut app) >= 3, "VFX pane failed to draw");
        select_path(&mut app, Kind::Shader, "/Preview.shader");
        assert!(frame(&ctx, &mut app) >= 3, "Shader pane failed to draw");
        select_path(&mut app, Kind::Lighting, "/Lighting.unity");
        assert!(frame(&ctx, &mut app) >= 3, "Lighting pane failed to draw");
        assert_eq!(app.look.preset.rig.lights.len(), 1);

        let scratch = tempfile::tempdir().unwrap();
        let scratch_root = scratch.path().canonicalize().unwrap();
        fs::create_dir(scratch_root.join("Assets")).unwrap();
        fs::create_dir(scratch_root.join("ProjectSettings")).unwrap();
        let wav = scratch_root.join("test.wav");
        fixture_wav(&wav);
        let selected = transfer::import_files(&scratch_root, &[wav.clone()], Kind::Sfx).unwrap();
        transfer::import_files(&scratch_root, &[wav], Kind::Bgm).unwrap();
        app.open_workspace(scratch_root.clone()).unwrap();
        app.scan = None;
        app.catalog = catalog::scan(&scratch_root).unwrap();
        app.kind = Kind::Sfx;
        app.choose_default(Some(selected[0].clone()));
        assert!(audio_frame(&ctx, &mut app) >= 3, "SFX pane failed to draw");
        app.request(Request::SetKind(Kind::Bgm)).unwrap();
        assert_eq!(app.selection.as_ref().unwrap().kind, Kind::Bgm);
        assert!(audio_frame(&ctx, &mut app) >= 3, "BGM pane failed to draw");
        assert!(app.selection.as_ref().unwrap().ready);
    }
}
