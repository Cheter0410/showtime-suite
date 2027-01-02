//! What the window does to the outside world: GitHub, the installed apps, this
//! process. Behind a trait, so the tests run the same window and the same worker
//! steps with made-up releases and apps.

use crate::background;
use crate::catalog::AppDef;
use crate::github::{self, Asset, Release};
use crate::system::{self, Installed};
use std::path::{Path, PathBuf};

/// What is on this computer of an app right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub installed: Option<Installed>,
    pub running: bool,
    /// Starts with the computer; none when the app has no such switch.
    pub autostart: Option<bool>,
}

pub trait Ops: Send + Sync {
    /// The newest `count` published releases of a repository.
    fn releases(&self, repo: &str, count: u32) -> Result<Vec<Release>, String>;
    fn look(&self, app: &AppDef) -> Found;
    /// Download a release file (checked against the checksum GitHub lists).
    fn download(&self, a: &Asset, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, String>;
    /// Install a downloaded file; refused while the app runs.
    fn install(&self, app: &AppDef, file: &Path, version: &str) -> Result<(), String>;
    /// Put a new Showtime Suite over this one and start it.
    fn install_self(&self, me: &AppDef, file: &Path, version: &str) -> Result<(), String>;
    fn uninstall(&self, app: &AppDef, inst: &Installed) -> Result<(), String>;
    fn launch(&self, app: &AppDef, inst: &Installed) -> Result<(), String>;
    /// Stop a program without a window: this one only.
    fn stop(&self, app: &AppDef, inst: &Installed) -> Result<(), String>;
    /// Switch starting with the computer on or off, by the program's own command line.
    fn set_autostart(&self, app: &AppDef, inst: &Installed, on: bool) -> Result<(), String>;
    /// End this process (the new Showtime Suite takes over).
    fn quit(&self);
}

/// The real thing.
pub struct System;

impl Ops for System {
    fn releases(&self, repo: &str, count: u32) -> Result<Vec<Release>, String> {
        github::releases(repo, count)
    }

    fn look(&self, app: &AppDef) -> Found {
        let installed = system::installed(app);
        let running = installed
            .as_ref()
            .is_some_and(|i| system::is_running(app, i));
        Found {
            installed,
            running,
            autostart: background::autostart(app),
        }
    }

    fn download(&self, a: &Asset, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, String> {
        github::download(a, &crate::paths::download_dir(), progress)
    }

    fn install(&self, app: &AppDef, file: &Path, version: &str) -> Result<(), String> {
        system::install(app, file, version)
    }

    fn install_self(&self, me: &AppDef, file: &Path, version: &str) -> Result<(), String> {
        system::self_install(me, file, version)
    }

    fn uninstall(&self, app: &AppDef, inst: &Installed) -> Result<(), String> {
        // The system would go on trying to start it.
        if background::autostart(app) == Some(true) && !system::is_running(app, inst) {
            background::set_autostart(app, inst, false)?;
        }
        system::uninstall(app, inst)
    }

    fn launch(&self, _app: &AppDef, inst: &Installed) -> Result<(), String> {
        system::launch(inst)
    }

    fn stop(&self, app: &AppDef, inst: &Installed) -> Result<(), String> {
        background::stop(app, inst)
    }

    fn set_autostart(&self, app: &AppDef, inst: &Installed, on: bool) -> Result<(), String> {
        background::set_autostart(app, inst, on)
    }

    fn quit(&self) {
        std::process::exit(0)
    }
}

/// Why an app was not installed.
#[derive(Clone, Debug, PartialEq)]
pub enum InstallError {
    /// It is running, and a running app is never replaced.
    Running,
    Failed(String),
}

/// One install or update from start to end (on a worker thread): never while the
/// app runs, not even when it was started during the download.
pub fn install_release(
    ops: &dyn Ops,
    app: &AppDef,
    rel: &Release,
    asset: &Asset,
    progress: &dyn Fn(u64, u64),
    installing: &dyn Fn(),
) -> Result<(), InstallError> {
    let before = ops.look(app);
    if before.running {
        return Err(InstallError::Running);
    }
    let file = ops
        .download(asset, progress)
        .map_err(InstallError::Failed)?;
    installing();
    let r = if ops.look(app).running {
        Err(InstallError::Running)
    } else {
        ops.install(app, &file, &rel.version)
            .map_err(InstallError::Failed)
    };
    let _ = std::fs::remove_file(&file);
    r?;
    // Going back: an installer may refuse an older version without an error.
    let version = |f: Found| f.installed.and_then(|i| i.version);
    if let Some(old) = version(before) {
        if github::is_newer(&old, &rel.version) && version(ops.look(app)).as_ref() == Some(&old) {
            return Err(InstallError::Failed(format!(
                "{old} is still installed: the installer of {} did not replace it. Remove {} here (settings and files stay), then choose the version again.",
                rel.version, app.name
            )));
        }
    }
    Ok(())
}
