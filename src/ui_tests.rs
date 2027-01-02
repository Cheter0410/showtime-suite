//! The window with made-up app states, drawn by egui_kittest. Nothing is looked up or installed, and
//! the settings are never saved. `SUITE_SHOTS=<folder> cargo test` writes a picture of each.

use super::*;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

/// One window at a time: the Vulkan loader on Linux crashes now and then when several tests make
/// their devices at once. Held until the test (its thread) ends.
pub fn take_turn() {
    use std::cell::RefCell;
    use std::sync::{Mutex, MutexGuard};
    static TURN: Mutex<()> = Mutex::new(());
    thread_local!(static MINE: RefCell<Option<MutexGuard<'static, ()>>> = const { RefCell::new(None) });
    MINE.with_borrow_mut(|m| {
        m.get_or_insert_with(|| TURN.lock().unwrap_or_else(|e| e.into_inner()));
    });
}

/// A download that fits this computer, so Install / Update are offered.
pub fn file_name(def: &AppDef, version: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("{}-{version}.dmg", def.id)
    } else if cfg!(target_os = "windows") {
        let w = def
            .windows
            .as_ref()
            .map(|w| (w.asset_prefix.clone(), w.asset_suffix.clone()))
            .unwrap_or_default();
        format!("{}{version}{}", w.0, w.1)
    } else {
        format!(
            "{}-{version}{}",
            def.id,
            def.linux
                .as_ref()
                .map(|l| l.asset_suffix.clone())
                .unwrap_or_default()
        )
    }
}

fn release(def: &AppDef, version: &str) -> Release {
    Release {
        version: version.into(),
        notes: "- Start screen and setup wizard.\n- Fixes.".into(),
        page: String::new(),
        date: "2026-12-27".into(),
        assets: vec![github::Asset {
            name: file_name(def, version),
            url: String::new(),
            size: 48_000_000,
            sha256: None,
        }],
    }
}

fn installed(version: &str) -> Option<Installed> {
    Some(Installed {
        version: Some(version.into()),
        path: PathBuf::from("/Applications/Example.app"),
    })
}

/// Show Master with an update, Beamweave running, Lantern not installed.
fn launcher(size: [f32; 2], dev_mode: bool) -> Harness<'static, Launcher> {
    launcher_scaled(size, 1.0, dev_mode)
}

/// The same at a display scaling (`size` in points, as the window's size on that display).
fn launcher_scaled(size: [f32; 2], scale: f32, dev_mode: bool) -> Harness<'static, Launcher> {
    take_turn();
    let mut h = Harness::builder()
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(scale)
        .wgpu()
        .build_eframe(move |cc| {
            let settings = Settings {
                dev_mode,
                ..Settings::default()
            };
            let mut l = Launcher::offline(&cc.egui_ctx, settings, Catalog::built_in());
            // Never look at what is really installed during the test.
            l.last_detect = Instant::now() + Duration::from_secs(3600);
            for c in &mut l.cards {
                c.detected = true;
                match c.def.id.as_str() {
                    "showmaster" => {
                        c.installed = installed("0.5.0");
                        c.latest = Some(Ok(Some(release(&c.def, "0.5.1"))));
                    }
                    "beamweave" => {
                        c.installed = installed("0.7.2");
                        c.running = true;
                        c.latest = Some(Ok(Some(release(&c.def, "0.7.2"))));
                    }
                    _ => c.latest = Some(Ok(Some(release(&c.def, "0.11.6")))),
                }
            }
            l
        });
    h.run_steps(4);
    h
}

pub fn shot(h: &mut Harness<'static, Launcher>, name: &str) {
    let Some(dir) = std::env::var_os("SUITE_SHOTS").map(PathBuf::from) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    match h.render() {
        Ok(img) => {
            let _ = img.save(dir.join(format!("{name}.png")));
        }
        Err(e) => eprintln!("no picture of {name}: {e}"),
    }
}

#[test]
fn every_app_has_a_tile_with_what_can_be_done() {
    let mut h = launcher([1040.0, 720.0], false);
    h.get_by_label("Show Master");
    h.get_by_label("Beamweave");
    h.get_by_label("Lantern");
    h.get_by_label("Blueprint");
    h.get_by_label("Pulse");
    h.get_by_label("Maestro");
    h.get_by_label("Trace");
    h.get_by_label("Update to 0.5.1");
    assert_eq!(h.get_all_by_label("Install").count(), 5);
    assert_eq!(h.get_all_by_label("Open").count(), 2);
    h.get_by_label("1 update ready");
    h.get_by_label("1 running");
    h.get_by_label("2 installed");
    shot(&mut h, "suite-1-wide");
}

#[test]
fn whats_new_opens_the_notes_in_the_tile() {
    let mut h = launcher([1040.0, 720.0], false);
    if let Some(n) = h.get_all_by_label("What's new").next() {
        n.click();
    }
    h.run_steps(4);
    assert!(h.state().cards.iter().any(|c| c.notes_open));
    shot(&mut h, "suite-2-notes");
}

#[test]
fn remove_asks_first() {
    let mut h = launcher([1040.0, 720.0], false);
    if let Some(n) = h.get_all_by_label("Remove…").next() {
        n.click();
    }
    h.run_steps(4);
    let c = h
        .state()
        .cards
        .iter()
        .find(|c| c.def.id == "showmaster")
        .map(|c| c.confirm_remove);
    assert_eq!(c, Some(true), "Show Master asks before it is removed");
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert!(h.state().cards.iter().all(|c| !c.confirm_remove));
}

#[test]
fn narrow_window_stacks_the_tiles() {
    let mut h = launcher([520.0, 640.0], false);
    let a = h.get_by_label("Show Master").rect();
    let b = h.get_by_label("Beamweave").rect();
    assert!(
        b.top() > a.bottom(),
        "one tile under the other: {a:?} {b:?}"
    );
    shot(&mut h, "suite-3-narrow");
}

#[test]
fn medium_window_has_two_columns() {
    let mut h = launcher([820.0, 600.0], false);
    let a = h.get_by_label("Show Master").rect();
    let b = h.get_by_label("Beamweave").rect();
    assert!(
        (a.top() - b.top()).abs() < 1.0 && b.left() > a.right(),
        "side by side: {a:?} {b:?}"
    );
    shot(&mut h, "suite-4-medium");
}

#[test]
fn developer_section_shows_in_developer_mode() {
    if !dev::available() {
        return;
    }
    let mut h = launcher([1040.0, 900.0], true);
    h.get_by_label("Release all");
    shot(&mut h, "suite-5-developer");
}

/// Every widget the window shows, with its rect and whether it is text (for the size checks).
fn drawn(h: &Harness<'static, Launcher>, scale: f32) -> Vec<(String, egui::Rect, bool)> {
    use egui_kittest::kittest::NodeT;
    h.root()
        .children_recursive()
        .filter_map(|n| {
            let a = n.accesskit_node();
            let b = a.bounding_box()?;
            let rect = egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32 / scale, b.y0 as f32 / scale),
                egui::pos2(b.x1 as f32 / scale, b.y1 as f32 / scale),
            );
            let role = format!("{:?}", a.role());
            let name = a
                .label()
                .or_else(|| a.value())
                .unwrap_or_else(|| role.clone());
            Some((name, rect, role == "Label"))
        })
        .collect()
}

/// The window at every size and display scaling the suite is checked at: nothing cut off at the
/// sides, no texts on each other. A physical size below the minimum at a scaling gets the minimum
/// window (the system cannot make it smaller).
#[test]
fn every_size_and_scaling_fits() {
    let mut report = Vec::new();
    for (w, h) in [
        (0.0, 0.0),
        (1280.0, 720.0),
        (1920.0, 1080.0),
        (2560.0, 1440.0),
    ] {
        for scale in [1.0f32, 1.5, 2.0] {
            let size = if w == 0.0 {
                MIN_SIZE
            } else {
                [(w / scale).max(MIN_SIZE[0]), (h / scale).max(MIN_SIZE[1])]
            };
            let mut harness = launcher_scaled(size, scale, true);
            let window = harness.ctx.content_rect();
            assert!(
                (window.width() - size[0]).abs() < 1.0,
                "{window:?} for {size:?}"
            );
            let items = drawn(&harness, scale);
            assert!(
                items.iter().filter(|i| i.2).count() > 20,
                "the check sees the window's texts"
            );
            let problems = crate::ui_kit::layout_problems(window, &items);
            let name = format!("size-{}x{}@{}", size[0], size[1], scale);
            shot(&mut harness, &name);
            report.push(format!(
                "{name}: {}",
                if problems.is_empty() {
                    "ok".to_string()
                } else {
                    problems.join("; ")
                }
            ));
        }
    }
    let bad: Vec<_> = report.iter().filter(|l| !l.ends_with(": ok")).collect();
    assert!(bad.is_empty(), "{report:#?}");
}
