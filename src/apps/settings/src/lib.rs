//! Settings: the system app that configures the box.
//!
//! Categories on the left, the open category's rows on the right; some rows
//! open a sub-page in place (an audio device, an app). This crate holds the
//! categories and how focus moves through them ([`Settings`]), and the names
//! Settings gives things (`labels`). The rows themselves come from the
//! shell, which holds the state they show (display, services, the settings
//! store) and does what OK on them means.

pub mod labels;

use tvos_app::{step, App, Icon, Manifest, Origin, Step};
use tvos_ipc::Action;

pub const MANIFEST: Manifest = Manifest {
    id: "tvos.settings",
    name: "Settings",
    summary: "Network, picture, sound, accessories and everything else about this box.",
    icon: Icon::Gear,
    // Graphite: settings are the system's own, and look it.
    color: 0x3A404A,
    origin: Origin::System,
    version: env!("CARGO_PKG_VERSION"),
};

/// Categories, in the order of the navigation list.
pub const CAT_NETWORK: usize = 0;
pub const CAT_DISPLAY: usize = 1;
pub const CAT_SOUND: usize = 2;
pub const CAT_REMOTES: usize = 3;
pub const CAT_APPS: usize = 4;
pub const CAT_ACCESSIBILITY: usize = 5;
pub const CAT_SYSTEM: usize = 6;
pub const CAT_DIAGNOSTICS: usize = 7;
pub const CAT_COUNT: usize = 8;

/// Each category's name and icon (a design system icon's name).
pub const CATEGORIES: [(&str, &str); CAT_COUNT] = [
    ("Network & internet", "wifi"),
    ("Display", "monitor"),
    ("Sound", "volume"),
    ("Bluetooth & accessories", "bluetooth"),
    ("Apps", "grid"),
    ("Accessibility", "accessibility"),
    ("System", "info"),
    ("Diagnostics", "activity"),
];

/// Sizes of what Settings shows right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Focusable rows in the open category's detail pane (or sub-page).
    pub rows: usize,
}

/// What Settings asks of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// OK on row `row` of the open category or sub-page.
    Activate { row: usize },
    /// Back on a sub-page: the category's own rows are shown again.
    CloseSubPage,
}

/// Focus in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Category focused (and shown) in the navigation list.
    pub category: usize,
    /// Row focused in the detail pane.
    pub row: usize,
    /// Focus is in the detail pane (else in the navigation list).
    pub in_detail: bool,
    /// A sub-page of the category is open in the detail pane, opened from
    /// this row of the category.
    pub sub: Option<usize>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { category: CAT_DISPLAY, row: 0, in_detail: false, sub: None }
    }
}

impl Settings {
    /// Open on `category`, focus in its rows (`clamp` moves it to the
    /// category list if the category has none).
    pub fn open(&mut self, category: usize) {
        self.category = category.min(CAT_COUNT - 1);
        self.row = 0;
        self.sub = None;
        self.in_detail = true;
    }

    /// Open a sub-page from the focused row; its rows are counted in
    /// `Counts::rows` from now on.
    pub fn open_sub_page(&mut self) {
        self.sub = Some(self.row);
        self.row = 0;
    }

    /// Close the sub-page (its subject went away), focus back on the row
    /// that opened it.
    pub fn close_sub_page(&mut self) {
        self.row = self.sub.take().unwrap_or(0);
    }
}

impl App for Settings {
    const MANIFEST: Manifest = MANIFEST;
    type Counts = Counts;
    type Effect = Effect;

    /// From Home or All apps, Settings opens on Display, the first thing
    /// most people come to change.
    fn launch(&mut self) {
        self.open(CAT_DISPLAY);
    }

    fn handle(&mut self, action: Action, c: &Counts) -> Vec<Step<Effect>> {
        let moved = vec![Step::Moved];
        if !self.in_detail {
            return match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    match step(self.category, CAT_COUNT, d) {
                        Some(i) => {
                            self.category = i;
                            self.row = 0;
                            moved
                        }
                        None => vec![],
                    }
                }
                Action::Right | Action::Ok if c.rows > 0 => {
                    self.in_detail = true;
                    self.row = 0;
                    moved
                }
                Action::Back => vec![Step::Exit],
                _ => vec![],
            };
        }
        match action {
            Action::Up | Action::Down => {
                let d = if action == Action::Up { -1 } else { 1 };
                match step(self.row, c.rows, d) {
                    Some(i) => {
                        self.row = i;
                        moved
                    }
                    None => vec![],
                }
            }
            Action::Left | Action::Back if self.sub.is_some() => {
                self.close_sub_page();
                vec![Step::Do(Effect::CloseSubPage)]
            }
            Action::Left | Action::Back => {
                self.in_detail = false;
                moved
            }
            Action::Ok => vec![Step::Do(Effect::Activate { row: self.row })],
            _ => vec![],
        }
    }

    fn clamp(&mut self, c: &Counts) {
        self.row = self.row.min(c.rows.saturating_sub(1));
        if self.in_detail && c.rows == 0 {
            self.in_detail = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts() -> Counts {
        Counts { rows: 5 }
    }

    #[test]
    fn manifest_is_a_system_app() {
        assert_eq!(MANIFEST.id, "tvos.settings");
        assert_eq!(MANIFEST.origin, Origin::System);
        assert_eq!(Settings::MANIFEST, MANIFEST);
    }

    #[test]
    fn launch_opens_display_in_the_rows() {
        let mut s = Settings { category: CAT_SYSTEM, ..Default::default() };
        s.launch();
        assert_eq!((s.category, s.row, s.in_detail, s.sub), (CAT_DISPLAY, 0, true, None));
    }

    #[test]
    fn apps_sits_after_accessories() {
        assert_eq!(CATEGORIES[CAT_APPS].0, "Apps");
        assert_eq!(CATEGORIES[CAT_REMOTES].0, "Bluetooth & accessories");
        assert_eq!(CATEGORIES.len(), CAT_COUNT);
    }

    #[test]
    fn category_without_rows_stays_in_nav() {
        let mut c = counts();
        let mut s = Settings::default();
        s.open(CAT_NETWORK);
        assert!(s.in_detail);
        s.handle(Action::Left, &c);
        s.handle(Action::Down, &c); // Display
        s.handle(Action::Down, &c); // Sound
        s.handle(Action::Down, &c); // Bluetooth
        c.rows = 0; // counted for the category now in focus
        assert!(s.handle(Action::Right, &c).is_empty());
        assert!(!s.in_detail);
        // Opened straight on a category without rows: clamp hands focus to
        // the category list.
        s.open(CAT_ACCESSIBILITY);
        s.clamp(&c);
        assert!(!s.in_detail);
    }

    #[test]
    fn back_from_a_sub_page_returns_to_its_row() {
        let c = counts();
        let mut s = Settings::default();
        s.open(CAT_SOUND);
        s.handle(Action::Down, &c);
        s.handle(Action::Down, &c);
        s.open_sub_page();
        assert_eq!((s.row, s.sub), (0, Some(2)));
        assert_eq!(s.handle(Action::Back, &c), vec![Step::Do(Effect::CloseSubPage)]);
        assert_eq!((s.row, s.sub, s.in_detail), (2, None, true));
        // A second Back leaves the detail pane, a third leaves Settings.
        s.handle(Action::Back, &c);
        assert!(!s.in_detail);
        assert_eq!(s.handle(Action::Back, &c), vec![Step::Exit]);
    }

    #[test]
    fn ok_activates_the_focused_row() {
        let c = counts();
        let mut s = Settings::default();
        s.open(CAT_DISPLAY);
        s.handle(Action::Down, &c);
        s.handle(Action::Down, &c);
        assert_eq!(s.handle(Action::Ok, &c), vec![Step::Do(Effect::Activate { row: 2 })]);
    }

    #[test]
    fn clamp_after_rows_shrink() {
        let mut s = Settings::default();
        s.open(CAT_NETWORK);
        s.row = 4;
        s.clamp(&Counts { rows: 2 });
        assert_eq!(s.row, 1);
    }

    #[test]
    fn last_category_is_the_edge() {
        let c = counts();
        let mut s = Settings { category: CAT_DIAGNOSTICS, ..Default::default() };
        assert!(s.handle(Action::Down, &c).is_empty());
    }
}
