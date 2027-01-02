//! Programs without a window of their own that cover a display (NDI Screen): stopping
//! exactly the installed copy, and starting with the computer, which the program
//! switches itself by its command line.

use crate::catalog::{AppDef, AutostartDef};
use crate::system::Installed;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The program file of an installed copy (macOS: inside the bundle).
pub fn program(app: &AppDef, inst: &Installed) -> PathBuf {
    match &app.background {
        Some(b) if cfg!(target_os = "macos") => {
            inst.path.join("Contents/MacOS").join(&b.mac_program)
        }
        _ => inst.path.clone(),
    }
}

// --------------------------------------------------------------------------
// Starting with the computer
// --------------------------------------------------------------------------

fn autostart_def(app: &AppDef) -> Option<&AutostartDef> {
    app.background.as_ref()?.autostart.as_ref()
}

/// A name from the catalog that is used as a file name: no way out of its folder.
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn plain(name: &str) -> Option<&str> {
    (!name.is_empty() && !name.contains(['/', '\\']) && !name.starts_with('.')).then_some(name)
}

/// The file the program leaves in `home` (macOS) or the config folder (Linux) when it starts with
/// the computer.
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn autostart_file(d: &AutostartDef, home: &Path, config: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let label = plain(&d.mac_label)?;
        Some(
            home.join("Library/LaunchAgents")
                .join(format!("{label}.plist")),
        )
    } else {
        let entry = plain(&d.linux_entry)?;
        Some(config.join("autostart").join(format!("{entry}.desktop")))
    }
}

/// Whether the app starts with the computer; none when it has no such switch.
pub fn autostart(app: &AppDef) -> Option<bool> {
    let d = autostart_def(app)?;
    #[cfg(target_os = "windows")]
    {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut c = quiet("reg");
        c.args(["query", key, "/v", &d.windows_value]);
        Some(c.output().is_ok_and(|o| o.status.success()))
    }
    #[cfg(not(target_os = "windows"))]
    {
        // As NDI Screen does it: $XDG_CONFIG_HOME, else ~/.config.
        let home = dirs::home_dir()?;
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        Some(autostart_file(d, &home, &config)?.exists())
    }
}

/// Runs the program with its own option for it; it changes the setting and ends.
pub fn set_autostart(app: &AppDef, inst: &Installed, on: bool) -> Result<(), String> {
    let d = autostart_def(app).ok_or("It has no such setting.")?;
    let args = if on { &d.on } else { &d.off };
    // Without an option it would start for real and cover the display.
    if args.is_empty() {
        return Err("It has no such setting.".into());
    }
    let o = quiet(program(app, inst))
        .args(args)
        .output()
        .map_err(|e| format!("Could not ask {}: {e}", app.name))?;
    if o.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&o.stderr);
    let why = why.lines().next().unwrap_or("no reason given");
    Err(format!("{} could not change it: {why}", app.name))
}

/// A command that opens no console window on Windows.
fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut c = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

// --------------------------------------------------------------------------
// Stopping
// --------------------------------------------------------------------------

/// The processes of `ps -axo pid=,comm=` that run exactly this program file.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn pids_in(ps: &str, program: &Path) -> Vec<u32> {
    ps.lines()
        .filter_map(|l| l.trim().split_once(char::is_whitespace))
        .filter(|(_, comm)| Path::new(comm.trim()) == program)
        .filter_map(|(pid, _)| pid.parse().ok())
        .collect()
}

/// The program `launchctl print` names for a loaded job.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn job_program(print: &str) -> Option<&str> {
    print
        .lines()
        .find_map(|l| l.trim().strip_prefix("program = "))
}

/// The processes that run exactly this program file, not others of the same name.
#[cfg(unix)]
fn pids(program: &Path) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    {
        let want = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|p| p == want))
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Command::new("ps")
            .args(["-axo", "pid=,comm="])
            .output()
            .map(|o| pids_in(&String::from_utf8_lossy(&o.stdout), program))
            .unwrap_or_default()
    }
}

/// macOS: started at login, launchd would start it again at once. Taking the job out of this
/// session ends it; it comes back at the next login. Returns whether it was there.
#[cfg(target_os = "macos")]
fn leave_launchd(app: &AppDef, program: &Path) -> bool {
    let Some(label) = autostart_def(app).and_then(|d| plain(&d.mac_label)) else {
        return false;
    };
    let out = |c: &mut Command| {
        c.output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let Some(uid) = out(Command::new("id").arg("-u")) else {
        return false;
    };
    let job = format!("gui/{uid}/{label}");
    let ours = out(Command::new("launchctl").args(["print", &job]))
        .is_some_and(|t| job_program(&t).is_some_and(|p| Path::new(p) == program));
    ours && out(Command::new("launchctl").args(["bootout", &job])).is_some()
}

/// Stop the installed copy of `app`, and nothing else.
pub fn stop(app: &AppDef, inst: &Installed) -> Result<(), String> {
    let program = program(app, inst);
    let none = || {
        format!(
            "{} does not run from {}. If it is on a display, another copy of it is running.",
            app.name,
            program.display()
        )
    };
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        let was_there = leave_launchd(app, &program);
        #[cfg(not(target_os = "macos"))]
        let was_there = false;
        let found = pids(&program);
        if found.is_empty() {
            return if was_there { Ok(()) } else { Err(none()) };
        }
        for pid in &found {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status();
        }
        let start = std::time::Instant::now();
        while !pids(&program).is_empty() {
            if start.elapsed() > std::time::Duration::from_secs(5) {
                return Err(format!("{} did not stop.", app.name));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        // By its path: other programs may have the same name.
        const SCRIPT: &str =
            "$p = @(Get-Process | Where-Object { $_.Path -eq $env:SUITE_PROGRAM }); \
            if ($p.Count -eq 0) { exit 3 }; \
            $p | Stop-Process -Force -ErrorAction Stop; \
            $p | Wait-Process -Timeout 5 -ErrorAction SilentlyContinue";
        let st = quiet("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("SUITE_PROGRAM", &program)
            .output()
            .map_err(|e| format!("Could not stop {}: {e}", app.name))?
            .status;
        match st.code() {
            Some(0) => Ok(()),
            Some(3) => Err(none()),
            _ => Err(format!("{} did not stop.", app.name)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;

    fn ndi_screen() -> AppDef {
        Catalog::parse(include_str!("../apps-pending.json"))
            .unwrap()
            .apps
            .remove(0)
    }

    #[test]
    fn only_the_exact_program_is_found() {
        let p = Path::new("/Applications/Showtime Suite/NDI Screen.app/Contents/MacOS/ndi-screen");
        let ps = "  1 /sbin/launchd\n\
                  77 /Applications/Showtime Suite/NDI Screen.app/Contents/MacOS/ndi-screen\n\
                  78 /Users/a/.local/bin/ndi-screen\n\
                  79 /Applications/Showtime Suite/NDI Screen.app/Contents/MacOS/ndi-screen-helper\n";
        assert_eq!(pids_in(ps, p), [77]);
        let job = "gui/501/x = {\n\tactive count = 1\n\tprogram = /a b/ndi-screen\n}";
        assert_eq!(job_program(job), Some("/a b/ndi-screen"));
        assert_eq!(job_program("nothing"), None);
    }

    #[test]
    fn autostart_marks_stay_in_their_folder() {
        let app = ndi_screen();
        let d = autostart_def(&app).unwrap();
        let f = autostart_file(d, Path::new("/h"), Path::new("/c")).unwrap();
        let want = if cfg!(target_os = "macos") {
            "/h/Library/LaunchAgents/com.cheter.ndi-screen.plist"
        } else {
            "/c/autostart/ndi-screen.desktop"
        };
        assert_eq!(f, Path::new(want));
        let bad = AutostartDef {
            mac_label: "../x".into(),
            linux_entry: "../x".into(),
            ..d.clone()
        };
        assert!(autostart_file(&bad, Path::new("/h"), Path::new("/c")).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stopping_ends_this_copy_and_no_other() {
        let dir = std::env::temp_dir().join(format!("suite-stop-{}", std::process::id()));
        let copy = |n: &str| {
            let d = dir.join(n);
            std::fs::create_dir_all(&d).unwrap();
            let p = d.join("suite-screen");
            std::fs::copy("/bin/bash", &p).unwrap();
            p
        };
        let (ours, other) = (copy("ours"), copy("other"));
        // They wait for input that never comes.
        let start = |p: &Path| {
            let mut c = Command::new(p);
            c.args(["-c", "read x"]);
            c.stdin(std::process::Stdio::piped());
            // Busy for a moment when another test starts a process while the copy is written.
            (0..100)
                .find_map(|_| {
                    let child = c.spawn();
                    if child.is_err() {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    child.ok()
                })
                .unwrap()
        };
        let (mut a, mut b) = (start(&ours), start(&other));
        let _inputs = (a.stdin.take(), b.stdin.take());
        // Collected when it ends, as the launcher does.
        let gone = std::thread::spawn(move || a.wait());
        let inst = |p: &Path| Installed {
            version: None,
            path: p.to_path_buf(),
        };
        let app = ndi_screen();
        stop(&app, &inst(&ours)).unwrap();
        assert!(!gone.join().unwrap().unwrap().success());
        assert!(b.try_wait().unwrap().is_none(), "the other copy runs on");
        let e = stop(&app, &inst(&ours)).unwrap_err();
        assert!(e.contains("another copy"), "{e}");
        stop(&app, &inst(&other)).unwrap();
        let _ = b.wait();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn autostart_goes_through_the_programs_own_command_line() {
        let mark = std::env::temp_dir().join(format!("suite-auto-{}", std::process::id()));
        let sh = |s: String| vec!["-c".to_string(), s];
        let mut app = ndi_screen();
        if let Some(d) = app.background.as_mut().and_then(|b| b.autostart.as_mut()) {
            d.on = sh(format!("touch {}", mark.display()));
            d.off = sh("echo 'no right to' >&2; exit 1".into());
        }
        let inst = Installed {
            version: None,
            path: "/bin/sh".into(),
        };
        set_autostart(&app, &inst, true).unwrap();
        assert!(mark.exists());
        let e = set_autostart(&app, &inst, false).unwrap_err();
        assert_eq!(e, "NDI Screen could not change it: no right to");
        // Never started without an option.
        if let Some(d) = app.background.as_mut().and_then(|b| b.autostart.as_mut()) {
            d.on.clear();
        }
        assert!(set_autostart(&app, &inst, true).is_err());
        let _ = std::fs::remove_file(mark);
    }
}
