//! The application API: what the shell knows about an app and how it runs
//! one (decision 0018).
//!
//! An app is a [`Manifest`] (who it is, how its tile looks, where it comes
//! from) and an [`App`]: a pure state machine that owns the app's focus and
//! answers remote actions with [`Step`]s. The shell draws the app and does
//! what its steps ask (services, playback, other screens); the app never
//! touches the display, input devices or services itself, so everything it
//! decides is unit-tested without a window.
//!
//! Only system apps exist so far. They are compiled into the shell and
//! dispatched statically; third-party apps will need their own process
//! and an IPC form of this API, decided when they come.

use tvos_ipc::Action;

/// Who an app is and how it is shown. A `const` for system apps: the
/// catalog costs nothing at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Manifest {
    /// Stable identifier, reverse-DNS style (`tvos.files`). Settings and
    /// logs refer to apps by it; it never changes once shipped.
    pub id: &'static str,
    /// Name under the tile and in Settings > Apps.
    pub name: &'static str,
    /// What the app is for, one sentence (Settings > Apps).
    pub summary: &'static str,
    pub icon: Icon,
    /// Tile colour, 0xRRGGBB. The icon is drawn white on it, so it must
    /// keep at least 3:1 contrast with white.
    pub color: u32,
    pub origin: Origin,
    pub version: &'static str,
}

/// Where an app comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Part of TV OS: built into the shell, updated with the system, can't
    /// be removed.
    System,
}

impl Origin {
    /// Short form, as a row's value.
    pub fn label(self) -> &'static str {
        match self {
            Origin::System => "System app",
        }
    }

    /// What it means for the user.
    pub fn description(self) -> &'static str {
        match self {
            Origin::System => "Built into TV OS. It is updated with the system and can't be removed.",
        }
    }
}

/// Icons an app tile can use: outlines from the design system's set, so
/// every tile reads as part of the same family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Folder,
    Gear,
    Jellyfin,
}

/// What an app tells the shell after a remote action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step<E> {
    /// Focus moved inside the app: draw it again.
    Moved,
    /// Back at the app's root: close it, back to where it was opened from.
    Exit,
    /// Something only the shell can do (a service, playback, another
    /// screen), described by the app's own type.
    Do(E),
}

/// An app's behaviour. The shell routes every remote action to the app in
/// front, except the global keys (Home, Power, volume, and Menu for quick
/// settings), which never reach it.
pub trait App {
    const MANIFEST: Manifest;
    /// Sizes of the lists the app's focus moves through. They depend on
    /// data the shell holds (drives, rows), so the shell supplies them.
    type Counts;
    /// Requests the app makes of the shell.
    type Effect;

    /// Opened from Home or All apps: start at the app's root.
    fn launch(&mut self);
    /// One remote action while the app is in front.
    fn handle(&mut self, action: Action, counts: &Self::Counts) -> Vec<Step<Self::Effect>>;
    /// Keep focus valid after the lists change size (a drive goes away).
    fn clamp(&mut self, counts: &Self::Counts);
}

/// A list index moved by `delta`, or `None` at either end: focus never
/// wraps on a TV (the edge is where the user expects it to stop).
pub fn step(index: usize, len: usize, delta: i32) -> Option<usize> {
    let next = index as i64 + delta as i64;
    (next >= 0 && (next as usize) < len).then_some(next as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_stops_at_the_edges() {
        assert_eq!(step(0, 3, -1), None);
        assert_eq!(step(0, 3, 1), Some(1));
        assert_eq!(step(2, 3, 1), None);
        assert_eq!(step(0, 0, 1), None);
    }

    #[test]
    fn origin_says_where_an_app_comes_from() {
        assert_eq!(Origin::System.label(), "System app");
        assert!(Origin::System.description().contains("Built into TV OS"));
    }
}
