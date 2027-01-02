//! The apps Showtime Suite knows: built in (`apps.json` in the repository), and
//! refreshed from `apps.json` in the releases repository, so a new app shows
//! up without a new Showtime Suite. The last downloaded catalog is kept for
//! starting without internet.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where the live catalog lives (the default branch of the releases repository).
pub const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/Cheter0410/showtime-suite-releases/main/apps.json";

const BUILT_IN: &str = include_str!("../apps.json");

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Catalog {
    #[serde(default)]
    pub apps: Vec<AppDef>,
    /// Programs without a window of their own (see [`BackgroundDef`]). A list of its own in the
    /// file, because launchers before 1.4.0 would treat them like any other app; they skip it.
    /// Empty after reading: the entries are moved to `apps`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    background_apps: Vec<AppDef>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppDef {
    /// Stable identifier (also the name of its built-in icon).
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub tagline: String,
    /// Accent colour, `#rrggbb`.
    #[serde(default)]
    pub color: String,
    /// GitHub repository with the releases (`owner/name`).
    pub releases: String,
    /// Icon for apps added after this build (PNG).
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub macos: Option<MacDef>,
    #[serde(default)]
    pub windows: Option<WinDef>,
    #[serde(default)]
    pub linux: Option<LinuxDef>,
    /// Where the source lives and how it is released / installed from source
    /// (developer section).
    #[serde(default)]
    pub dev: Option<DevDef>,
    /// Set for a program without a window of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundDef>,
}

/// A program without a UI that covers a display while it runs (NDI Screen): it is asked about
/// before it starts, and it is stopped from its card.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct BackgroundDef {
    /// What to know before it starts, as a sentence.
    pub hint: String,
    /// macOS: the program inside the bundle (`Contents/MacOS/…`).
    pub mac_program: String,
    pub autostart: Option<AutostartDef>,
}

/// Starting with the computer: the program does it itself, by its command line. The names say
/// where it leaves its mark, to see whether it is on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct AutostartDef {
    pub on: Vec<String>,
    pub off: Vec<String>,
    /// Label of the LaunchAgent (and its file name without `.plist`).
    pub mac_label: String,
    /// Value in the user's Run key.
    pub windows_value: String,
    /// Name of the XDG autostart entry without `.desktop`.
    pub linux_entry: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct DevDef {
    /// GitHub repository with the source (`owner/name`).
    pub repo: String,
    /// Usual name of the checkout folder.
    pub folder: String,
    /// Command (in the checkout) that releases a new version.
    pub release: Option<String>,
    /// Commands that build and install from source.
    pub install_macos: Option<String>,
    pub install_linux: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MacDef {
    /// File name ending of the disk image in the release (`.dmg`).
    pub asset_suffix: String,
    /// Bundle name inside the disk image and in /Applications.
    pub app: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WinDef {
    #[serde(default)]
    pub asset_prefix: String,
    pub asset_suffix: String,
    /// Inno Setup `AppId` (with braces): finds the installed version.
    pub inno_app_id: String,
    /// Program file in the install folder.
    pub exe: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LinuxDef {
    /// File name ending of the portable archive (`-linux-x86_64.tar.gz`).
    pub asset_suffix: String,
    /// Program name (in the archive, and on PATH for system installs).
    pub bin: String,
}

impl Catalog {
    pub fn built_in() -> Self {
        Self::parse(BUILT_IN).unwrap_or_default()
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut c: Catalog = serde_json::from_str(text).map_err(|e| format!("catalog: {e}"))?;
        for mut a in std::mem::take(&mut c.background_apps) {
            a.background.get_or_insert_default();
            c.apps.push(a);
        }
        Ok(c)
    }

    /// A catalog to try out (`SHOWTIME_SUITE_CATALOG=<file>`), on top of the built-in one and
    /// instead of the live one.
    fn trial() -> Option<Self> {
        let text = std::fs::read_to_string(std::env::var_os("SHOWTIME_SUITE_CATALOG")?).ok()?;
        Self::parse(&text).ok()
    }

    /// The last catalog downloaded, else the built-in one. Apps of the
    /// built-in catalog missing from a downloaded one stay (an old live
    /// catalog never hides an app this build knows).
    pub fn load() -> Self {
        let built = Self::built_in();
        if let Some(t) = Self::trial() {
            return built.merged_with(&t);
        }
        let cached = cache_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| Self::parse(&t).ok());
        match cached {
            Some(c) => c.merged_with(&built),
            None => built,
        }
    }

    /// Download the live catalog (and keep it for next time).
    pub fn fetch() -> Result<Self, String> {
        if std::env::var_os("SHOWTIME_SUITE_CATALOG").is_some() {
            return Err("a trial catalog is in use".into());
        }
        let text = crate::github::get_text(CATALOG_URL)?.ok_or("no live catalog published yet")?;
        let c = Self::parse(&text)?;
        if let Some(f) = cache_file() {
            if let Some(d) = f.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = crate::paths::write_replacing(&f, text.as_bytes());
        }
        Ok(c.merged_with(&Self::built_in()))
    }

    fn merged_with(mut self, other: &Catalog) -> Self {
        // Developer details this build knows fill in an older live catalog.
        for a in &mut self.apps {
            if a.dev.is_none() {
                a.dev = other
                    .apps
                    .iter()
                    .find(|b| b.id == a.id)
                    .and_then(|b| b.dev.clone());
            }
        }
        for a in &other.apps {
            if !self.apps.iter().any(|b| b.id == a.id) {
                self.apps.push(a.clone());
            }
        }
        self
    }
}

fn cache_file() -> Option<PathBuf> {
    Some(crate::paths::config_dir()?.join("apps.json"))
}

/// Built-in icon of an app, if this build has one.
pub fn built_in_icon(id: &str) -> Option<&'static [u8]> {
    match id {
        "showmaster" => Some(include_bytes!("../assets/apps/showmaster.png")),
        "beamweave" => Some(include_bytes!("../assets/apps/beamweave.png")),
        "lantern" => Some(include_bytes!("../assets/apps/lantern.png")),
        "blueprint" => Some(include_bytes!("../assets/apps/blueprint.png")),
        "pulse" => Some(include_bytes!("../assets/apps/pulse.png")),
        "maestro" => Some(include_bytes!("../assets/apps/maestro.png")),
        "ndi-screen" => Some(include_bytes!("../assets/apps/ndi-screen.png")),
        "trace" => Some(include_bytes!("../assets/apps/trace.png")),
        _ => None,
    }
}

/// `#rrggbb` to RGB.
pub fn parse_color(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn built_in_catalog_parses_and_has_icons() {
        let c = Catalog::built_in();
        assert!(c.apps.len() >= 2);
        for a in &c.apps {
            assert!(built_in_icon(&a.id).is_some(), "{} has an icon", a.id);
            assert!(parse_color(&a.color).is_some());
            assert!(a.releases.contains('/'));
            let w = a.windows.as_ref().unwrap();
            assert!(w.inno_app_id.starts_with('{') && w.inno_app_id.ends_with('}'));
        }
    }

    /// The entry that waits for its releases: complete, and nothing an older launcher trips over.
    #[test]
    fn the_pending_entry_is_ready_and_harmless_for_older_launchers() {
        const PENDING: &str = include_str!("../apps-pending.json");
        let c = Catalog::parse(PENDING).unwrap();
        let a = &c.apps[0];
        assert!(built_in_icon(&a.id).is_some() && parse_color(&a.color).is_some());
        assert!(a.macos.is_some() && a.windows.is_some() && a.linux.is_some());
        let b = a.background.as_ref().unwrap();
        let auto = b.autostart.as_ref().unwrap();
        assert_eq!(auto.on, ["--autostart", "on"]);
        assert_eq!(auto.off, ["--autostart", "off"]);
        assert!(!b.mac_program.is_empty());
        assert!(
            !Catalog::built_in().apps.iter().any(|b| b.id == a.id),
            "not live before there are releases"
        );

        // The catalog as launcher 1.1.3 reads it.
        #[derive(Deserialize)]
        struct Old {
            apps: Vec<serde_json::Value>,
        }
        let mut live: serde_json::Value = serde_json::from_str(BUILT_IN).unwrap();
        let pending: serde_json::Value = serde_json::from_str(PENDING).unwrap();
        live["background_apps"] = pending["background_apps"].clone();
        let text = live.to_string();
        let old: Old = serde_json::from_str(&text).unwrap();
        assert_eq!(old.apps.len(), Catalog::built_in().apps.len());
        assert!(old.apps.iter().all(|a| a["id"] != "ndi-screen"));
        // And as this one reads it.
        let new = Catalog::parse(&text).unwrap();
        assert_eq!(new.apps.last().unwrap().id, "ndi-screen");
    }

    #[test]
    fn a_live_catalog_never_hides_a_built_in_app() {
        let live = Catalog {
            apps: vec![AppDef {
                id: "new".into(),
                name: "New".into(),
                tagline: String::new(),
                color: String::new(),
                releases: "a/b".into(),
                icon_url: None,
                macos: None,
                windows: None,
                linux: None,
                dev: None,
                background: None,
            }],
            ..Catalog::default()
        };
        let m = live.merged_with(&Catalog::built_in());
        assert_eq!(m.apps[0].id, "new");
        assert!(m.apps.iter().any(|a| a.id == "showmaster"));
        let old = Catalog {
            apps: vec![AppDef {
                dev: None,
                ..Catalog::built_in().apps[0].clone()
            }],
            ..Catalog::default()
        };
        assert!(old.merged_with(&Catalog::built_in()).apps[0].dev.is_some());
    }
}
