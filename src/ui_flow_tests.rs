//! Whole runs through the window with a made-up GitHub and made-up installed apps:
//! clicks go in, and what would have been done to the computer comes out.

use super::*;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// A computer and a GitHub that exist only here.
#[derive(Default)]
struct World {
    /// Repository -> GitHub's answer.
    releases: HashMap<String, Vec<Value>>,
    /// App id -> installed version.
    installed: HashMap<String, String>,
    running: Vec<String>,
    autostart: bool,
    /// Starts while its download runs.
    starts_late: Option<String>,
    /// Its download fails.
    broken: Option<String>,
    /// The download of this app waits until it is taken out.
    held_up: Option<String>,
    /// Its installer ends without an error but changes nothing.
    stubborn: Option<String>,
    log: Vec<String>,
}

#[derive(Default)]
struct Fake(Mutex<World>);

impl Fake {
    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The app a made-up download belongs to ("<id>/<version>").
fn of_url(url: &str) -> String {
    url.split('/').next().unwrap_or_default().to_string()
}

impl Ops for Fake {
    fn releases(&self, repo: &str, count: u32) -> Result<Vec<Release>, String> {
        let list = self.world().releases.get(repo).cloned().unwrap_or_default();
        let list = list.into_iter().take(count as usize).collect();
        Ok(github::published(&Value::Array(list)))
    }

    fn look(&self, app: &AppDef) -> Found {
        let w = self.world();
        Found {
            installed: w.installed.get(&app.id).map(|v| Installed {
                version: Some(v.clone()),
                path: PathBuf::from("/nowhere").join(&app.id),
            }),
            running: w.running.contains(&app.id),
            autostart: app.background.as_ref().map(|_| w.autostart),
        }
    }

    fn download(&self, a: &github::Asset, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, String> {
        let id = of_url(&a.url);
        progress(a.size / 2, a.size);
        while self.world().held_up.as_ref() == Some(&id) {
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut w = self.world();
        w.log.push(format!("download {}", a.url));
        if w.starts_late.as_ref() == Some(&id) {
            w.running.push(id.clone());
        }
        if w.broken.as_ref() == Some(&id) {
            return Err("The download is damaged (checksum mismatch). Try again.".into());
        }
        Ok(PathBuf::from("/nowhere").join(&a.name))
    }

    fn install(&self, app: &AppDef, _file: &Path, version: &str) -> Result<(), String> {
        let mut w = self.world();
        assert!(!w.running.contains(&app.id), "a running app is replaced");
        w.log.push(format!("install {} {version}", app.id));
        if w.stubborn.as_ref() != Some(&app.id) {
            w.installed.insert(app.id.clone(), version.into());
        }
        Ok(())
    }

    fn install_self(&self, _me: &AppDef, _file: &Path, version: &str) -> Result<(), String> {
        self.world().log.push(format!("install self {version}"));
        Ok(())
    }

    fn uninstall(&self, app: &AppDef, _inst: &Installed) -> Result<(), String> {
        let mut w = self.world();
        w.log.push(format!("uninstall {}", app.id));
        w.installed.remove(&app.id);
        Ok(())
    }

    fn launch(&self, app: &AppDef, _inst: &Installed) -> Result<(), String> {
        let mut w = self.world();
        w.log.push(format!("launch {}", app.id));
        w.running.push(app.id.clone());
        Ok(())
    }

    fn stop(&self, app: &AppDef, _inst: &Installed) -> Result<(), String> {
        let mut w = self.world();
        w.log.push(format!("stop {}", app.id));
        w.running.retain(|r| r != &app.id);
        Ok(())
    }

    fn set_autostart(&self, app: &AppDef, _inst: &Installed, on: bool) -> Result<(), String> {
        let mut w = self.world();
        w.log.push(format!("autostart {} {on}", app.id));
        w.autostart = on;
        Ok(())
    }

    fn quit(&self) {
        self.world().log.push("quit".into());
    }
}

/// A release as GitHub lists it, with a file for the system the test runs on.
fn listed(def: &AppDef, version: &str) -> Value {
    let name = super::ui_tests::file_name(def, version);
    json!({
        "tag_name": format!("v{version}"),
        "published_at": "2026-12-27T18:00:00Z",
        "body": format!("- New in {version}."),
        "assets": [{"name": name, "size": 40_000_000,
                    "browser_download_url": format!("{}/{version}", def.id)}],
    })
}

type Window = Harness<'static, Launcher>;

/// The window on a computer with `apps` (id, installed, newest).
fn window(world: World, apps: &[(&str, &str, &str)], size: [f32; 2]) -> (Window, Arc<Fake>) {
    window_with(Catalog::built_in(), Settings::default(), world, apps, size)
}

fn window_with(
    catalog: Catalog,
    settings: Settings,
    mut world: World,
    apps: &[(&str, &str, &str)],
    size: [f32; 2],
) -> (Window, Arc<Fake>) {
    for (id, have, new) in apps {
        if let Some(def) = catalog.apps.iter().find(|a| a.id == *id) {
            world.installed.insert(def.id.clone(), (*have).into());
            world
                .releases
                .entry(def.releases.clone())
                .or_insert_with(|| vec![listed(def, new), listed(def, have)]);
        }
    }
    let fake = Arc::new(Fake(Mutex::new(world)));
    let ops = fake.clone();
    super::ui_tests::take_turn();
    let mut h = Harness::builder()
        .with_size(vec2(size[0], size[1]))
        .wgpu()
        .build_eframe(move |cc| {
            let mut l = Launcher::offline(&cc.egui_ctx, settings, catalog);
            l.ops = ops;
            l.refresh(&cc.egui_ctx);
            l
        });
    until(&mut h, "everything is looked up", |l| {
        l.cards.iter().all(|c| c.detected && c.latest.is_some())
    });
    (h, fake)
}

/// Draw frames until `done` (the workers answer from their threads).
fn until(h: &mut Window, what: &str, done: impl Fn(&Launcher) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(3));
        h.run_steps(1);
    }
    h.run_steps(3);
}

fn click(h: &mut Window, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn installs(f: &Fake) -> Vec<String> {
    let w = f.world();
    let of = |l: &&String| !l.starts_with("download");
    w.log.iter().filter(of).cloned().collect()
}

fn temp_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("suite-{name}-{}.json", std::process::id()))
}

const WIDE: [f32; 2] = [1040.0, 900.0];

#[test]
fn one_update_is_not_offered_as_all() {
    let (h, _) = window(World::default(), &[("lantern", "1.0.0", "1.1.0")], WIDE);
    assert!(h.query_by_label("Update all").is_none());
    let (h, _) = window(
        World::default(),
        &[("lantern", "1.0.0", "1.1.0"), ("pulse", "1.0.0", "1.0.0")],
        WIDE,
    );
    assert!(h.query_by_label("Update all").is_none());
}

#[test]
fn update_all_skips_a_running_app_and_goes_on_after_a_failure() {
    let world = World {
        running: vec!["beamweave".into()],
        broken: Some("lantern".into()),
        starts_late: Some("maestro".into()),
        held_up: Some("lantern".into()),
        ..World::default()
    };
    let (mut h, fake) = window(
        world,
        &[
            ("showmaster", "1.0.0", "1.1.0"),
            ("beamweave", "2.0.0", "2.1.0"),
            ("lantern", "1.0.0", "1.2.0"),
            ("maestro", "1.0.0", "1.3.0"),
            ("pulse", "1.0.0", "1.4.0"),
        ],
        WIDE,
    );
    super::ui_tests::shot(&mut h, "all-1-offer");
    click(&mut h, "Update all");
    until(&mut h, "Lantern's turn", |l| {
        l.batch.as_ref().is_some_and(|b| b.lines.len() == 2)
    });
    h.get_by_label("Updating Lantern (3 of 5)");
    assert_eq!(h.get_all_by_label("Waiting for its update").count(), 2);
    super::ui_tests::shot(&mut h, "all-2-run");
    fake.world().held_up = None;
    until(&mut h, "the end", |l| l.batch.is_none());
    assert_eq!(
        installs(&fake),
        ["install showmaster 1.1.0", "install pulse 1.4.0"]
    );
    h.get_by_label("Update all: 2 updated, 2 skipped, 1 failed");
    h.get_by_label("Beamweave: not updated, it is running");
    h.get_by_label("Maestro: not updated, it is running");
    // It was not even downloaded.
    assert!(!fake.world().log.iter().any(|l| l.contains("beamweave")));
    super::ui_tests::shot(&mut h, "all-3-summary");
    click(&mut h, "Close");
    assert!(h.state().summary.is_empty());
}

#[test]
fn update_all_stops_between_two_apps() {
    let world = World {
        held_up: Some("showmaster".into()),
        ..World::default()
    };
    let (mut h, fake) = window(
        world,
        &[
            ("showmaster", "1.0.0", "1.1.0"),
            ("pulse", "1.0.0", "1.4.0"),
        ],
        [520.0, 700.0],
    );
    click(&mut h, "Update all");
    click(&mut h, "Stop");
    h.get_by_label("Stops after this one");
    super::ui_tests::shot(&mut h, "all-4-stop-narrow");
    fake.world().held_up = None;
    until(&mut h, "the end", |l| l.batch.is_none());
    assert_eq!(installs(&fake), ["install showmaster 1.1.0"]);
    h.get_by_label("Update all: 1 updated, 1 not started");
    super::ui_tests::shot(&mut h, "all-5-stopped-narrow");
}

#[test]
fn the_launcher_comes_last_and_the_summary_waits_for_its_restart() {
    let file = temp_file("pending");
    let settings = Settings {
        file: Some(file.clone()),
        ..Settings::default()
    };
    let world = World {
        held_up: Some(SELF_ID.into()),
        ..World::default()
    };
    let (mut h, fake) = window_with(
        Catalog::built_in(),
        settings,
        world,
        &[("lantern", "1.0.0", "1.1.0")],
        WIDE,
    );
    let me = github::published(&json!([listed(&self_def(), "99.0.0")]));
    h.state_mut().self_update = me.into_iter().next();
    h.run_steps(3);
    click(&mut h, "Update all");
    until(&mut h, "the launcher's turn", |l| {
        l.settings.pending.is_some() && l.self_job.is_some()
    });
    super::ui_tests::shot(&mut h, "all-6-launcher");
    // What the next start reads: this old version knows that the update did not finish.
    let mut next = Launcher::offline(
        &h.ctx,
        Settings::load_from(Some(file.clone())),
        Catalog::built_in(),
    );
    next.take_pending();
    let texts: Vec<String> = next.summary.iter().map(Line::text).collect();
    assert_eq!(
        texts,
        [
            "Lantern: updated to 1.1.0",
            "Showtime Suite: failed. The update did not finish."
        ]
    );
    assert!(Settings::load_from(Some(file.clone())).pending.is_none());
    fake.world().held_up = None;
    until(&mut h, "the end", |l| l.batch.is_none());
    assert_eq!(
        installs(&fake),
        ["install lantern 1.1.0", "install self 99.0.0", "quit"]
    );
    let _ = std::fs::remove_file(file);
}

/// Lantern 1.11.0 is installed, with two older versions (and one without a file for this system).
fn lantern_world() -> World {
    let cat = Catalog::built_in();
    let Some(def) = cat.apps.iter().find(|a| a.id == "lantern") else {
        return World::default();
    };
    let mut elsewhere = listed(def, "1.10.0");
    elsewhere["assets"][0]["name"] = json!("lantern-1.10.0.other");
    let mut pre = listed(def, "1.12.0");
    pre["prerelease"] = json!(true);
    World {
        releases: HashMap::from([(
            def.releases.clone(),
            vec![
                pre,
                listed(def, "1.11.0"),
                elsewhere,
                listed(def, "1.9.0"),
                listed(def, "1.7.0"),
            ],
        )]),
        ..World::default()
    }
}

/// Click the nth "Install" in the list of versions of Lantern (the other tiles have no release).
fn choose(h: &mut Window, nth: usize) {
    until(h, "the list", |l| {
        l.cards
            .iter()
            .any(|c| c.versions.as_ref().is_some_and(|v| v.list.is_some()))
    });
    if let Some(n) = h.get_all_by_label("Install").nth(nth) {
        n.click();
    }
    h.run_steps(3);
}

fn no_jobs(l: &Launcher) -> bool {
    l.cards.iter().all(|c| c.job.is_none())
}

#[test]
fn going_back_installs_the_chosen_version_and_holds_the_newer_one_back() {
    let file = temp_file("held");
    let settings = Settings {
        file: Some(file.clone()),
        ..Settings::default()
    };
    let (mut h, fake) = window_with(
        Catalog::built_in(),
        settings,
        lantern_world(),
        &[("lantern", "1.11.0", "")],
        WIDE,
    );
    click(&mut h, "Earlier versions…");
    until(&mut h, "the list", |l| {
        l.cards
            .iter()
            .any(|c| c.versions.as_ref().is_some_and(|v| v.list.is_some()))
    });
    // Neither the prerelease nor the one without a file for this system.
    assert!(h.query_by_label("1.12.0").is_none() && h.query_by_label("1.10.0").is_none());
    h.get_by_label("1.9.0");
    assert_eq!(h.get_all_by_label("27 Dec 2026").count(), 3);
    super::ui_tests::shot(&mut h, "back-1-list");
    choose(&mut h, 1);
    super::ui_tests::shot(&mut h, "back-2-ask");
    assert!(installs(&fake).is_empty(), "it asks first");
    click(&mut h, "Install 1.7.0");
    until(&mut h, "it is installed", |l| {
        no_jobs(l) && !l.settings.held.is_empty()
    });
    until(&mut h, "the card knows", |l| {
        l.cards.iter().any(|c| held_back(c) == Some("1.11.0"))
    });
    assert_eq!(installs(&fake), ["install lantern 1.7.0"]);
    h.get_by_label("Installed 1.7.0 · 1.11.0 held back");
    assert!(h.query_by_label("Update to 1.11.0").is_none());
    assert!(
        h.state().updates().is_empty(),
        "\"Update all\" leaves it out"
    );
    super::ui_tests::shot(&mut h, "back-3-held");

    // Remembered over a restart.
    assert_eq!(
        Settings::load_from(Some(file.clone())).held.get("lantern"),
        Some(&"1.11.0".to_string())
    );

    // A newer one than the one held back is offered.
    let cat = Catalog::built_in();
    let def = cat.apps.iter().find(|a| a.id == "lantern").cloned();
    if let (Some(def), Some(list)) = (
        def,
        fake.world().releases.values_mut().find(|l| l.len() == 5),
    ) {
        list.insert(0, listed(&def, "1.12.0"));
    }
    click(&mut h, "Check for updates");
    until(&mut h, "1.12.0 is offered", |l| l.updates().len() == 1);
    click(&mut h, "Update to 1.12.0");
    until(&mut h, "it is installed", |l| {
        no_jobs(l) && l.settings.held.is_empty()
    });
    assert!(Settings::load_from(Some(file.clone())).held.is_empty());
    let _ = std::fs::remove_file(file);
}

#[test]
fn a_version_held_back_can_be_offered_again() {
    let mut settings = Settings::default();
    settings.held.insert("lantern".into(), "1.11.0".into());
    let (mut h, _) = window_with(
        Catalog::built_in(),
        settings,
        lantern_world(),
        &[("lantern", "1.7.0", "")],
        WIDE,
    );
    assert!(h.query_by_label("Update to 1.11.0").is_none());
    click(&mut h, "Offer 1.11.0 again");
    h.get_by_label("Update to 1.11.0");
    assert!(h.state().settings.held.is_empty());
}

#[test]
fn an_installer_that_does_not_go_back_is_told() {
    let world = World {
        stubborn: Some("lantern".into()),
        ..lantern_world()
    };
    let (mut h, _) = window(world, &[("lantern", "1.11.0", "")], [520.0, 900.0]);
    // Scroll to Lantern's tile (the third one).
    h.get_by_label("Earlier versions…").scroll_to_me();
    h.run_steps(3);
    click(&mut h, "Earlier versions…");
    choose(&mut h, 0);
    click(&mut h, "Install 1.9.0");
    until(&mut h, "it is through", |l| {
        no_jobs(l) && l.cards.iter().any(|c| c.message.is_some())
    });
    let told = |c: &Card| {
        c.message
            .as_ref()
            .is_some_and(|(m, e)| *e && m.starts_with("1.11.0 is still installed"))
    };
    assert!(h.state().cards.iter().any(told));
    assert!(h.state().settings.held.is_empty(), "nothing is held back");
    super::ui_tests::shot(&mut h, "back-4-stubborn-narrow");
}

#[test]
fn no_way_back_while_the_app_runs() {
    let world = World {
        running: vec!["lantern".into()],
        ..lantern_world()
    };
    let (mut h, fake) = window(world, &[("lantern", "1.11.0", "")], WIDE);
    click(&mut h, "Earlier versions…");
    choose(&mut h, 0);
    assert!(h.query_by_label("Install 1.9.0").is_none());
    assert!(installs(&fake).is_empty());
}

/// The test catalog: Pulse and the entry of NDI Screen that waits for its releases.
fn with_ndi_screen() -> Catalog {
    let mut cat = Catalog::parse(include_str!("../apps-pending.json")).unwrap_or_default();
    let pulse = Catalog::built_in()
        .apps
        .into_iter()
        .filter(|a| a.id == "pulse");
    cat.apps.extend(pulse);
    cat
}

#[test]
fn a_program_without_a_window_asks_before_it_covers_a_display() {
    let (mut h, fake) = window_with(
        with_ndi_screen(),
        Settings::default(),
        World::default(),
        &[
            ("ndi-screen", "0.2.0", "0.2.0"),
            ("pulse", "1.0.0", "1.0.0"),
        ],
        [820.0, 620.0],
    );
    h.get_by_label("NDI Screen");
    assert_eq!(h.get_all_by_label("Open").count(), 1, "only Pulse opens");
    super::ui_tests::shot(&mut h, "screen-1-installed");
    click(&mut h, "Start…");
    assert!(installs(&fake).is_empty(), "it asks first");
    super::ui_tests::shot(&mut h, "screen-2-start");
    click(&mut h, "Cancel");
    assert!(installs(&fake).is_empty());
    click(&mut h, "Start…");
    click(&mut h, "Start");
    until(&mut h, "it runs", |l| l.cards.iter().any(|c| c.running));
    h.get_by_label("Running");

    click(&mut h, "Start with this computer");
    until(&mut h, "autostart is on", |l| {
        l.cards.iter().any(|c| c.autostart == Some(true))
    });
    super::ui_tests::shot(&mut h, "screen-3-running");
    click(&mut h, "Stop…");
    super::ui_tests::shot(&mut h, "screen-4-stop");
    click(&mut h, "Stop");
    until(&mut h, "it is stopped", |l| {
        no_jobs(l) && l.cards.iter().all(|c| !c.running)
    });
    assert_eq!(
        installs(&fake),
        [
            "launch ndi-screen",
            "autostart ndi-screen true",
            "stop ndi-screen"
        ]
    );
}

#[test]
fn a_running_screen_is_not_updated() {
    let world = World {
        running: vec!["ndi-screen".into()],
        ..World::default()
    };
    let (mut h, fake) = window_with(
        with_ndi_screen(),
        Settings::default(),
        world,
        &[
            ("ndi-screen", "0.2.0", "0.3.0"),
            ("pulse", "1.0.0", "1.1.0"),
        ],
        [820.0, 620.0],
    );
    super::ui_tests::shot(&mut h, "screen-5-update");
    click(&mut h, "Update all");
    until(&mut h, "the end", |l| l.batch.is_none());
    h.get_by_label("NDI Screen: not updated, it is running");
    assert_eq!(installs(&fake), ["install pulse 1.1.0"]);
}
