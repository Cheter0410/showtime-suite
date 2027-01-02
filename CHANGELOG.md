# Changelog

## 1.4.1

- Windows: installing or updating an app no longer opens it afterwards, which matters most for *Update all*. It works with
  installers built from now on; older ones ignore the switch and still open the app.

## 1.4.0

- Ready for programs without a window that cover a display, such as NDI Screen: the card asks before it starts one,
  shows whether it runs, stops exactly that program (and no other copy), and has a switch "Start with this
  computer". Removing such a program switches that off first.
- NDI Screen itself is not in the list yet: its entry waits in `apps-pending.json` until there are releases (see
  README, "NDI Screen: what is missing").
- `SHOWTIME_SUITE_CATALOG=<file>` tries out a catalog file without publishing it.

## 1.3.0

- **Earlier versions…** on every card lists the releases that have a file for this system, with date and what's new,
  and installs the chosen one the same way as an update (checksum, never while the app runs). It warns first that
  files saved with the newer version may not open in the older one.
- After going back the newer version is held back: the card says so, and "Update all" leaves it out, until an even
  newer one appears, the newest is installed by hand, or "Offer … again" is clicked.
- When an installer leaves the newer version in place, the card says so and what to do.
- **macOS:** two apps can be installed at the same time.

## 1.2.0

- **Update all:** with two updates or more (Showtime Suite counts) one button installs them one after another,
  Showtime Suite itself last. A running app is skipped, a failed update does not stop the others, and "Stop" ends it
  between two apps. A summary says what came of each app, also after Showtime Suite restarted itself.
- **Linux:** an app opened from Showtime Suite no longer counts as running after it was quit.

## 1.1.3

- New app in the list: Trace draws the signal paths of a show, follows a signal and plays through failures.

## 1.1.2

- **Linux:** on desktops that leave the window frame to the program (Ubuntu's GNOME under Wayland) the window has a
  proper title bar with its name and the usual buttons.
- The app list describes Beamweave 2 (projection mapping, no LED mapping any more) and Maestro (click tracks) as
  they are now.

## 1.1.1

- `ui_kit.rs` (the shared original for all suite apps): the frame counter check is written so that
  Lantern's older minimum Rust version and Beamweave's stricter lints both accept it. No visible change.

## 1.1.0

- Calmer, more precise window, built on the suite's new design tokens and components (`src/ui_kit.rs`, the
  same file in every suite app): flat tiles with the app's colour as a line on the left, state as a mark and a
  word ("Update ready", "Running"), no glow, no pill buttons or counters, no spaced capitals, nothing under
  12 px. The stage banner stays.
- Running apps are marked blue (active), not red.
- Tiles of a row are equally high; up to four columns on wide windows.
- The window opens where it was closed, at its last size (a place on a monitor that is gone is not used).
- With the keyboard (Tab) the focused control gets a visible ring; animations follow the system's
  "reduce motion".
- New test: every window size (minimum, 1280×720, 1920×1080, 2560×1440) at 100, 150 and 200 % scaling –
  nothing cut off at the sides, no texts on each other.

## 1.0.4

- The Linux download runs on older distributions again (e.g. Ubuntu 26.04 LTS): it is built against glibc 2.31
  with cargo-zigbuild instead of the newest glibc of the build PC. 1.0.2 and 1.0.3 needed glibc 2.44 and did not
  start there. `release.sh` sets up zig and cargo-zigbuild on first use.

## 1.0.3

- Settings, the catalog cache and fixed menu entries are replaced in one step, so a crash never leaves a cut-off file.
- A download that ends early is refused even when GitHub gives no checksum.
- Source formatted with rustfmt.

## 1.0.2

- New app in the catalog: Maestro, click, cues and conductor screen (in development, no download yet).

## 1.0.1

- Developer section: when git cannot read a source folder, it says why in git's own words (e.g.
  "detected dubious ownership" for a folder that belongs to another user, or "no commit yet")
  instead of "not a git checkout", with a hint on hover. "Clone" is only offered when there is no
  folder yet; it failed on an existing one.

## 1.0.0

- First stable release: the development phase is complete. From here on there are fixes and smaller
  improvements.

## 0.3.3

- New app in the catalog: Pulse, the network and device monitor (one traffic light for the show's
  technology).

## 0.3.2

- New app in the catalog: Blueprint, planning for live shows (mic plots, setlists, patch plans and
  more).

## 0.3.1

- macOS: the Showtime Suite folder in Applications gets its own icon (a dark folder with the Showtime
  Suite mark under a stage light), so it is easy to spot. Set at start and with every install.

## 0.3.0

- New look, like a stage before the show: a banner with a lighting rig (beams in the colours of the
  apps through haze, light on the stage floor, the audience in front), the title on its dark side and a
  board of what is going on (installed, running, updates ready).
- The apps are tiles in a grid (three, two or one per row, by window size), each lit from above in its
  own colour, with its state in plain words and the main action as a large button. "What's new" and
  "Remove…" sit below it.
- The developer section is "Backstage", in the same style. The window opens larger (1040 × 720).
- UI tests with egui_kittest and made-up app states; `SUITE_SHOTS=<folder> cargo test` writes pictures.

## 0.2.1

- Catalog: Beamweave is released with `./release.sh` and installed from source with
  `bash install-mac.sh` / `./install.sh`, like the other apps.

## 0.2.0

- Stagehand is now **Showtime Suite** (program `showtime-suite`, app `Showtime Suite.app`, repositories
  `Cheter0410/showtime-suite` and `Cheter0410/showtime-suite-releases`).
- Moves over from the old name at the first start: settings, the shared app folder
  (`/Applications/Stagehand` → `/Applications/Showtime Suite`, `~/.local/share/stagehand/apps` →
  `~/.local/share/showtime-suite/apps`) with menu entries and commands, and removes the old launcher
  (Windows: with its own uninstaller). The install scripts do the same.
- Installed Stagehand copies do not update themselves to it: install Showtime Suite once by hand.

## 0.1.1

- CLAUDE.md: how two people (and their Claude Code sessions) work on this repository – straight on
  `main`, pull before work and before push, version and changelog with every change, what to do on
  conflicts.
- `.gitignore` leaves out `.DS_Store`.

## 0.1.0

- First version: Show Master and Beamweave as cards; install, update and start them from their GitHub
  releases (macOS, Windows, Linux). New apps appear through the live catalog without a new Stagehand.
- Updates itself from Cheter0410/stagehand-releases.
