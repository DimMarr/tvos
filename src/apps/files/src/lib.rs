//! Files: the system app that browses the USB drives devd reports.
//!
//! Two panes: the drives on the left, the open folder's entries on the
//! right. This crate holds what Files shows (`listing`) and how focus moves
//! through it ([`Files`]); the shell draws it, loads folders and plays what
//! it opens.

pub mod listing;

use tvos_app::{step, App, Icon, Manifest, Origin, Step};
use tvos_ipc::Action;

pub const MANIFEST: Manifest = Manifest {
    id: "tvos.files",
    name: "Files",
    summary: "Browse the USB drives you plug in, and play the videos and music on them.",
    icon: Icon::Folder,
    // Green; white on it reads at 5:1.
    color: 0x1E7A50,
    origin: Origin::System,
    version: env!("CARGO_PKG_VERSION"),
};

/// Sizes of what Files shows right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Drives in the left pane.
    pub volumes: usize,
    /// Entries in the open folder.
    pub rows: usize,
    /// How deep the open folder is below the drive's root (0 = root).
    pub depth: usize,
}

/// What Files asks of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// OK on entry `i` of the open folder: enter it, or play it.
    Open(usize),
    /// Back inside a folder: go to its parent.
    Parent,
}

/// Focus in Files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    /// Drive focused in the left pane.
    pub volume: usize,
    /// Focus is in the folder listing (else on the drives).
    pub in_list: bool,
    /// Entry focused in the listing.
    pub row: usize,
}

impl App for Files {
    const MANIFEST: Manifest = MANIFEST;
    type Counts = Counts;
    type Effect = Effect;

    /// Focus starts on the drives; the drive last browsed stays focused.
    fn launch(&mut self) {
        self.in_list = false;
    }

    fn handle(&mut self, action: Action, c: &Counts) -> Vec<Step<Effect>> {
        let moved = vec![Step::Moved];
        if !self.in_list {
            return match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    match step(self.volume, c.volumes, d) {
                        Some(i) => {
                            self.volume = i;
                            self.row = 0;
                            moved
                        }
                        None => vec![],
                    }
                }
                Action::Right | Action::Ok if c.volumes > 0 && (c.rows > 0 || c.depth > 0) => {
                    self.in_list = true;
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
            Action::Ok if c.rows > 0 => vec![Step::Do(Effect::Open(self.row))],
            Action::Back if c.depth > 0 => vec![Step::Do(Effect::Parent)],
            Action::Left | Action::Back => {
                self.in_list = false;
                moved
            }
            _ => vec![],
        }
    }

    fn clamp(&mut self, c: &Counts) {
        self.volume = self.volume.min(c.volumes.saturating_sub(1));
        self.row = self.row.min(c.rows.saturating_sub(1));
        // An empty sub-folder keeps focus in the listing so Back reaches the
        // parent; an empty drive root (or no drive) hands it to the drives.
        if self.in_list && (c.volumes == 0 || (c.rows == 0 && c.depth == 0)) {
            self.in_list = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts() -> Counts {
        Counts { volumes: 2, rows: 3, depth: 0 }
    }

    #[test]
    fn manifest_is_a_system_app_with_its_own_colour() {
        assert_eq!(MANIFEST.id, "tvos.files");
        assert_eq!(MANIFEST.origin, Origin::System);
        assert_eq!(Files::MANIFEST, MANIFEST);
    }

    #[test]
    fn drives_then_listing() {
        let mut c = counts();
        let mut f = Files::default();
        f.launch();
        assert!(!f.in_list);
        f.handle(Action::Down, &c);
        assert_eq!(f.volume, 1);
        assert!(f.handle(Action::Down, &c).is_empty(), "no wrap past the last drive");
        f.handle(Action::Right, &c);
        assert!(f.in_list);
        f.handle(Action::Down, &c);
        f.handle(Action::Down, &c);
        assert_eq!(f.handle(Action::Ok, &c), vec![Step::Do(Effect::Open(2))]);
        // Inside a folder, Back goes to the parent; Left always to the drives.
        c.depth = 1;
        assert_eq!(f.handle(Action::Back, &c), vec![Step::Do(Effect::Parent)]);
        f.handle(Action::Left, &c);
        assert!(!f.in_list);
        assert_eq!(f.handle(Action::Back, &c), vec![Step::Exit], "Back on the drives leaves Files");
    }

    #[test]
    fn empty_states() {
        let mut c = counts();
        let mut f = Files::default();
        c.rows = 0;
        assert!(f.handle(Action::Ok, &c).is_empty(), "empty drive root can't be entered");
        // Empty sub-folder: focus stays in the listing, Back leaves it.
        c.depth = 1;
        f.in_list = true;
        f.clamp(&c);
        assert!(f.in_list);
        assert!(f.handle(Action::Ok, &c).is_empty());
        assert_eq!(f.handle(Action::Back, &c), vec![Step::Do(Effect::Parent)]);
        // The drive goes away: focus returns to the (empty) drive list.
        c.volumes = 0;
        f.clamp(&c);
        assert!(!f.in_list);
        assert!(f.handle(Action::Right, &c).is_empty());
    }
}
