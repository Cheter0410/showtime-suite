//! The window: one card per app with its state and what can be done
//! (Install, Update, Open). Network and installs run on worker threads that
//! report back through a channel.

use crate::batch::{self, Batch, Item, Line, Outcome, Pending};
use crate::catalog::{self, AppDef, Catalog};
use crate::dev::{self, RepoState, Settings, Step};
use crate::github::{self, Release};
use crate::ops::{self, Found, InstallError, Ops};
use crate::stage;
use crate::system::{self, Installed};
use egui::{pos2, vec2, Color32, CornerRadius, Frame, Margin, Rect, RichText, Shape, Vec2};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A source checkout, its git state, and why git failed there (if it did).
type RepoEntry = (Option<PathBuf>, Option<RepoState>, Option<String>);

use crate::ui_kit::{self, c, sp, ts, Brand, Status};

/// The amber of a warm stage light: the suite's own colour.
const AMBER: Color32 = Color32::from_rgb(255, 196, 92);
const BRAND: Brand = Brand {
    color: AMBER,
    on: c::INK,
};
/// Status colours by their meaning here (tokens of the suite).
const MUTED: Color32 = c::TEXT2;
const WARN: Color32 = c::WARN;
const ERROR: Color32 = c::ERROR;
const OK: Color32 = c::OK;
/// The window's smallest size.
pub const MIN_SIZE: [f32; 2] = [520.0, 420.0];

#[cfg(test)]
#[path = "ui_tests.rs"]
mod ui_tests;

#[cfg(test)]
#[path = "ui_flow_tests.rs"]
mod ui_flow_tests;

/// This program as an entry of its own releases (self-update).
const SELF_RELEASES: &str = "Cheter0410/showtime-suite-releases";
/// Its id among the apps.
const SELF_ID: &str = "showtime-suite";

enum Msg {
    Catalog(Catalog),
    Detected(String, Found),
    Latest(String, Result<Option<Release>, String>),
    /// The releases of an app that have a file for this system, newest first.
    Versions(String, Result<Vec<Release>, String>),
    Icon(String, Vec<u8>),
    Progress(String, u64, u64),
    Installing(String),
    Finished(String, Result<(), InstallError>),
    SelfLatest(Option<Release>),
    /// Source checkouts found: (app id, (folder, state, git problem)).
    Repos(Vec<(String, RepoEntry)>),
    /// An app was uninstalled (or not).
    Removed(String, Result<(), String>),
    /// A program without a window was stopped, or its autostart switched (or not).
    Switched(String, Result<(), String>),
    /// A source checkout was deleted (or not).
    Deleted(String, Result<String, String>),
}

#[derive(Clone, Copy, PartialEq)]
enum Job {
    Download(u64, u64),
    Install,
    Remove,
    /// A program without a window is being stopped.
    Stop,
}

struct Card {
    def: AppDef,
    installed: Option<Installed>,
    detected: bool,
    running: bool,
    /// Starts with the computer (only programs without a window have the switch).
    autostart: Option<bool>,
    latest: Option<Result<Option<Release>, String>>,
    job: Option<Job>,
    message: Option<(String, bool)>,
    notes_open: bool,
    /// The list of versions, when it is open.
    versions: Option<Versions>,
    /// The version not to offer: the user went back to an older one.
    held: Option<String>,
    /// What is held back once the running install is through.
    hold_next: Option<String>,
    /// "Remove from this computer?" is being asked.
    confirm_remove: bool,
    /// A program without a window: starting (true) or stopping it is being asked.
    confirm_run: Option<bool>,
    icon: Option<egui::TextureHandle>,
}

/// "Earlier versions…" on a card.
#[derive(Default)]
struct Versions {
    /// None while GitHub is asked.
    list: Option<Result<Vec<Release>, String>>,
    /// The version whose notes are shown.
    notes: Option<String>,
    /// The version asked about before it is installed.
    ask: Option<String>,
}

impl Card {
    /// Shows something that makes only its own tile longer.
    fn unfolded(&self) -> bool {
        self.notes_open || self.versions.is_some()
    }
}

pub struct Launcher {
    cards: Vec<Card>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    last_detect: Instant,
    self_update: Option<Release>,
    self_job: Option<Job>,
    self_error: Option<String>,
    icons_wanted: HashMap<String, bool>,
    settings: Settings,
    /// App id -> (checkout, state, git problem), for the developer section.
    repos: HashMap<String, RepoEntry>,
    last_repo_scan: Option<Instant>,
    dev_message: Option<(String, bool)>,
    /// A source folder being typed in (app id, text).
    path_edit: Option<(String, String)>,
    /// App id whose checkout is asked to be deleted / being deleted.
    delete_ask: Option<String>,
    deleting: Option<String>,
    /// The stage banner (made on first use).
    banner: Option<egui::TextureHandle>,
    /// "Update all" at work, and what came of the last one.
    batch: Option<Batch>,
    summary: Vec<Line>,
    /// GitHub, the installed apps and this process (made up in the tests).
    ops: Arc<dyn Ops>,
    /// Size and place of the window.
    pub window: ui_kit::window::Keeper,
}

/// What the developer section asks for.
enum DevAction {
    Release(String),
    Install(String),
    Clone(String),
    ReleaseAll,
    InstallAll,
    EditPath(String),
    SetPath(String, String),
    CancelPath,
    /// Ask before deleting the checkout.
    Delete(String),
    DeleteConfirm(String),
    DeleteCancel,
}

impl Launcher {
    pub fn new(ctx: &egui::Context, window: ui_kit::window::Keeper) -> Self {
        let mut l = Self::offline(ctx, Settings::load(), Catalog::load());
        l.window = window;
        l.take_pending();
        l.refresh(ctx);
        // The live catalog (new apps without a new Showtime Suite).
        let (tx, c) = (l.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Ok(cat) = Catalog::fetch() {
                let _ = tx.send(Msg::Catalog(cat));
                c.request_repaint();
            }
        });
        // A newer Showtime Suite?
        let (tx, c, ops) = (l.tx.clone(), ctx.clone(), l.ops.clone());
        std::thread::spawn(move || {
            let me = self_def();
            let r = latest(ops.as_ref(), &me)
                .ok()
                .flatten()
                .filter(|r| github::is_newer(&r.version, env!("CARGO_PKG_VERSION")));
            let _ = tx.send(Msg::SelfLatest(r));
            c.request_repaint();
        });
        l
    }

    /// The window without looking anything up yet (tests show it with made-up states).
    fn offline(ctx: &egui::Context, settings: Settings, catalog: Catalog) -> Self {
        ui_kit::apply(ctx, BRAND);
        let (tx, rx) = channel();
        let mut l = Self {
            cards: Vec::new(),
            tx,
            rx,
            last_detect: Instant::now(),
            self_update: None,
            self_job: None,
            self_error: None,
            icons_wanted: HashMap::new(),
            settings,
            repos: HashMap::new(),
            last_repo_scan: None,
            dev_message: None,
            path_edit: None,
            delete_ask: None,
            deleting: None,
            banner: None,
            batch: None,
            summary: Vec::new(),
            ops: Arc::new(ops::System),
            window: ui_kit::window::Keeper::default(),
        };
        l.set_catalog(catalog, ctx);
        l
    }

    fn set_catalog(&mut self, cat: Catalog, ctx: &egui::Context) {
        let mut old: HashMap<String, Card> = self
            .cards
            .drain(..)
            .map(|c| (c.def.id.clone(), c))
            .collect();
        for def in cat.apps {
            let card = match old.remove(&def.id) {
                Some(mut c) => {
                    c.def = def;
                    c
                }
                None => {
                    let icon =
                        catalog::built_in_icon(&def.id).and_then(|b| texture(ctx, &def.id, b));
                    if icon.is_none() {
                        if let Some(url) = def.icon_url.clone() {
                            if self.icons_wanted.insert(def.id.clone(), true).is_none() {
                                let (tx, id, c) = (self.tx.clone(), def.id.clone(), ctx.clone());
                                std::thread::spawn(move || {
                                    if let Ok(r) = crate::github::http().get(&url).call() {
                                        let mut v = Vec::new();
                                        if std::io::Read::read_to_end(&mut r.into_reader(), &mut v)
                                            .is_ok()
                                        {
                                            let _ = tx.send(Msg::Icon(id, v));
                                            c.request_repaint();
                                        }
                                    }
                                });
                            }
                        }
                    }
                    Card {
                        def,
                        installed: None,
                        detected: false,
                        running: false,
                        autostart: None,
                        latest: None,
                        job: None,
                        message: None,
                        notes_open: false,
                        versions: None,
                        held: None,
                        hold_next: None,
                        confirm_remove: false,
                        confirm_run: None,
                        icon,
                    }
                }
            };
            let held = self.settings.held.get(&card.def.id).cloned();
            self.cards.push(Card { held, ..card });
        }
    }

    /// Look for installed copies and the newest releases (all apps).
    fn refresh(&mut self, ctx: &egui::Context) {
        for c in &mut self.cards {
            c.latest = None;
        }
        let defs: Vec<AppDef> = self.cards.iter().map(|c| c.def.clone()).collect();
        self.detect(ctx);
        for def in defs {
            let (tx, c, ops) = (self.tx.clone(), ctx.clone(), self.ops.clone());
            std::thread::spawn(move || {
                let r = latest(ops.as_ref(), &def);
                let _ = tx.send(Msg::Latest(def.id, r));
                c.request_repaint();
            });
        }
    }

    /// Which apps are installed and running (cheap, runs every few seconds).
    fn detect(&mut self, ctx: &egui::Context) {
        self.last_detect = Instant::now();
        let defs: Vec<AppDef> = self.cards.iter().map(|c| c.def.clone()).collect();
        let (tx, c, ops) = (self.tx.clone(), ctx.clone(), self.ops.clone());
        std::thread::spawn(move || {
            for def in defs {
                let found = ops.look(&def);
                let _ = tx.send(Msg::Detected(def.id, found));
            }
            c.request_repaint();
        });
    }

    fn card_mut(&mut self, id: &str) -> Option<&mut Card> {
        self.cards.iter_mut().find(|c| c.def.id == id)
    }

    fn drain(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Catalog(cat) => {
                    let new: Vec<AppDef> = cat
                        .apps
                        .iter()
                        .filter(|a| !self.cards.iter().any(|c| c.def.id == a.id))
                        .cloned()
                        .collect();
                    self.set_catalog(cat, ctx);
                    if !new.is_empty() {
                        self.refresh(ctx);
                    }
                }
                Msg::Detected(id, found) => {
                    if let Some(c) = self.card_mut(&id) {
                        c.installed = found.installed;
                        c.running = found.running;
                        c.autostart = found.autostart;
                        c.detected = true;
                    }
                }
                Msg::Latest(id, r) => {
                    if let Some(c) = self.card_mut(&id) {
                        c.latest = Some(r);
                    }
                }
                Msg::Versions(id, r) => {
                    if let Some(v) = self.card_mut(&id).and_then(|c| c.versions.as_mut()) {
                        v.list = Some(r);
                    }
                }
                Msg::Icon(id, bytes) => {
                    let t = texture(ctx, &id, &bytes);
                    if let Some(c) = self.card_mut(&id) {
                        c.icon = t;
                    }
                }
                Msg::Progress(id, d, t) => {
                    if id == SELF_ID {
                        self.self_job = Some(Job::Download(d, t));
                    } else if let Some(c) = self.card_mut(&id) {
                        c.job = Some(Job::Download(d, t));
                    }
                }
                Msg::Installing(id) => {
                    if id == SELF_ID {
                        self.self_job = Some(Job::Install);
                    } else if let Some(c) = self.card_mut(&id) {
                        c.job = Some(Job::Install);
                    }
                }
                Msg::Finished(id, r) => {
                    let outcome = match &r {
                        Ok(()) => Outcome::Updated,
                        Err(InstallError::Running) => Outcome::Running,
                        Err(InstallError::Failed(e)) => Outcome::Failed(e.clone()),
                    };
                    if id == SELF_ID {
                        self.self_job = None;
                        self.self_error = match &outcome {
                            Outcome::Failed(e) => Some(e.clone()),
                            _ => None,
                        };
                    } else if let Some(c) = self.card_mut(&id) {
                        c.job = None;
                        c.message = Some(match r {
                            Ok(()) => (format!("{} is installed.", c.def.name), false),
                            Err(InstallError::Running) => (
                                format!(
                                    "{} is running. {} it first - a show may be going on.",
                                    c.def.name,
                                    quit_word(&c.def)
                                ),
                                true,
                            ),
                            Err(InstallError::Failed(e)) => (e, true),
                        });
                    }
                    if outcome == Outcome::Updated {
                        let hold = self.card_mut(&id).and_then(|c| c.hold_next.take());
                        self.hold(&id, hold);
                    }
                    self.detect(ctx);
                    self.batch_finished(&id, outcome, ctx);
                }
                Msg::SelfLatest(r) => self.self_update = r,
                Msg::Repos(list) => {
                    for (id, entry) in list {
                        self.repos.insert(id, entry);
                    }
                }
                Msg::Removed(id, r) => {
                    if let Some(c) = self.card_mut(&id) {
                        c.job = None;
                        c.message = Some(match r {
                            Ok(()) => (format!("{} was removed.", c.def.name), false),
                            Err(e) => (e, true),
                        });
                    }
                    self.detect(ctx);
                }
                Msg::Switched(id, r) => {
                    if let Some(c) = self.card_mut(&id) {
                        c.job = None;
                        c.message = r.err().map(|e| (e, true));
                    }
                    self.detect(ctx);
                }
                Msg::Deleted(id, r) => {
                    self.deleting = None;
                    if r.is_ok() {
                        self.settings.repos.remove(&id);
                        self.settings.save();
                        self.repos.remove(&id);
                    }
                    self.dev_message = Some(match r {
                        Ok(m) => (m, false),
                        Err(e) => (e, true),
                    });
                    self.scan_repos(ctx);
                }
            }
        }
    }

    /// Apps with a source repository: the catalog's, then Showtime Suite itself.
    fn dev_apps(&self) -> Vec<AppDef> {
        let mut v: Vec<AppDef> = self
            .cards
            .iter()
            .filter(|c| c.def.dev.is_some())
            .map(|c| c.def.clone())
            .collect();
        v.push(self_def());
        v
    }

    /// Find the source checkouts and their git state (off the UI thread).
    fn scan_repos(&mut self, ctx: &egui::Context) {
        self.last_repo_scan = Some(Instant::now());
        let (apps, settings, tx, c) = (
            self.dev_apps(),
            self.settings.clone(),
            self.tx.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let list = apps
                .iter()
                .map(|a| {
                    let dir = dev::find_checkout(a, &settings);
                    let state = dir.as_deref().and_then(dev::repo_state);
                    let problem = match (&dir, &state) {
                        (Some(d), None) => Some(dev::git_problem(d)),
                        _ => None,
                    };
                    (a.id.clone(), (dir, state, problem))
                })
                .collect();
            let _ = tx.send(Msg::Repos(list));
            c.request_repaint();
        });
    }

    /// The checkout of an app, if it is a usable git checkout.
    fn checkout(&self, id: &str) -> Option<PathBuf> {
        self.repos
            .get(id)
            .filter(|(_, s, _)| s.is_some())
            .and_then(|(d, _, _)| d.clone())
    }

    fn dev_action(&mut self, action: DevAction, ctx: &egui::Context) {
        let apps = self.dev_apps();
        let release_step = |a: &AppDef, dir: PathBuf| {
            Some(Step {
                name: format!("Release {}", a.name),
                dir,
                command: a.dev.as_ref()?.release.clone()?,
            })
        };
        let install_step = |a: &AppDef, dir: PathBuf| {
            Some(Step {
                name: format!("Install {}", a.name),
                dir,
                command: dev::install_command(a)?,
            })
        };
        let one = |id: &str, make: &dyn Fn(&AppDef, PathBuf) -> Option<Step>| -> Vec<Step> {
            apps.iter()
                .find(|a| a.id == id)
                .and_then(|a| make(a, self.checkout(id)?))
                .into_iter()
                .collect()
        };
        let all = |make: &dyn Fn(&AppDef, PathBuf) -> Option<Step>| -> Vec<Step> {
            apps.iter()
                .filter_map(|a| make(a, self.checkout(&a.id)?))
                .collect()
        };
        let run = match action {
            DevAction::Release(id) => Some(one(&id, &release_step)),
            DevAction::Install(id) => Some(one(&id, &install_step)),
            DevAction::ReleaseAll => Some(all(&release_step)),
            DevAction::InstallAll => Some(all(&install_step)),
            DevAction::Clone(id) => {
                let others: Vec<PathBuf> = self
                    .repos
                    .values()
                    .filter_map(|(d, _, _)| d.clone())
                    .collect();
                let app = apps.iter().find(|a| a.id == id);
                match (app, app.and_then(|a| dev::default_dir(a, &others))) {
                    (Some(app), Some(target)) => {
                        let parent = target.parent().map(PathBuf::from).unwrap_or_default();
                        let _ = std::fs::create_dir_all(&parent);
                        let repo = app.dev.as_ref().map(|d| d.repo.clone()).unwrap_or_default();
                        self.settings.repos.insert(id, target.display().to_string());
                        self.settings.save();
                        Some(vec![Step {
                            name: format!("Clone {} into {}", app.name, target.display()),
                            dir: parent,
                            command: format!(
                                "git clone https://github.com/{repo}.git {}",
                                dev::quote(&target.display().to_string())
                            ),
                        }])
                    }
                    _ => None,
                }
            }
            DevAction::EditPath(id) => {
                let cur = self
                    .repos
                    .get(&id)
                    .and_then(|(d, _, _)| d.as_ref())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.path_edit = Some((id, cur));
                None
            }
            DevAction::SetPath(id, text) => {
                let t = text.trim();
                if t.is_empty() {
                    self.settings.repos.remove(&id);
                } else {
                    let p = match (t.strip_prefix("~/"), dirs::home_dir()) {
                        (Some(rest), Some(home)) => home.join(rest),
                        _ => PathBuf::from(t),
                    };
                    self.settings.repos.insert(id, p.display().to_string());
                }
                self.settings.save();
                self.path_edit = None;
                None
            }
            DevAction::CancelPath => {
                self.path_edit = None;
                None
            }
            DevAction::Delete(id) => {
                self.delete_ask = Some(id);
                None
            }
            DevAction::DeleteCancel => {
                self.delete_ask = None;
                None
            }
            DevAction::DeleteConfirm(id) => {
                self.delete_ask = None;
                if let Some(dir) = self.repos.get(&id).and_then(|(d, _, _)| d.clone()) {
                    self.deleting = Some(id.clone());
                    let (tx, c) = (self.tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let r = dev::delete_checkout(&dir)
                            .map(|()| format!("Deleted {}.", short_path(&dir)));
                        let _ = tx.send(Msg::Deleted(id, r));
                        c.request_repaint();
                    });
                }
                None
            }
        };
        if let Some(steps) = run {
            self.dev_message = Some(if steps.is_empty() {
                ("Nothing to do: no source folder found.".into(), true)
            } else {
                let title = if steps.len() == 1 {
                    steps[0].name.clone()
                } else if steps[0].name.starts_with("Release") {
                    "Release all apps".into()
                } else {
                    "Install all apps from source".into()
                };
                match dev::open_terminal(&title, &steps) {
                    Ok(()) => (format!("Opened a terminal: {title}"), false),
                    Err(e) => (e, true),
                }
            });
        }
        self.scan_repos(ctx);
    }

    fn start_remove(&mut self, id: &str, ctx: &egui::Context) {
        let (tx, ops) = (self.tx.clone(), self.ops.clone());
        let Some(c) = self.card_mut(id) else { return };
        let Some(inst) = c.installed.clone() else {
            return;
        };
        c.confirm_remove = false;
        c.job = Some(Job::Remove);
        let (def, cx) = (c.def.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = ops.uninstall(&def, &inst);
            let _ = tx.send(Msg::Removed(def.id.clone(), r));
            cx.request_repaint();
        });
    }

    /// Start a program without a window, or stop it (on a worker thread: it waits for the end).
    fn run_background(&mut self, id: &str, on: bool, ctx: &egui::Context) {
        let (tx, cx, ops) = (self.tx.clone(), ctx.clone(), self.ops.clone());
        let Some(c) = self.card_mut(id) else { return };
        c.confirm_run = None;
        let Some(inst) = c.installed.clone() else {
            return;
        };
        if on {
            c.message = ops.launch(&c.def, &inst).err().map(|e| (e, true));
            // It is there in a moment: look again soon.
            if let Some(t) = Instant::now().checked_sub(Duration::from_secs(3)) {
                self.last_detect = t;
            }
            return;
        }
        c.job = Some(Job::Stop);
        c.message = None;
        let def = c.def.clone();
        std::thread::spawn(move || {
            let r = ops.stop(&def, &inst);
            let _ = tx.send(Msg::Switched(def.id, r));
            cx.request_repaint();
        });
    }

    fn switch_autostart(&mut self, id: &str, on: bool, ctx: &egui::Context) {
        let (tx, cx, ops) = (self.tx.clone(), ctx.clone(), self.ops.clone());
        let Some(c) = self.card_mut(id) else { return };
        let Some(inst) = c.installed.clone() else {
            return;
        };
        c.autostart = Some(on);
        c.message = None;
        let def = c.def.clone();
        std::thread::spawn(move || {
            let r = ops.set_autostart(&def, &inst, on);
            let _ = tx.send(Msg::Switched(def.id, r));
            cx.request_repaint();
        });
    }

    fn start_install(&mut self, id: &str, ctx: &egui::Context) {
        let Some(c) = self.cards.iter().find(|c| c.def.id == id) else {
            return;
        };
        let Some(Ok(Some(release))) = c.latest.clone() else {
            return;
        };
        let Some(asset) = system::pick_asset(&c.def, &release).cloned() else {
            return;
        };
        let def = c.def.clone();
        self.spawn_install(
            None,
            Item {
                def,
                release,
                asset,
            },
            ctx,
        );
    }

    /// Show or close the list of versions; GitHub is asked each time it opens.
    fn show_versions(&mut self, id: &str, ctx: &egui::Context) {
        let (tx, cx, ops) = (self.tx.clone(), ctx.clone(), self.ops.clone());
        let Some(c) = self.card_mut(id) else { return };
        if c.versions.take().is_some() {
            return;
        }
        c.versions = Some(Versions::default());
        c.notes_open = false;
        c.message = None;
        let def = c.def.clone();
        std::thread::spawn(move || {
            let r = ops
                .releases(&def.releases, 100)
                .map(|all| github::usable(all, |r| system::pick_asset(&def, r).is_some()));
            let _ = tx.send(Msg::Versions(def.id, r));
            cx.request_repaint();
        });
    }

    /// Install the version chosen in the list, the same way as an update. A newer one there is is
    /// held back afterwards.
    fn install_version(&mut self, id: &str, version: &str, ctx: &egui::Context) {
        let Some(c) = self.card_mut(id) else { return };
        let Some(Ok(list)) = c.versions.take().and_then(|v| v.list) else {
            return;
        };
        let Some(release) = list.iter().find(|r| r.version == version).cloned() else {
            return;
        };
        let Some(asset) = system::pick_asset(&c.def, &release).cloned() else {
            return;
        };
        let hold = list
            .first()
            .map(|r| r.version.clone())
            .filter(|v| github::is_newer(v, version));
        let def = c.def.clone();
        self.spawn_install(
            hold,
            Item {
                def,
                release,
                asset,
            },
            ctx,
        );
    }

    /// Hold a version of an app back, or offer it again (`None`).
    fn hold(&mut self, id: &str, version: Option<String>) {
        if let Some(c) = self.card_mut(id) {
            c.held.clone_from(&version);
        }
        let changed = match version {
            Some(v) => self.settings.held.insert(id.to_string(), v.clone()) != Some(v),
            None => self.settings.held.remove(id).is_some(),
        };
        if changed {
            self.settings.save();
        }
    }

    /// Download and install on a worker thread, which reports back. `hold` is the version not to
    /// offer once that worked.
    fn spawn_install(&mut self, hold: Option<String>, item: Item, ctx: &egui::Context) {
        let Item {
            def,
            release,
            asset,
        } = item;
        let job = Some(Job::Download(0, asset.size));
        if def.id == SELF_ID {
            self.self_job = job;
            self.self_error = None;
        } else if let Some(c) = self.card_mut(&def.id) {
            c.job = job;
            c.message = None;
            c.versions = None;
            c.hold_next = hold;
        }
        let (tx, cx, ops) = (self.tx.clone(), ctx.clone(), self.ops.clone());
        std::thread::spawn(move || {
            let send = |m: Msg| {
                let _ = tx.send(m);
                cx.request_repaint();
            };
            let progress = |d, t| send(Msg::Progress(def.id.clone(), d, t));
            let installing = || send(Msg::Installing(def.id.clone()));
            let r = if def.id == SELF_ID {
                let r = ops.download(&asset, &progress).and_then(|file| {
                    installing();
                    ops.install_self(&def, &file, &release.version)
                });
                if r.is_ok() {
                    // The new version takes over: quit (it was started already).
                    ops.quit();
                }
                r.map_err(InstallError::Failed)
            } else {
                ops::install_release(ops.as_ref(), &def, &release, &asset, &progress, &installing)
            };
            send(Msg::Finished(def.id.clone(), r));
        });
    }

    fn start_self_update(&mut self, ctx: &egui::Context) {
        let Some(release) = self.self_update.clone() else {
            return;
        };
        let def = self_def();
        let Some(asset) = system::pick_asset(&def, &release).cloned() else {
            system::open_url(&release.page);
            return;
        };
        self.spawn_install(
            None,
            Item {
                def,
                release,
                asset,
            },
            ctx,
        );
    }

    /// Something is being downloaded, installed or removed.
    fn busy(&self) -> bool {
        self.batch.is_some()
            || self.self_job.is_some()
            || self.cards.iter().any(|c| c.job.is_some())
    }

    /// What "Update all" would do: every app with an update, Showtime Suite last.
    fn updates(&self) -> Vec<Item> {
        let apps = self.cards.iter().filter(|c| has_update(c)).filter_map(|c| {
            let Some(Ok(Some(r))) = &c.latest else {
                return None;
            };
            Some((c.def.clone(), r.clone()))
        });
        let me = self.self_update.iter().map(|r| (self_def(), r.clone()));
        apps.chain(me)
            .filter_map(|(def, release)| {
                let asset = system::pick_asset(&def, &release)?.clone();
                Some(Item {
                    def,
                    release,
                    asset,
                })
            })
            .collect()
    }

    fn start_update_all(&mut self, ctx: &egui::Context) {
        let items = self.updates();
        if items.is_empty() || self.busy() {
            return;
        }
        self.summary.clear();
        for c in &mut self.cards {
            c.message = None;
            c.confirm_remove = false;
            c.confirm_run = None;
        }
        self.batch = Some(Batch::new(items));
        self.batch_step(ctx);
    }

    /// Start the update whose turn it is, or end with the summary.
    fn batch_step(&mut self, ctx: &egui::Context) {
        let Some(b) = &self.batch else { return };
        match b.current().cloned() {
            Some(item) => {
                if item.def.id == SELF_ID {
                    // This process ends with it: the new one shows the summary.
                    self.settings.pending = Some(Pending {
                        lines: b.lines.clone(),
                        version: item.release.version.clone(),
                    });
                    self.settings.save();
                }
                self.spawn_install(None, item, ctx);
            }
            None => self.summary = self.batch.take().map(|b| b.lines).unwrap_or_default(),
        }
    }

    /// An install ended: if it was the one "Update all" waits for, go on.
    fn batch_finished(&mut self, id: &str, outcome: Outcome, ctx: &egui::Context) {
        let Some(b) = &mut self.batch else { return };
        if b.current().is_none_or(|i| i.def.id != id) {
            return;
        }
        b.finish(outcome);
        if id == SELF_ID {
            self.settings.pending = None;
            self.settings.save();
        }
        self.batch_step(ctx);
    }

    /// "Update all" ended with a new Showtime Suite: this one tells how it went.
    fn take_pending(&mut self) {
        if let Some(p) = self.settings.pending.take() {
            self.summary = p.lines(env!("CARGO_PKG_VERSION"));
            self.settings.save();
        }
    }
}

/// The newest release of an app that has a file for this system.
fn latest(ops: &dyn Ops, def: &AppDef) -> Result<Option<Release>, String> {
    let all = ops.releases(&def.releases, 20)?;
    Ok(github::newest(&all, |r| {
        system::pick_asset(def, r).is_some()
    }))
}

/// Showtime Suite in its own releases (for self-update).
fn self_def() -> AppDef {
    AppDef {
        id: SELF_ID.into(),
        name: "Showtime Suite".into(),
        tagline: String::new(),
        color: String::new(),
        releases: SELF_RELEASES.into(),
        icon_url: None,
        macos: Some(catalog::MacDef {
            asset_suffix: ".dmg".into(),
            app: "Showtime Suite.app".into(),
        }),
        windows: Some(catalog::WinDef {
            asset_prefix: "Showtime-Suite-Setup-".into(),
            asset_suffix: ".exe".into(),
            inno_app_id: "{D832F8E4-E533-492A-BD70-E4C6692C12B6}".into(),
            exe: "showtime-suite.exe".into(),
        }),
        linux: Some(catalog::LinuxDef {
            asset_suffix: "-linux-x86_64.tar.gz".into(),
            bin: "showtime-suite".into(),
        }),
        dev: Some(catalog::DevDef {
            repo: "Cheter0410/showtime-suite".into(),
            folder: "showtime-suite".into(),
            release: Some("./release.sh".into()),
            install_macos: Some("bash install-mac.sh".into()),
            install_linux: Some("./install.sh".into()),
        }),
        background: None,
    }
}

fn texture(ctx: &egui::Context, id: &str, bytes: &[u8]) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture(format!("app-{id}"), color, egui::TextureOptions::LINEAR))
}

fn os_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "windows") {
        "Windows"
    } else {
        "Linux"
    }
}

fn fmt_mb(b: u64) -> String {
    format!("{:.1} MB", b as f64 / 1_048_576.0)
}

/// What a card's buttons offer.
enum Action {
    Install,
    Open,
    Notes,
    Page(String),
    /// Show / hide the list of versions.
    Versions,
    /// Show / hide the notes of a version in the list.
    VersionNotes(String),
    /// Ask before installing a version from the list (`None`: back to the list).
    AskVersion(Option<String>),
    InstallVersion(String),
    /// Offer the version that is held back again.
    Offer,
    /// Show / hide the "remove?" question.
    AskRemove(bool),
    Remove,
    /// Ask before a program without a window starts (true) or stops; `None`: never mind.
    AskRun(Option<bool>),
    Run(bool),
    Autostart(bool),
}

impl eframe::App for Launcher {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain(&ctx);
        // Running / installed state changes outside Showtime Suite: look again.
        if self.last_detect.elapsed() > Duration::from_secs(4) && !self.busy() {
            self.detect(&ctx);
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        self.window.track(&ctx);

        let root = ui.max_rect();
        ui.painter().rect_filled(root, 0.0, c::BG0);
        // The stage: a lit banner across the top, the title on its dark side.
        let hero_h = (root.height() * 0.30).clamp(150.0, 220.0);
        let hero = Rect::from_min_size(root.min, vec2(root.width(), hero_h));
        let refresh = self.hero(ui, hero, &ctx);
        if refresh {
            self.refresh(&ctx);
        }
        let body = Rect::from_min_max(pos2(root.left(), hero.bottom()), root.max);
        let mut actions: Vec<(String, Action)> = Vec::new();
        let mut dev_actions: Vec<DevAction> = Vec::new();
        let mut self_go = false;
        let mut batch_go = None;
        let updates = self.updates();
        let busy = self.busy();
        let dev_on = self.settings.dev_mode && dev::available();
        if dev_on
            && self
                .last_repo_scan
                .is_none_or(|t| t.elapsed() > Duration::from_secs(10))
        {
            self.scan_repos(&ctx);
        }
        let dev_apps = if dev_on { self.dev_apps() } else { Vec::new() };
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                Frame::new().inner_margin(Margin { left: 28, right: 28, top: 4, bottom: 20 }).show(ui, |ui| {
                    batch_go = batch_bar(ui, self.batch.as_ref(), &self.summary, &updates, busy, self.self_job);
                    // A newer Showtime Suite.
                    if let Some(r) = self.self_update.clone().filter(|_| self.batch.is_none()) {
                        self_go = self_update_bar(ui, &r, self.self_job, self.self_error.as_deref());
                        ui.add_space(sp::M);
                    }
                    ui_kit::section(ui, "Show tools");
                    ui.add_space(sp::S);
                    // As many columns as fit, every tile at least 300 points wide.
                    let gap = sp::L;
                    let avail = ui.available_width();
                    let cols = (((avail + gap) / (300.0 + gap)).floor() as usize).clamp(1, 4);
                    let w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();
                    for (n, row) in self.cards.chunks(cols).enumerate() {
                        // Every tile of a row as high as the highest one was last frame.
                        let id = egui::Id::unique("tile-row-height").with((n, cols));
                        let height = ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
                        let mut highest: f32 = 0.0;
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for c in row {
                                ui.allocate_ui_with_layout(vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                    ui.set_width(w);
                                    let (a, h) = tile(ui, c, if c.unfolded() { 0.0 } else { height }, self.batch.as_ref());
                                    // Open notes and versions make only their own tile longer.
                                    if !c.unfolded() {
                                        highest = highest.max(h);
                                    }
                                    if let Some(a) = a {
                                        actions.push((c.def.id.clone(), a));
                                    }
                                });
                            }
                        });
                        if (highest - height).abs() > 0.5 {
                            ui.ctx().data_mut(|d| d.insert_temp(id, highest));
                            ui.ctx().request_repaint();
                        }
                        ui.add_space(gap);
                    }
                    if dev_on {
                        ui.add_space(sp::S);
                        ui_kit::section(ui, "Developer");
                        ui.label(ui_kit::hint("Runs the projects' own scripts in a terminal."));
                        ui.add_space(sp::S);
                        let del = DeleteState { ask: self.delete_ask.as_deref(), busy: self.deleting.as_deref() };
                        dev_section(ui, &dev_apps, &self.repos, &mut self.path_edit, del, &self.dev_message, &mut dev_actions);
                        ui.add_space(sp::M);
                    }
                    ui.add_space(sp::XS);
                    ui.label(ui_kit::hint("Apps are installed from their GitHub releases. A running app is never replaced."));
                });
            });
        });
        match batch_go {
            Some(BatchAction::Start) => self.start_update_all(&ctx),
            Some(BatchAction::Stop) => {
                if let Some(b) = &mut self.batch {
                    b.stop();
                }
            }
            Some(BatchAction::Close) => self.summary.clear(),
            None => {}
        }
        if self_go {
            self.start_self_update(&ctx);
        }
        for a in dev_actions {
            self.dev_action(a, &ctx);
        }
        for (id, a) in actions {
            match a {
                Action::Install => self.start_install(&id, &ctx),
                Action::Open => {
                    let ops = self.ops.clone();
                    if let Some(c) = self.card_mut(&id) {
                        if let Some(inst) = c.installed.clone() {
                            c.message = ops.launch(&c.def, &inst).err().map(|e| (e, true));
                        }
                    }
                }
                Action::Notes => {
                    if let Some(c) = self.card_mut(&id) {
                        c.notes_open = !c.notes_open;
                        c.versions = None;
                    }
                }
                Action::Versions => self.show_versions(&id, &ctx),
                Action::VersionNotes(v) => {
                    if let Some(l) = self.card_mut(&id).and_then(|c| c.versions.as_mut()) {
                        l.notes = (l.notes.as_ref() != Some(&v)).then_some(v);
                    }
                }
                Action::AskVersion(v) => {
                    if let Some(l) = self.card_mut(&id).and_then(|c| c.versions.as_mut()) {
                        l.ask = v;
                    }
                }
                Action::InstallVersion(v) => self.install_version(&id, &v, &ctx),
                Action::Offer => self.hold(&id, None),
                Action::Page(url) => system::open_url(&url),
                Action::AskRemove(on) => {
                    if let Some(c) = self.card_mut(&id) {
                        c.confirm_remove = on;
                        c.versions = None;
                        c.message = None;
                    }
                }
                Action::Remove => self.start_remove(&id, &ctx),
                Action::AskRun(on) => {
                    if let Some(c) = self.card_mut(&id) {
                        c.confirm_run = on;
                        c.versions = None;
                        c.message = None;
                    }
                }
                Action::Run(on) => self.run_background(&id, on, &ctx),
                Action::Autostart(on) => self.switch_autostart(&id, on, &ctx),
            }
        }
        ui_kit::focus_ring(&ctx);
    }

    fn on_exit(&mut self) {
        self.window.write(true);
    }
}

impl Launcher {
    /// The banner: stage lights on the right, title and what is going on on the left, the buttons
    /// top right. Returns whether "Check for updates" was clicked.
    fn hero(&mut self, ui: &mut egui::Ui, rect: Rect, ctx: &egui::Context) -> bool {
        let tex = self.banner.get_or_insert_with(|| {
            ctx.load_texture(
                "stage-banner",
                stage::banner_image(1600, 360),
                egui::TextureOptions::LINEAR,
            )
        });
        // Cover the banner area, keep the right side (the lights) in view.
        let [tw, th] = tex.size().map(|v| v as f32);
        let scale = (rect.width() / tw).max(rect.height() / th);
        let (vw, vh) = (rect.width() / scale / tw, rect.height() / scale / th);
        let uv = Rect::from_min_max(pos2(1.0 - vw, 0.5 - vh / 2.0), pos2(1.0, 0.5 + vh / 2.0));
        let p = ui.painter_at(rect);
        p.image(tex.id(), rect, uv, Color32::WHITE);
        // Darker towards the title, and fading into the window at the bottom.
        let mid = rect.left() + rect.width() * 0.62;
        gradient(
            &p,
            Rect::from_min_max(rect.min, pos2(mid, rect.bottom())),
            [stage::alpha(c::BG0, 0.92), stage::alpha(c::BG0, 0.0)],
            true,
        );
        gradient(
            &p,
            Rect::from_min_max(pos2(rect.left(), rect.bottom() - 46.0), rect.max),
            [stage::alpha(c::BG0, 0.0), c::BG0],
            false,
        );

        let mut refresh = false;
        let inner = rect.shrink2(vec2(28.0, 20.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    refresh = ui
                        .add(ui_kit::secondary("Check for updates"))
                        .on_hover_text("Look for new versions of every app")
                        .clicked();
                    if dev::available()
                        && ui
                            .add(ui_kit::secondary("Developer").selected(self.settings.dev_mode))
                            .on_hover_text("Release apps and install them from source")
                            .clicked()
                    {
                        self.settings.dev_mode = !self.settings.dev_mode;
                        self.settings.save();
                    }
                });
            });
            // Title and the board at the bottom of the banner.
            ui.add_space((ui.available_height() - 80.0).max(0.0));
            ui.horizontal(|ui| {
                if let Some(t) = texture_logo(ctx) {
                    ui.add(egui::Image::new(&t).fit_to_exact_size(Vec2::splat(40.0)));
                }
                ui.add_space(sp::XS);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new("Showtime Suite")
                            .size(ts::HEADING)
                            .color(c::TEXT_STRONG),
                    );
                    ui_kit::line(
                        ui,
                        ui_kit::meta(format!(
                            "Installs, updates and starts the show tools · Version {}",
                            env!("CARGO_PKG_VERSION")
                        )),
                    );
                });
            });
            ui.add_space(sp::S);
            // What is going on, like the board at front of house.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = sp::L;
                let installed = self.cards.iter().filter(|c| c.installed.is_some()).count();
                let running = self.cards.iter().filter(|c| c.running).count();
                let updates = self.cards.iter().filter(|c| has_update(c)).count();
                ui.label(ui_kit::meta(format!("{} tools", self.cards.len())));
                ui_kit::status(
                    ui,
                    if installed > 0 {
                        Status::Ok
                    } else {
                        Status::Off
                    },
                    &format!("{installed} installed"),
                    ts::META,
                );
                if running > 0 {
                    ui_kit::status(ui, Status::Active, &format!("{running} running"), ts::META);
                }
                if updates > 0 {
                    ui_kit::status(
                        ui,
                        Status::Warn,
                        &format!(
                            "{updates} update{} ready",
                            if updates == 1 { "" } else { "s" }
                        ),
                        ts::META,
                    );
                }
            });
        });
        refresh
    }
}

/// A two-colour gradient over `rect`, left to right (`across`) or top to bottom.
fn gradient(p: &egui::Painter, rect: Rect, [a, b]: [Color32; 2], across: bool) {
    let mut m = egui::Mesh::default();
    let (tl, tr, br, bl) = if across { (a, b, b, a) } else { (a, a, b, b) };
    for (pos, c) in [
        (rect.left_top(), tl),
        (rect.right_top(), tr),
        (rect.right_bottom(), br),
        (rect.left_bottom(), bl),
    ] {
        m.colored_vertex(pos, c);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// What the bar of "Update all" asks for.
enum BatchAction {
    Start,
    Stop,
    Close,
}

/// "Update all": the offer (two updates or more), the run with a way to stop it, and the summary.
fn batch_bar(
    ui: &mut egui::Ui,
    batch: Option<&Batch>,
    summary: &[Line],
    updates: &[Item],
    busy: bool,
    self_job: Option<Job>,
) -> Option<BatchAction> {
    let mut action = None;
    let button = |t| ui_kit::secondary(t).min_size(vec2(0.0, ui_kit::BUTTON_H));
    if let Some(b) = batch {
        let name = b.current().map_or("", |i| i.def.name.as_str());
        ui_kit::banner(c::ACTIVE).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui_kit::status(
                    ui,
                    Status::Active,
                    &format!("Updating {name} ({})", b.place()),
                    ts::BODY,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if b.stopping() {
                        ui_kit::line(ui, ui_kit::meta("Stops after this one"));
                    } else if b.lines.len() + 1 < b.total()
                        && ui
                            .add(button("Stop"))
                            .on_hover_text("Finishes this update, then starts no more")
                            .clicked()
                    {
                        action = Some(BatchAction::Stop);
                    }
                });
            });
            match self_job {
                Some(Job::Download(d, t)) => {
                    let f = if t > 0 { d as f32 / t as f32 } else { 0.0 };
                    ui.add(egui::ProgressBar::new(f));
                }
                Some(_) => {
                    ui.label("Installing, then Showtime Suite starts again.");
                }
                None => {}
            }
        });
        ui.add_space(sp::M);
        return action;
    }
    if !summary.is_empty() {
        let good = summary.iter().all(|l| l.outcome == Outcome::Updated);
        let (status, color) = if good {
            (Status::Ok, c::OK)
        } else {
            (Status::Warn, c::WARN)
        };
        ui_kit::banner(color).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui_kit::status(ui, status, &batch::title(summary), ts::BODY);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(button("Close")).clicked() {
                        action = Some(BatchAction::Close);
                    }
                });
            });
            for l in summary {
                let color = match l.outcome {
                    Outcome::Updated => c::TEXT2,
                    Outcome::Failed(_) => c::ERROR,
                    _ => c::WARN,
                };
                ui.add(
                    egui::Label::new(RichText::new(l.text()).size(ts::META).color(color)).wrap(),
                );
            }
        });
        ui.add_space(sp::M);
    }
    if updates.len() >= 2 {
        ui_kit::banner(c::WARN).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui_kit::status(
                    ui,
                    Status::Warn,
                    &format!("{} updates", updates.len()),
                    ts::BODY,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b =
                        ui_kit::primary("Update all", BRAND).min_size(vec2(0.0, ui_kit::BUTTON_H));
                    if ui
                        .add_enabled(!busy, b)
                        .on_hover_text("One after another. A running app is skipped.")
                        .clicked()
                    {
                        action = Some(BatchAction::Start);
                    }
                });
            });
            let names: Vec<String> = updates
                .iter()
                .map(|i| format!("{} {}", i.def.name, i.release.version))
                .collect();
            ui.add(egui::Label::new(ui_kit::meta(names.join(" · "))).wrap());
        });
        ui.add_space(sp::M);
    }
    action
}

/// "Showtime Suite x is available" with its button or progress. Returns whether to update now.
fn self_update_bar(ui: &mut egui::Ui, r: &Release, job: Option<Job>, error: Option<&str>) -> bool {
    let mut go = false;
    ui_kit::banner(c::WARN).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui_kit::status(
                ui,
                Status::Warn,
                &format!("Showtime Suite {} is available", r.version),
                ts::BODY,
            );
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match job {
                    Some(Job::Download(d, t)) => {
                        ui.add(
                            egui::ProgressBar::new(if t > 0 { d as f32 / t as f32 } else { 0.0 })
                                .desired_width(180.0),
                        );
                    }
                    Some(Job::Install | Job::Remove | Job::Stop) => {
                        ui.label("Installing…");
                        ui.spinner();
                    }
                    None => {
                        go = ui
                            .add(
                                ui_kit::primary("Update and restart", BRAND)
                                    .min_size(vec2(0.0, ui_kit::BUTTON_H)),
                            )
                            .clicked();
                    }
                },
            );
        });
        if let Some(e) = error {
            ui.label(RichText::new(e).color(c::ERROR));
        }
    });
    go
}

/// The main button of a tile, in the app's colour.
fn primary_button(text: &str, accent: Color32) -> egui::Button<'_> {
    ui_kit::primary(
        text,
        Brand {
            color: accent,
            on: c::INK,
        },
    )
    .min_size(vec2(104.0, ui_kit::BUTTON_H))
}

/// How a running app is ended.
fn quit_word(def: &AppDef) -> &'static str {
    if def.background.is_some() {
        "Stop"
    } else {
        "Quit"
    }
}

/// What the main button says: a program without a window has nothing to open.
fn open_word(c: &Card) -> &'static str {
    match (&c.def.background, c.running) {
        (None, _) => "Open",
        (Some(_), false) => "Start…",
        (Some(_), true) => "Stop…",
    }
}

fn open_action(c: &Card) -> Action {
    match c.def.background {
        None => Action::Open,
        Some(_) => Action::AskRun(Some(!c.running)),
    }
}

/// What is asked before a program without a window starts or stops.
fn run_question(c: &Card, on: bool) -> String {
    let name = &c.def.name;
    if on {
        let hint = c.def.background.as_ref().map_or("", |b| b.hint.as_str());
        let t = format!(
            "{name} has no window: it covers a whole display until you stop it here. {hint}"
        );
        return t.trim_end().to_string();
    }
    let again = if c.autostart == Some(true) {
        " It starts again at the next login."
    } else {
        ""
    };
    format!("Stop {name}? Its picture goes away and the display shows the desktop.{again}")
}

/// Why an app can't be replaced or removed right now.
fn blocked(c: &Card) -> String {
    if c.running {
        format!(
            "{} {} first - it is running.",
            quit_word(&c.def),
            c.def.name
        )
    } else {
        "Wait until \"Update all\" is through.".into()
    }
}

/// The newest release, when the installed version is older.
fn newer(c: &Card) -> Option<&Release> {
    match (
        c.installed.as_ref().and_then(|i| i.version.as_deref()),
        &c.latest,
    ) {
        (Some(v), Some(Ok(Some(r)))) => github::is_newer(&r.version, v).then_some(r),
        _ => None,
    }
}

/// The newer version the user does not want for now. One that is newer still is offered.
fn held_back(c: &Card) -> Option<&str> {
    let (r, held) = (newer(c)?, c.held.as_ref()?);
    (!github::is_newer(&r.version, held)).then_some(r.version.as_str())
}

fn has_update(c: &Card) -> bool {
    newer(c).is_some() && held_back(c).is_none()
}

fn texture_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("showtime-suite-logo");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let t = texture(ctx, "showtime-suite", include_bytes!("../assets/icon.png"))?;
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    Some(t)
}

/// One app as a tile: icon and name with its state, what it does, the version line and what can be
/// done. Flat, with the app's colour as a line on the left. Returns what the user asked for.
fn tile(
    ui: &mut egui::Ui,
    card: &Card,
    row_height: f32,
    batch: Option<&Batch>,
) -> (Option<Action>, f32) {
    use ui_kit::c as k;
    let accent = catalog::parse_color(&card.def.color)
        .map(|[r, g, b]| Color32::from_rgb(r, g, b))
        .unwrap_or(k::OK);
    let supported = system::supported(&card.def);
    let release = match &card.latest {
        Some(Ok(Some(r))) => Some(r),
        _ => None,
    };
    let asset = release.and_then(|r| system::pick_asset(&card.def, r));
    let installed_version = card.installed.as_ref().and_then(|i| i.version.clone());
    let update = has_update(card);
    let waits = batch.is_some_and(|b| b.waits(&card.def.id));
    // A question takes the place of the buttons.
    let asks = card.confirm_remove || card.confirm_run.is_some();
    let mut action = None;
    let inner = ui_kit::card().inner_margin(Margin { left: 19, right: 16, top: 16, bottom: 12 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // `row_height` is the outer height; the frame adds its margins and line.
        ui.set_min_height((row_height - 30.0).max(180.0));
        ui.horizontal(|ui| {
            match &card.icon {
                Some(t) => {
                    ui.add(egui::Image::new(t).fit_to_exact_size(Vec2::splat(44.0)));
                }
                None => {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(44.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(ui_kit::r::M), accent);
                }
            }
            ui.add_space(sp::XS);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui_kit::line(ui, RichText::new(&card.def.name).size(ts::TITLE).color(k::TEXT_STRONG));
                let (st, word) = if card.running {
                    (Status::Active, "Running")
                } else {
                    match (&card.installed, update) {
                        (Some(_), true) => (Status::Warn, "Update ready"),
                        (Some(_), false) => (Status::Ok, "Installed"),
                        (None, _) => (Status::Off, "Not installed"),
                    }
                };
                ui_kit::status(ui, st, word, ts::META);
            });
        });
        ui.add_space(sp::S);
        // The tagline gets the same room on every tile, so the buttons line up.
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 52.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_height(52.0);
            if !card.def.tagline.is_empty() {
                ui.add(egui::Label::new(RichText::new(&card.def.tagline).color(k::TEXT2)).wrap());
            }
        });
        let (status, color) = if waits {
            ("Waiting for its update".to_string(), MUTED)
        } else {
            status_line(card, supported, release, update, &installed_version)
        };
        ui_kit::line(ui, RichText::new(status).size(ts::META).color(color));
        ui.add_space(sp::S);
        ui.horizontal(|ui| match card.job {
            Some(Job::Download(d, t)) => {
                let f = if t > 0 { d as f32 / t as f32 } else { 0.0 };
                ui.add(
                    egui::ProgressBar::new(f)
                        .desired_width(ui.available_width())
                        .fill(accent)
                        .text(RichText::new(format!("{} / {}", fmt_mb(d), fmt_mb(t))).color(k::INK)),
                );
            }
            Some(Job::Install) => {
                ui.spinner();
                ui.label("Installing…");
            }
            Some(Job::Remove) => {
                ui.spinner();
                ui.label("Removing…");
            }
            Some(Job::Stop) => {
                ui.spinner();
                ui.label("Stopping…");
            }
            None if card.confirm_run.is_some() => {
                let on = card.confirm_run == Some(true);
                let b = if on { primary_button("Start", accent) } else { ui_kit::danger("Stop").min_size(vec2(96.0, ui_kit::BUTTON_H)) };
                if ui.add(b).clicked() {
                    action = Some(Action::Run(on));
                }
                if ui.add(ui_kit::secondary("Cancel").min_size(vec2(0.0, ui_kit::BUTTON_H))).clicked() {
                    action = Some(Action::AskRun(None));
                }
            }
            None if card.confirm_remove => {
                if ui.add(ui_kit::danger("Remove").min_size(vec2(96.0, ui_kit::BUTTON_H))).clicked() {
                    action = Some(Action::Remove);
                }
                if ui.add(ui_kit::secondary("Cancel").min_size(vec2(0.0, ui_kit::BUTTON_H))).clicked() {
                    action = Some(Action::AskRemove(false));
                }
            }
            None => {
                if card.installed.is_some() {
                    if update && asset.is_some() {
                        let b = ui
                            .add_enabled(!card.running && batch.is_none(), primary_button(&format!("Update to {}", release.map_or("", |r| r.version.as_str())), accent))
                            .on_disabled_hover_text(blocked(card));
                        if b.clicked() {
                            action = Some(Action::Install);
                        }
                        if ui.add(ui_kit::secondary(open_word(card)).min_size(vec2(0.0, ui_kit::BUTTON_H))).clicked() {
                            action = Some(open_action(card));
                        }
                    } else if ui.add(primary_button(open_word(card), accent)).clicked() {
                        action = Some(open_action(card));
                    }
                } else if supported && asset.is_some() && ui.add_enabled(batch.is_none(), primary_button("Install", accent)).on_disabled_hover_text(blocked(card)).clicked() {
                    action = Some(Action::Install);
                }
            }
        });
        if let Some(was) = card.autostart.filter(|_| card.installed.is_some() && card.job.is_none() && !asks) {
            let mut on = was;
            ui.add_space(sp::XS);
            let b = egui::Checkbox::new(&mut on, RichText::new("Start with this computer").size(ts::META).color(k::TEXT2));
            if ui.add(b).on_hover_text("From the next login on").changed() {
                action = Some(Action::Autostart(on));
            }
        }
        if let Some(v) = held_back(card).filter(|_| card.job.is_none() && !asks) {
            ui.add_space(sp::XS);
            if ui
                .add(ui_kit::ghost(&format!("Offer {v} again")))
                .on_hover_text("You went back to an older version, so this one is held back")
                .clicked()
            {
                action = Some(Action::Offer);
            }
        }
        if card.job.is_none() && !asks {
            ui.add_space(sp::XS);
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding = vec2(0.0, 2.0);
                ui.spacing_mut().item_spacing.x = sp::L;
                if release.is_some_and(|r| !r.notes.is_empty()) {
                    let b = egui::Button::new(RichText::new("What's new").size(ts::META).color(if card.notes_open { k::TEXT_STRONG } else { k::TEXT2 })).frame(false);
                    if ui.add(b).clicked() {
                        action = Some(Action::Notes);
                    }
                }
                if supported && asset.is_some() {
                    let color = if card.versions.is_some() { k::TEXT_STRONG } else { k::TEXT2 };
                    let b = egui::Button::new(RichText::new("Earlier versions…").size(ts::META).color(color)).frame(false);
                    if ui.add(b).clicked() {
                        action = Some(Action::Versions);
                    }
                }
                if let Some(inst) = &card.installed {
                    let removable = system::removable(&card.def, inst);
                    let b = ui
                        .add_enabled(removable && !card.running && batch.is_none(), ui_kit::ghost("Remove…"))
                        .on_hover_text("Uninstall it from this computer")
                        .on_disabled_hover_text(if removable {
                            blocked(card)
                        } else {
                            format!("Installed by the system ({}) - remove it with the package manager.", inst.path.display())
                        });
                    if b.clicked() {
                        action = Some(Action::AskRemove(true));
                    }
                }
            });
        }
        if card.confirm_remove && card.job.is_none() {
            ui.add_space(sp::XS);
            ui.add(
                egui::Label::new(
                    RichText::new(format!("Remove {} from this computer? Its settings and your files (shows, presentations) stay.", card.def.name))
                        .color(k::WARN),
                )
                .wrap(),
            );
        }
        if let Some(on) = card.confirm_run.filter(|_| card.job.is_none()) {
            ui.add_space(sp::XS);
            ui.add(egui::Label::new(RichText::new(run_question(card, on)).color(k::WARN)).wrap());
        }
        if let Some((m, err)) = &card.message {
            ui.add_space(sp::XS);
            ui.add(egui::Label::new(RichText::new(m).color(if *err { k::ERROR } else { k::OK })).wrap());
        }
        if let Some(v) = card.versions.as_ref().filter(|_| card.job.is_none()) {
            ui.add_space(sp::S);
            ui_kit::separator(ui);
            if let Some(a) = versions_panel(ui, card, v, accent, batch.is_some()) {
                action = Some(a);
            }
        }
        if card.notes_open {
            if let Some(r) = release {
                ui.add_space(sp::S);
                ui_kit::separator(ui);
                ui.label(ui_kit::strong(format!("Version {}", r.version)));
                ui.add(egui::Label::new(RichText::new(&r.notes).color(k::TEXT2)).wrap());
                if !r.page.is_empty() && ui.link("Release page").clicked() {
                    action = Some(Action::Page(r.page.clone()));
                }
            }
        }
    });
    // The app's colour: a line along the left edge.
    let r = inner.response.rect;
    ui_kit::row_edge(
        ui.painter(),
        Rect::from_min_max(r.min + vec2(1.0, 1.0), pos2(r.right(), r.bottom() - 1.0)),
        accent,
    );
    (action, r.height())
}

/// The list of versions in a tile, or the question before one is installed.
fn versions_panel(
    ui: &mut egui::Ui,
    card: &Card,
    v: &Versions,
    accent: Color32,
    batch: bool,
) -> Option<Action> {
    let mut action = None;
    let list = match &v.list {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Asking GitHub…");
            });
            return None;
        }
        Some(Err(e)) => {
            ui.add(egui::Label::new(RichText::new(e).color(c::ERROR)).wrap());
            return None;
        }
        Some(Ok(l)) => l,
    };
    let name = &card.def.name;
    let have = card.installed.as_ref().and_then(|i| i.version.as_deref());
    let free = !card.running && !batch;
    if let Some(want) = &v.ask {
        let mut text = match have {
            Some(h) if github::is_newer(h, want) => format!(
                "Go back from {name} {h} to {want}? Files saved with the newer version may not open in the older one."
            ),
            Some(h) => format!("Install {name} {want} over {h}?"),
            None => format!(
                "Install {name} {want}? Files saved with a newer version may not open in it."
            ),
        };
        if let Some(n) = list.first().filter(|r| github::is_newer(&r.version, want)) {
            text.push_str(&format!(
                " {} is then held back here until you want it or a newer one appears. {name} itself may still offer it.",
                n.version
            ));
        }
        ui.add(egui::Label::new(RichText::new(text).color(c::WARN)).wrap());
        ui.add_space(sp::XS);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(free, primary_button(&format!("Install {want}"), accent))
                .on_disabled_hover_text(blocked(card))
                .clicked()
            {
                action = Some(Action::InstallVersion(want.clone()));
            }
            if ui
                .add(ui_kit::secondary("Cancel").min_size(vec2(0.0, ui_kit::BUTTON_H)))
                .clicked()
            {
                action = Some(Action::AskVersion(None));
            }
        });
        return action;
    }
    if list.len() < 2 {
        ui.add(egui::Label::new(ui_kit::hint("There is no other version for this system.")).wrap());
    }
    egui::ScrollArea::vertical()
        .id_salt(("versions", &card.def.id))
        .max_height(260.0)
        .min_scrolled_height(260.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for r in list {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.horizontal(|ui| {
                            ui.label(ui_kit::strong(&r.version));
                            ui.label(ui_kit::meta(github::nice_date(&r.date)));
                        });
                        if !r.notes.is_empty() {
                            let open = v.notes.as_ref() == Some(&r.version);
                            let b = ui_kit::ghost(if open { "Hide notes" } else { "What's new" });
                            ui.spacing_mut().button_padding = vec2(0.0, 2.0);
                            if ui.add(b).clicked() {
                                action = Some(Action::VersionNotes(r.version.clone()));
                            }
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Room for the scroll bar.
                        ui.add_space(sp::M);
                        if have == Some(r.version.as_str()) {
                            ui_kit::line(ui, ui_kit::meta("Installed"));
                        } else if ui
                            .add_enabled(free, ui_kit::secondary("Install"))
                            .on_hover_text(format!("Install {name} {}", r.version))
                            .on_disabled_hover_text(blocked(card))
                            .clicked()
                        {
                            action = Some(Action::AskVersion(Some(r.version.clone())));
                        }
                    });
                });
                if v.notes.as_ref() == Some(&r.version) {
                    ui.add(egui::Label::new(RichText::new(&r.notes).color(c::TEXT2)).wrap());
                }
                ui.add_space(sp::XS);
            }
        });
    action
}

fn status_line(
    c: &Card,
    supported: bool,
    release: Option<&Release>,
    update: bool,
    installed_version: &Option<String>,
) -> (String, Color32) {
    let latest = match &c.latest {
        None => "checking…".to_string(),
        Some(Ok(Some(r))) => format!("latest {}", r.version),
        Some(Ok(None)) => "no release published yet".to_string(),
        Some(Err(e)) => format!("can't check: {e}"),
    };
    let asset_missing = release.is_some()
        && release
            .and_then(|r| system::pick_asset(&c.def, r))
            .is_none();
    match (&c.installed, supported) {
        _ if !c.detected => ("looking…".into(), MUTED),
        (Some(_), _) if update => (
            format!(
                "Installed {} · update to {} available",
                installed_version.as_deref().unwrap_or("?"),
                release.map_or("", |r| r.version.as_str())
            ),
            WARN,
        ),
        (Some(_), _) => (
            match (installed_version, release) {
                (Some(v), Some(_)) => match held_back(c) {
                    Some(new) => format!("Installed {v} · {new} held back"),
                    None => format!("Installed {v} · up to date"),
                },
                (Some(v), None) => format!("Installed {v} · {latest}"),
                (None, _) => format!("Installed · {latest}"),
            },
            OK,
        ),
        (None, false) => (format!("Not available for {} yet", os_name()), MUTED),
        (None, true) if asset_missing => (
            format!("{latest} · no download for {} in this release", os_name()),
            MUTED,
        ),
        (None, true) => (format!("Not installed · {latest}"), MUTED),
    }
}

/// The developer section: per app its source folder and git state, with
/// Release / Install (or Clone), and both for all apps at once.
/// Deleting a checkout: which app is asked about / being deleted.
#[derive(Clone, Copy)]
struct DeleteState<'a> {
    ask: Option<&'a str>,
    busy: Option<&'a str>,
}

fn dev_section(
    ui: &mut egui::Ui,
    apps: &[AppDef],
    repos: &HashMap<String, RepoEntry>,
    path_edit: &mut Option<(String, String)>,
    del: DeleteState,
    message: &Option<(String, bool)>,
    out: &mut Vec<DevAction>,
) {
    ui_kit::card()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, a) in apps.iter().enumerate() {
                let (dir, state, problem) = repos.get(&a.id).cloned().unwrap_or((None, None, None));
                let accent = catalog::parse_color(&a.color)
                    .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                    .unwrap_or(OK);
                if i > 0 {
                    ui.add_space(4.0);
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(3.0, 34.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::ZERO, accent);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let d = a.dev.as_ref();
                        if del.busy == Some(a.id.as_str()) {
                            ui.label(RichText::new("Deleting…").color(MUTED));
                            ui.spinner();
                        } else if del.ask == Some(a.id.as_str()) {
                            if ui.button("Cancel").clicked() {
                                out.push(DevAction::DeleteCancel);
                            }
                            if ui
                                .add(ui_kit::danger("Delete"))
                                .clicked()
                            {
                                out.push(DevAction::DeleteConfirm(a.id.clone()));
                            }
                        } else if dir.is_some() && state.is_some() {
                            if dev::install_command(a).is_some()
                                && ui
                                    .button("Install")
                                    .on_hover_text("Get the latest source, build it and install it on this computer")
                                    .clicked()
                            {
                                out.push(DevAction::Install(a.id.clone()));
                            }
                            if d.and_then(|d| d.release.as_ref()).is_some()
                                && ui
                                    .add(ui_kit::primary("Release", Brand { color: accent, on: c::INK }))
                                    .on_hover_text("Build a new version and upload it (release.sh)")
                                    .clicked()
                            {
                                out.push(DevAction::Release(a.id.clone()));
                            }
                            if ui
                                .add(ui_kit::ghost("Delete…"))
                                .on_hover_text("Delete this source folder (with its build files) from this computer")
                                .clicked()
                            {
                                out.push(DevAction::Delete(a.id.clone()));
                            }
                        } else if d.is_some()
                            && dir.is_none()
                            && ui.button("Clone").on_hover_text("Get the source from GitHub").clicked()
                        {
                            out.push(DevAction::Clone(a.id.clone()));
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.label(RichText::new(&a.name).strong());
                            match path_edit.as_mut().filter(|(id, _)| id == &a.id) {
                                Some((_, text)) => {
                                    ui.horizontal(|ui| {
                                        let r = ui.add(
                                            egui::TextEdit::singleline(text)
                                                .hint_text("~/dev/…  (empty = search automatically)")
                                                .desired_width((ui.available_width() - 120.0).max(120.0)),
                                        );
                                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        if ui.small_button("OK").clicked() || enter {
                                            out.push(DevAction::SetPath(a.id.clone(), text.clone()));
                                        } else if ui.small_button("Cancel").clicked() {
                                            out.push(DevAction::CancelPath);
                                        }
                                    });
                                }
                                None if del.ask == Some(a.id.as_str()) => {
                                    let place = dir.as_deref().map(short_path).unwrap_or_default();
                                    let (text, color) = match state.as_ref().and_then(RepoState::would_lose) {
                                        Some(lost) => (format!("Delete {place}? Lost for good: {lost}."), ERROR),
                                        None => (
                                            format!("Delete {place}? Everything in it is on GitHub; Clone gets it back."),
                                            WARN,
                                        ),
                                    };
                                    ui.add(egui::Label::new(RichText::new(text).size(ts::META).color(color)).wrap());
                                }
                                None => {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(ui_kit::ghost("Folder…"))
                                            .on_hover_text("Use another source folder")
                                            .clicked()
                                        {
                                            out.push(DevAction::EditPath(a.id.clone()));
                                        }
                                        let (text, color) = match (&dir, &state) {
                                            (Some(d), Some(s)) => {
                                                let mut t = format!("{} · {}", short_path(d), s.branch);
                                                if s.changes > 0 {
                                                    t.push_str(&format!(" · {} changed file(s)", s.changes));
                                                }
                                                if s.behind > 0 {
                                                    t.push_str(&format!(" · {} new commit(s) on GitHub", s.behind));
                                                }
                                                (t, if s.changes > 0 { WARN } else { MUTED })
                                            }
                                            (Some(d), None) => (
                                                format!(
                                                    "{} · git: {}",
                                                    short_path(d),
                                                    problem.as_deref().unwrap_or("not a usable checkout")
                                                ),
                                                ERROR,
                                            ),
                                            (None, _) => ("source not on this computer".into(), MUTED),
                                        };
                                        let label = ui.add(egui::Label::new(RichText::new(&text).size(ts::META).color(color)).truncate());
                                        if dir.is_some() && state.is_none() {
                                            label.on_hover_text(format!(
                                                "{text}\n\nRun git in that folder in a terminal to see more. A folder that belongs to another user: sudo chown -R \"$USER\": <folder>"
                                            ));
                                        }
                                    });
                                }
                            }
                        });
                    });
                });
            }
            ui.add_space(4.0);
            ui.separator();
            ui.horizontal(|ui| {
                let any = apps
                    .iter()
                    .any(|a| repos.get(&a.id).is_some_and(|(d, s, _)| d.is_some() && s.is_some()));
                if ui
                    .add_enabled(any, egui::Button::new("Release all"))
                    .on_hover_text("One terminal that releases every app in turn (Showtime Suite last)")
                    .clicked()
                {
                    out.push(DevAction::ReleaseAll);
                }
                if ui
                    .add_enabled(any, egui::Button::new("Install all"))
                    .on_hover_text("One terminal that builds and installs every app from source (Showtime Suite last)")
                    .clicked()
                {
                    out.push(DevAction::InstallAll);
                }
                if let Some((m, err)) = message {
                    ui.label(RichText::new(m).size(ts::META).color(if *err { ERROR } else { OK }));
                }
            });
        });
}

/// A folder with the home folder shown as `~`.
fn short_path(p: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(PathBuf::from)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}
