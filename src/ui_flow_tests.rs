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
    /// Starts while its download runs.
    starts_late: Option<String>,
    /// Its download fails.
    broken: Option<String>,
    /// The download of this app waits until it is taken out.
    held_up: Option<String>,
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
        w.installed.insert(app.id.clone(), version.into());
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
