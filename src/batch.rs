//! "Update all": the apps with an update one after another, Showtime Suite itself
//! last. Only the order and what came of each app; the work is done by the window.

use crate::catalog::AppDef;
use crate::github::{Asset, Release};
use serde::{Deserialize, Serialize};

/// One update to do.
#[derive(Clone, Debug)]
pub struct Item {
    pub def: AppDef,
    pub release: Release,
    pub asset: Asset,
}

/// What came of it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Outcome {
    Updated,
    /// Skipped: it was running.
    Running,
    Failed(String),
    /// Stopped before its turn.
    NotStarted,
}

/// A line of the summary.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Line {
    pub name: String,
    pub version: String,
    pub outcome: Outcome,
}

impl Line {
    pub fn new(item: &Item, outcome: Outcome) -> Self {
        Line {
            name: item.def.name.clone(),
            version: item.release.version.clone(),
            outcome,
        }
    }

    pub fn text(&self) -> String {
        let n = &self.name;
        match &self.outcome {
            Outcome::Updated => format!("{n}: updated to {}", self.version),
            Outcome::Running => format!("{n}: not updated, it is running"),
            Outcome::Failed(e) => format!("{n}: failed. {e}"),
            Outcome::NotStarted => format!("{n}: not started"),
        }
    }
}

/// The summary in a few words.
pub fn title(lines: &[Line]) -> String {
    let count = |f: fn(&Outcome) -> bool| lines.iter().filter(|l| f(&l.outcome)).count();
    let parts: Vec<String> = [
        (count(|o| *o == Outcome::Updated), "updated"),
        (count(|o| *o == Outcome::Running), "skipped"),
        (count(|o| matches!(o, Outcome::Failed(_))), "failed"),
        (count(|o| *o == Outcome::NotStarted), "not started"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, w)| format!("{n} {w}"))
    .collect();
    format!("Update all: {}", parts.join(", "))
}

/// A summary kept over the restart when Showtime Suite updates itself.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Pending {
    pub lines: Vec<Line>,
    /// The Showtime Suite version that was being installed.
    pub version: String,
}

impl Pending {
    /// The full summary, seen from the Showtime Suite running now (`version`).
    pub fn lines(self, version: &str) -> Vec<Line> {
        let outcome = if crate::github::is_newer(&self.version, version) {
            Outcome::Failed("The update did not finish.".into())
        } else {
            Outcome::Updated
        };
        let mut v = self.lines;
        v.push(Line {
            name: "Showtime Suite".into(),
            version: self.version,
            outcome,
        });
        v
    }
}

/// A run of "Update all". The first item left is the one being updated.
pub struct Batch {
    left: std::collections::VecDeque<Item>,
    total: usize,
    stop: bool,
    pub lines: Vec<Line>,
}

impl Batch {
    pub fn new(items: Vec<Item>) -> Self {
        Batch {
            total: items.len(),
            left: items.into(),
            stop: false,
            lines: Vec::new(),
        }
    }

    /// The update being done; none when all are through.
    pub fn current(&self) -> Option<&Item> {
        self.left.front()
    }

    /// Waiting for its turn (not the current one).
    pub fn waits(&self, id: &str) -> bool {
        !self.stop && self.left.iter().skip(1).any(|i| i.def.id == id)
    }

    /// "2 of 4"
    pub fn place(&self) -> String {
        format!("{} of {}", self.lines.len() + 1, self.total)
    }

    pub fn total(&self) -> usize {
        self.total
    }

    /// Finish the current app, then no more.
    pub fn stop(&mut self) {
        self.stop = true;
    }

    pub fn stopping(&self) -> bool {
        self.stop
    }

    /// The current update is through. Whatever came of it, the next one follows,
    /// unless it was stopped.
    pub fn finish(&mut self, outcome: Outcome) {
        if let Some(i) = self.left.pop_front() {
            self.lines.push(Line::new(&i, outcome));
        }
        if self.stop {
            for i in self.left.drain(..) {
                self.lines.push(Line::new(&i, Outcome::NotStarted));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> Item {
        let def = crate::catalog::Catalog::built_in().apps[0].clone();
        Item {
            def: AppDef {
                id: name.into(),
                name: name.into(),
                ..def
            },
            release: Release {
                version: "2.0.0".into(),
                ..Release::default()
            },
            asset: Asset {
                name: String::new(),
                url: String::new(),
                size: 0,
                sha256: None,
            },
        }
    }

    #[test]
    fn one_after_another_and_a_failure_does_not_end_it() {
        let mut b = Batch::new(vec![item("a"), item("b"), item("c")]);
        assert_eq!(b.place(), "1 of 3");
        assert!(!b.waits("a") && b.waits("b") && b.waits("c"));
        b.finish(Outcome::Failed("no".into()));
        assert_eq!(b.current().map(|i| i.def.id.as_str()), Some("b"));
        assert_eq!(b.place(), "2 of 3");
        b.finish(Outcome::Running);
        b.finish(Outcome::Updated);
        assert!(b.current().is_none());
        assert_eq!(
            title(&b.lines),
            "Update all: 1 updated, 1 skipped, 1 failed"
        );
        assert_eq!(b.lines[1].text(), "b: not updated, it is running");
    }

    #[test]
    fn stopping_finishes_the_current_one_only() {
        let mut b = Batch::new(vec![item("a"), item("b"), item("c")]);
        b.stop();
        assert!(b.current().is_some() && !b.waits("b"));
        b.finish(Outcome::Updated);
        assert!(b.current().is_none());
        assert_eq!(title(&b.lines), "Update all: 1 updated, 2 not started");
    }

    #[test]
    fn the_summary_survives_the_own_restart() {
        let p = Pending {
            lines: vec![Line::new(&item("a"), Outcome::Updated)],
            version: "1.2.0".into(),
        };
        let now = p.clone().lines("1.2.0");
        assert_eq!(now[1].text(), "Showtime Suite: updated to 1.2.0");
        assert!(matches!(p.lines("1.1.3")[1].outcome, Outcome::Failed(_)));
    }
}
