//! Focus and navigation: a pure state machine.
//!
//! Every remote action goes through [`Nav::handle`], which updates focus and
//! returns the side effects to perform. The Slint views only *render* this
//! state, so all D-pad behaviour is defined, and tested, here.

use crate::apps::SystemApp;
use crate::keyboard;
use tvos_app::{step, App, Step};
use tvos_app_files::Files;
use tvos_app_jellyfin::Jellyfin;
use tvos_app_settings::{Settings, CAT_DISPLAY, CAT_NETWORK};
use tvos_ipc::Action;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Splash,
    Home,
    AllApps,
    Settings,
    Player,
    Files,
    /// One setting's options, each with what it does (opened from Settings).
    Choice,
    /// Text entry with the on-screen keyboard (Wi-Fi password).
    Keyboard,
    Jellyfin,
}

impl Screen {
    pub fn index(self) -> i32 {
        match self {
            Screen::Splash => 0,
            Screen::Home => 1,
            Screen::AllApps => 2,
            Screen::Settings => 3,
            Screen::Player => 4,
            Screen::Files => 5,
            Screen::Choice => 6,
            Screen::Keyboard => 7,
            Screen::Jellyfin => 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeZone {
    Top,
    Apps,
}

impl HomeZone {
    pub fn index(self) -> i32 {
        match self {
            HomeZone::Top => 0,
            HomeZone::Apps => 1,
        }
    }
}

pub const TOP_QUICK: usize = 0;
pub const TOP_SETTINGS: usize = 1;
pub const TOP_COUNT: usize = 2;

/// Quick settings layout: two tiles side by side, then a row of buttons:
/// power off, restart and sleep on the left, Settings on the right.
pub const QS_NETWORK: usize = 0;
pub const QS_AUDIO: usize = 1;
pub const QS_POWER_OFF: usize = 2;
pub const QS_RESTART: usize = 3;
pub const QS_SLEEP: usize = 4;
pub const QS_SETTINGS: usize = 5;

pub const ALL_APPS_COLUMNS: usize = 6;

/// Scroll steps of the player's information panel (the panel clamps to
/// its content).
pub const PLAYER_INFO_MAX_SCROLL: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Power,
    /// "Keep this refresh rate?" after switching; reverts on its own.
    ConfirmMode,
    /// Jellyfin: "Sign out?", "Remove this server?".
    JellyfinSignOut,
    JellyfinRemove,
}

/// Buttons of a question about something that can't be undone: the safe one
/// first, and focused.
pub const ASK_CANCEL: usize = 0;
pub const ASK_YES: usize = 1;

/// Confirm dialog buttons. "Go back" is focused first: if the TV shows
/// nothing at the new rate, pressing OK blindly still gets the picture back.
pub const CONFIRM_KEEP: usize = 0;
pub const CONFIRM_REVERT: usize = 1;

/// Power dialog buttons, safe choice first.
pub const POWER_SLEEP: usize = 0;
pub const POWER_RESTART: usize = 1;
pub const POWER_OFF: usize = 2;
/// The last button is Cancel.
pub const POWER_COUNT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialog {
    pub kind: DialogKind,
    pub focus: usize,
}

/// Sizes of the lists the focus moves through. Supplied by the app, since
/// they depend on data (apps installed, network rows, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    /// App tiles on Home, including the trailing "All apps" tile.
    pub home_apps: usize,
    pub all_apps: usize,
    pub settings: tvos_app_settings::Counts,
    pub files: tvos_app_files::Counts,
    pub jellyfin: tvos_app_jellyfin::Counts,
    /// Options on the Choice screen; `false` = unavailable (greyed out,
    /// focus skips it).
    pub choice_enabled: Vec<bool>,
    /// Options of the quick settings' audio output list (`false` =
    /// unavailable), while it is open.
    pub quick_audio: Vec<bool>,
    /// Notifications in the history.
    pub notifications: usize,
    /// Rows of the player's audio and subtitle list.
    pub player_tracks: usize,
    /// The on-screen keyboard's current rows (they change with the page).
    pub keyboard: Vec<Vec<keyboard::Cap>>,
}

/// Side effects requested by navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Focus moved; nothing else to do (UI sounds aren't implemented).
    Moved,
    /// Launch app `i` (index into `apps::ALL`).
    LaunchApp(usize),
    /// What Settings asks for (a row activated, a sub-page closed).
    Settings(tvos_app_settings::Effect),
    /// What Files asks for (an entry opened, back to the parent folder).
    Files(tvos_app_files::Effect),
    /// What Jellyfin asks for (an item opened, a page closed).
    Jellyfin(tvos_app_jellyfin::Effect),
    /// Yes to the question asked.
    Confirmed(DialogKind),
    /// OK on the Audio output tile: open its list of devices.
    QuickAudioOpen,
    /// Option `i` chosen in the quick settings' audio output list.
    QuickAudioChoose(usize),
    /// "Clear all" in the quick settings' notifications.
    ClearNotifications,
    /// Play if paused, pause if playing (OK, the Play/Pause key).
    PlayPause,
    /// The Play key: play (never pauses).
    Play,
    /// The Pause key: pause (never plays).
    Pause,
    Seek(i64),
    StopPlayback,
    Sleep,
    Restart,
    Poweroff,
    /// Show the player controls overlay.
    PlayerControls,
    /// Open the player's audio and subtitle list (the app focuses the
    /// track in use, `open_player_tracks`).
    PlayerTracks,
    /// OK on row `i` of that list.
    PickTrack(usize),
    Volume(i32),
    Mute,
    /// Option `i` chosen on the Choice screen.
    Choose(usize),
    /// Answer to "Keep this refresh rate?" (Back and timeouts mean no).
    ConfirmMode(bool),
    /// OK on on-screen keyboard key (row, col).
    KeyPress(usize, usize),
    /// Back on the keyboard screen: leave without using the text.
    KeyboardCancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nav {
    pub screen: Screen,
    pub quick_open: bool,
    pub dialog: Option<Dialog>,
    pub home_zone: HomeZone,
    pub home_top: usize,
    pub home_app: usize,
    /// Focused tile in the All apps grid.
    pub all_apps: usize,
    pub quick: usize,
    /// The audio output list is open in quick settings, with this option
    /// focused.
    pub quick_audio: Option<usize>,
    /// Focus is in the quick settings' notifications: 0 = "Clear all",
    /// i + 1 = notification i (newest first).
    pub quick_notif: Option<usize>,
    /// The apps' own focus (decision 0018): kept while they are closed, so
    /// Files reopens on the drive last browsed.
    pub settings: Settings,
    pub files: Files,
    pub jellyfin: Jellyfin,
    /// The player's information panel is open, scrolled this many steps.
    pub player_info: bool,
    pub player_info_scroll: usize,
    /// The player's audio and subtitle list is open, this row focused.
    pub player_tracks: Option<usize>,
    /// Focused option on the Choice screen.
    pub choice_focus: usize,
    /// Focused on-screen keyboard key (row, col).
    pub keyboard_focus: (usize, usize),
    /// Screen to return to when leaving Settings or the player.
    back_stack: Vec<Screen>,
}

impl Default for Nav {
    fn default() -> Self {
        Self::new()
    }
}

impl Nav {
    pub fn new() -> Self {
        Self {
            screen: Screen::Splash,
            quick_open: false,
            dialog: None,
            home_zone: HomeZone::Apps,
            home_top: TOP_QUICK,
            home_app: 0,
            all_apps: 0,
            quick: QS_NETWORK,
            quick_audio: None,
            quick_notif: None,
            settings: Settings::default(),
            files: Files::default(),
            jellyfin: Jellyfin::default(),
            player_info: false,
            player_info_scroll: 0,
            player_tracks: None,
            choice_focus: 0,
            keyboard_focus: (1, 0),
            back_stack: Vec::new(),
        }
    }

    /// Boot animation finished.
    pub fn splash_done(&mut self) {
        if self.screen == Screen::Splash {
            self.screen = Screen::Home;
        }
    }

    fn go(&mut self, to: Screen) {
        if self.screen != to {
            self.back_stack.push(self.screen);
            self.screen = to;
        }
    }

    fn go_back(&mut self) {
        self.screen = self.back_stack.pop().unwrap_or(Screen::Home);
    }

    /// The screen Back leads to from here.
    pub fn back_to(&self) -> Screen {
        self.back_stack.last().copied().unwrap_or(Screen::Home)
    }

    /// Home key: back to Home with focus on the apps row, from anywhere.
    pub fn go_home(&mut self) {
        self.back_stack.clear();
        self.quick_open = false;
        self.dialog = None;
        self.screen = Screen::Home;
        self.home_zone = HomeZone::Apps;
    }

    /// Open Settings on `category`, focus in its rows (`clamp` moves it to
    /// the category list if the category has none).
    pub fn open_settings(&mut self, category: usize) {
        self.quick_open = false;
        self.settings.open(category);
        self.go(Screen::Settings);
    }

    /// Bring `app` to the front at its root, over the current screen.
    pub fn launch(&mut self, app: SystemApp) {
        self.quick_open = false;
        match app {
            SystemApp::Files => {
                self.files.launch();
                self.go(Screen::Files);
            }
            SystemApp::Jellyfin => {
                self.jellyfin.launch();
                self.go(Screen::Jellyfin);
            }
            SystemApp::Settings => {
                self.settings.launch();
                self.go(Screen::Settings);
            }
        }
    }

    pub fn open_all_apps(&mut self) {
        self.quick_open = false;
        self.all_apps = 0;
        self.go(Screen::AllApps);
    }

    /// Open the Choice screen with focus on option `focus` (the current one).
    pub fn open_choice(&mut self, focus: usize) {
        self.choice_focus = focus;
        self.go(Screen::Choice);
    }

    /// Open the keyboard screen with focus on the first letter.
    pub fn open_keyboard(&mut self) {
        self.keyboard_focus = (1, 0);
        self.go(Screen::Keyboard);
    }

    /// Leave the keyboard screen (text submitted or cancelled).
    pub fn close_keyboard(&mut self) {
        if self.screen == Screen::Keyboard {
            self.go_back();
        }
    }

    /// Open the player's audio and subtitle list, `focus` focused.
    pub fn open_player_tracks(&mut self, focus: usize) {
        self.player_info = false;
        self.player_tracks = Some(focus);
    }

    pub fn open_player(&mut self) {
        self.quick_open = false;
        self.player_info = false;
        self.player_tracks = None;
        self.go(Screen::Player);
    }

    pub fn leave_player(&mut self) {
        if self.screen == Screen::Player {
            self.go_back();
        }
    }

    /// Open quick settings with focus on the first tile.
    pub fn open_quick(&mut self) {
        self.quick_open = true;
        self.quick = QS_NETWORK;
        self.quick_audio = None;
        self.quick_notif = None;
    }

    /// Open the audio output list in quick settings, focus on `focus`.
    pub fn open_quick_audio(&mut self, focus: usize) {
        self.quick_audio = Some(focus);
    }

    pub fn ask(&mut self, kind: DialogKind) {
        self.dialog = Some(Dialog { kind, focus: ASK_CANCEL });
    }

    pub fn open_power_dialog(&mut self) {
        self.dialog = Some(Dialog { kind: DialogKind::Power, focus: POWER_SLEEP });
    }

    /// Keep focus valid after list sizes change (e.g. a network disappears).
    pub fn clamp(&mut self, c: &Counts) {
        let clamp = |i: &mut usize, len: usize| *i = (*i).min(len.saturating_sub(1));
        clamp(&mut self.home_app, c.home_apps);
        clamp(&mut self.all_apps, c.all_apps);
        self.settings.clamp(&c.settings);
        self.files.clamp(&c.files);
        self.jellyfin.clamp(&c.jellyfin);
    }

    /// Hand `action` to the app in front and turn its steps into effects:
    /// `Exit` closes it, back to where it was opened from.
    fn in_app<A: App>(
        &mut self,
        app: fn(&mut Nav) -> &mut A,
        action: Action,
        counts: &A::Counts,
        wrap: fn(A::Effect) -> Effect,
    ) -> Vec<Effect> {
        let steps = app(self).handle(action, counts);
        steps
            .into_iter()
            .map(|s| match s {
                Step::Moved => Effect::Moved,
                Step::Exit => {
                    self.go_back();
                    Effect::Moved
                }
                Step::Do(e) => wrap(e),
            })
            .collect()
    }

    pub fn handle(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        // Global keys first.
        match action {
            Action::Home => {
                // Leaving the player stops what plays, as Back does.
                let playing = self.screen == Screen::Player;
                self.go_home();
                return vec![if playing { Effect::StopPlayback } else { Effect::Moved }];
            }
            Action::VolumeUp => return vec![Effect::Volume(1)],
            Action::VolumeDown => return vec![Effect::Volume(-1)],
            Action::Mute => return vec![Effect::Mute],
            Action::Power => {
                self.open_power_dialog();
                return vec![Effect::Moved];
            }
            _ => {}
        }
        if self.screen == Screen::Splash {
            return vec![];
        }
        if let Some(d) = self.dialog {
            return self.handle_dialog(d, action);
        }
        if self.quick_open {
            return self.handle_quick(action, c);
        }
        // Menu opens quick settings over any screen except the player,
        // where it opens the audio and subtitle list instead.
        if action == Action::Menu && self.screen != Screen::Player {
            self.open_quick();
            return vec![Effect::Moved];
        }
        match self.screen {
            Screen::Splash => vec![],
            Screen::Home => self.handle_home(action, c),
            Screen::AllApps => self.handle_all_apps(action, c),
            Screen::Settings => self.in_app(|n| &mut n.settings, action, &c.settings, Effect::Settings),
            Screen::Player => self.handle_player(action, c),
            Screen::Files => self.in_app(|n| &mut n.files, action, &c.files, Effect::Files),
            Screen::Jellyfin => self.in_app(|n| &mut n.jellyfin, action, &c.jellyfin, Effect::Jellyfin),
            Screen::Choice => self.handle_choice(action, c),
            Screen::Keyboard => self.handle_keyboard(action, c),
        }
    }

    fn handle_keyboard(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        if c.keyboard.is_empty() {
            return vec![];
        }
        self.keyboard_focus = keyboard::clamp(&c.keyboard, self.keyboard_focus);
        let dir = match action {
            Action::Up => keyboard::Dir::Up,
            Action::Down => keyboard::Dir::Down,
            Action::Left => keyboard::Dir::Left,
            Action::Right => keyboard::Dir::Right,
            Action::Ok => return vec![Effect::KeyPress(self.keyboard_focus.0, self.keyboard_focus.1)],
            Action::Back => {
                self.go_back();
                return vec![Effect::KeyboardCancel];
            }
            _ => return vec![],
        };
        match keyboard::step(&c.keyboard, self.keyboard_focus, dir) {
            Some(f) => {
                self.keyboard_focus = f;
                vec![Effect::Moved]
            }
            None => vec![],
        }
    }

    fn handle_choice(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        match action {
            Action::Up | Action::Down => {
                let d: i64 = if action == Action::Up { -1 } else { 1 };
                // Next available option in that direction; unavailable ones
                // are explained on screen but can't take focus.
                let mut i = self.choice_focus as i64 + d;
                while i >= 0 && (i as usize) < c.choice_enabled.len() {
                    if c.choice_enabled[i as usize] {
                        self.choice_focus = i as usize;
                        return vec![Effect::Moved];
                    }
                    i += d;
                }
                vec![]
            }
            Action::Ok if c.choice_enabled.get(self.choice_focus) == Some(&true) => {
                let i = self.choice_focus;
                self.go_back();
                vec![Effect::Choose(i)]
            }
            Action::Back | Action::Left => {
                self.go_back();
                vec![Effect::Moved]
            }
            _ => vec![],
        }
    }

    fn handle_dialog(&mut self, mut d: Dialog, action: Action) -> Vec<Effect> {
        let len = match d.kind {
            DialogKind::Power => POWER_COUNT,
            DialogKind::ConfirmMode | DialogKind::JellyfinSignOut | DialogKind::JellyfinRemove => 2,
        };
        match action {
            Action::Up | Action::Down => {
                let delta = if action == Action::Up { -1 } else { 1 };
                match step(d.focus, len, delta) {
                    Some(i) => {
                        d.focus = i;
                        self.dialog = Some(d);
                        vec![Effect::Moved]
                    }
                    None => vec![],
                }
            }
            Action::Back => {
                self.dialog = None;
                match d.kind {
                    DialogKind::ConfirmMode => vec![Effect::ConfirmMode(false)],
                    _ => vec![Effect::Moved],
                }
            }
            Action::Ok if d.kind == DialogKind::ConfirmMode => {
                self.dialog = None;
                vec![Effect::ConfirmMode(d.focus == CONFIRM_KEEP)]
            }
            Action::Ok if matches!(d.kind, DialogKind::JellyfinSignOut | DialogKind::JellyfinRemove) => {
                self.dialog = None;
                match d.focus {
                    ASK_YES => vec![Effect::Confirmed(d.kind)],
                    _ => vec![Effect::Moved],
                }
            }
            Action::Ok => {
                self.dialog = None;
                match d.focus {
                    POWER_SLEEP => vec![Effect::Sleep],
                    POWER_RESTART => vec![Effect::Restart],
                    POWER_OFF => vec![Effect::Poweroff],
                    _ => vec![Effect::Moved],
                }
            }
            _ => vec![],
        }
    }

    fn handle_quick(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        if let Some(f) = self.quick_audio {
            return match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    // Unavailable devices (not connected) are skipped.
                    let mut i = f as i64 + d as i64;
                    while i >= 0 && (i as usize) < c.quick_audio.len() && !c.quick_audio[i as usize] {
                        i += d as i64;
                    }
                    if i >= 0 && (i as usize) < c.quick_audio.len() {
                        self.quick_audio = Some(i as usize);
                        vec![Effect::Moved]
                    } else {
                        vec![]
                    }
                }
                Action::Ok if c.quick_audio.get(f) == Some(&true) => {
                    self.quick_audio = None;
                    vec![Effect::QuickAudioChoose(f)]
                }
                Action::Back | Action::Left => {
                    self.quick_audio = None;
                    vec![Effect::Moved]
                }
                Action::Menu => {
                    self.quick_audio = None;
                    self.quick_open = false;
                    vec![Effect::Moved]
                }
                _ => vec![],
            };
        }
        // Between the tiles and the buttons: "Clear all", then the list.
        if let Some(f) = self.quick_notif {
            let n = c.notifications;
            return match action {
                Action::Up if f == 0 => {
                    self.quick_notif = None;
                    self.quick = QS_NETWORK;
                    vec![Effect::Moved]
                }
                Action::Up => {
                    self.quick_notif = Some(f - 1);
                    vec![Effect::Moved]
                }
                Action::Down if f < n => {
                    self.quick_notif = Some(f + 1);
                    vec![Effect::Moved]
                }
                Action::Down => {
                    self.quick_notif = None;
                    self.quick = QS_POWER_OFF;
                    vec![Effect::Moved]
                }
                Action::Ok if f == 0 => {
                    self.quick_notif = None;
                    self.quick = QS_NETWORK;
                    vec![Effect::ClearNotifications]
                }
                Action::Back | Action::Menu => {
                    self.quick_notif = None;
                    self.quick_open = false;
                    vec![Effect::Moved]
                }
                _ => vec![],
            };
        }
        let q = self.quick;
        let into_list = c.notifications > 0;
        match action {
            Action::Down if q < QS_POWER_OFF && into_list => {
                self.quick_notif = Some(0);
                return vec![Effect::Moved];
            }
            Action::Up if q >= QS_POWER_OFF && into_list => {
                self.quick_notif = Some(c.notifications);
                return vec![Effect::Moved];
            }
            _ => {}
        }
        let next = match action {
            Action::Left if q == QS_AUDIO || (QS_POWER_OFF + 1..=QS_SETTINGS).contains(&q) => Some(q - 1),
            Action::Right if q == QS_NETWORK || (QS_POWER_OFF..QS_SETTINGS).contains(&q) => Some(q + 1),
            Action::Up if q >= QS_POWER_OFF => Some(if q == QS_SETTINGS { QS_AUDIO } else { QS_NETWORK }),
            Action::Down if q == QS_NETWORK => Some(QS_POWER_OFF),
            Action::Down if q == QS_AUDIO => Some(QS_SETTINGS),
            _ => None,
        };
        if let Some(n) = next {
            self.quick = n;
            return vec![Effect::Moved];
        }
        match action {
            Action::Back | Action::Menu => {
                self.quick_open = false;
                vec![Effect::Moved]
            }
            Action::Ok => match q {
                QS_NETWORK => {
                    self.open_settings(CAT_NETWORK);
                    vec![Effect::Moved]
                }
                QS_AUDIO => vec![Effect::QuickAudioOpen],
                QS_POWER_OFF => vec![Effect::Poweroff],
                QS_RESTART => vec![Effect::Restart],
                QS_SLEEP => {
                    self.quick_open = false;
                    vec![Effect::Sleep]
                }
                _ => {
                    self.open_settings(CAT_DISPLAY);
                    vec![Effect::Moved]
                }
            },
            _ => vec![],
        }
    }

    fn handle_home(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        use HomeZone::*;
        let moved = vec![Effect::Moved];
        match (self.home_zone, action) {
            (Top, Action::Left | Action::Right) => {
                let d = if action == Action::Left { -1 } else { 1 };
                match step(self.home_top, TOP_COUNT, d) {
                    Some(i) => {
                        self.home_top = i;
                        moved
                    }
                    None => vec![],
                }
            }
            (Top, Action::Down) => {
                self.home_zone = Apps;
                moved
            }
            (Top, Action::Ok) => {
                match self.home_top {
                    TOP_SETTINGS => self.open_settings(CAT_DISPLAY),
                    _ => {
                        self.open_quick();
                    }
                }
                moved
            }
            (Apps, Action::Left | Action::Right) => {
                let d = if action == Action::Left { -1 } else { 1 };
                match step(self.home_app, c.home_apps, d) {
                    Some(i) => {
                        self.home_app = i;
                        moved
                    }
                    None => vec![],
                }
            }
            (Apps, Action::Up) => {
                self.home_zone = Top;
                moved
            }
            (Apps, Action::Ok) => {
                if self.home_app + 1 == c.home_apps {
                    self.open_all_apps();
                    moved
                } else {
                    vec![Effect::LaunchApp(self.home_app)]
                }
            }
            // Back on Home returns focus to the start of the apps row.
            (_, Action::Back) => {
                if self.home_zone == Apps && self.home_app == 0 {
                    vec![]
                } else {
                    self.home_zone = Apps;
                    self.home_app = 0;
                    moved
                }
            }
            _ => vec![],
        }
    }

    fn handle_all_apps(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        let i = self.all_apps;
        let next = match action {
            Action::Back => {
                self.go_back();
                return vec![Effect::Moved];
            }
            Action::Ok if i < c.all_apps => return vec![Effect::LaunchApp(i)],
            Action::Left if !i.is_multiple_of(ALL_APPS_COLUMNS) => Some(i - 1),
            Action::Right if i % ALL_APPS_COLUMNS < ALL_APPS_COLUMNS - 1 && i + 1 < c.all_apps => Some(i + 1),
            Action::Up => i.checked_sub(ALL_APPS_COLUMNS),
            Action::Down if i + ALL_APPS_COLUMNS < c.all_apps => Some(i + ALL_APPS_COLUMNS),
            // Partial last row: land on its last tile.
            Action::Down if (i / ALL_APPS_COLUMNS + 1) * ALL_APPS_COLUMNS < c.all_apps => Some(c.all_apps - 1),
            _ => None,
        };
        match next {
            Some(n) => {
                self.all_apps = n;
                vec![Effect::Moved]
            }
            None => vec![],
        }
    }

    fn handle_player(&mut self, action: Action, c: &Counts) -> Vec<Effect> {
        if let Some(f) = self.player_tracks {
            // The audio and subtitle list: Up/Down choose, OK picks (it
            // stays open), Back closes; play/pause still works.
            match action {
                Action::Up | Action::Down => {
                    let d = if action == Action::Up { -1 } else { 1 };
                    return match step(f, c.player_tracks, d) {
                        Some(i) => {
                            self.player_tracks = Some(i);
                            vec![Effect::Moved]
                        }
                        None => vec![],
                    };
                }
                Action::Ok if f < c.player_tracks => return vec![Effect::PickTrack(f)],
                Action::Back | Action::Menu | Action::Tracks | Action::Left => {
                    self.player_tracks = None;
                    return vec![Effect::Moved];
                }
                Action::PlayPause => return vec![Effect::PlayPause],
                Action::Play => return vec![Effect::Play],
                Action::Pause => return vec![Effect::Pause],
                _ => return vec![],
            }
        }
        if self.player_info {
            // The information panel: Up/Down scroll it, Back closes it
            // (playback goes on); the transport keys still work.
            match action {
                Action::Back | Action::Info => {
                    self.player_info = false;
                    return vec![Effect::Moved];
                }
                Action::Up => {
                    self.player_info_scroll = self.player_info_scroll.saturating_sub(1);
                    return vec![Effect::Moved];
                }
                Action::Down => {
                    self.player_info_scroll = (self.player_info_scroll + 1).min(PLAYER_INFO_MAX_SCROLL);
                    return vec![Effect::Moved];
                }
                _ => {}
            }
        }
        match action {
            Action::Down | Action::Info => {
                self.player_info = true;
                self.player_info_scroll = 0;
                vec![Effect::Moved]
            }
            Action::Back | Action::Stop => vec![Effect::StopPlayback],
            Action::Ok | Action::PlayPause => vec![Effect::PlayPause],
            Action::Play => vec![Effect::Play],
            Action::Pause => vec![Effect::Pause],
            Action::Left | Action::Rewind => vec![Effect::Seek(-10_000)],
            Action::Right | Action::FastForward => vec![Effect::Seek(30_000)],
            Action::Menu | Action::Tracks => vec![Effect::PlayerTracks],
            Action::Up => vec![Effect::PlayerControls],
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tvos_app_settings::CAT_SYSTEM;

    fn counts() -> Counts {
        Counts {
            home_apps: 8,
            all_apps: 14,
            settings: tvos_app_settings::Counts { rows: 5 },
            files: tvos_app_files::Counts { volumes: 2, rows: 3, depth: 0 },
            jellyfin: tvos_app_jellyfin::Counts { place: tvos_app_jellyfin::Place::Library, items: 8 },
            choice_enabled: vec![true, false, true],
            quick_audio: vec![true, true, false, true],
            notifications: 3,
            player_tracks: 4,
            keyboard: keyboard::rows(keyboard::Page::Letters, false),
        }
    }

    fn booted() -> Nav {
        let mut n = Nav::new();
        n.splash_done();
        n
    }

    #[test]
    fn input_is_ignored_during_splash() {
        let mut n = Nav::new();
        assert!(n.handle(Action::Down, &counts()).is_empty());
        assert_eq!(n.screen, Screen::Splash);
    }

    #[test]
    fn home_moves_between_zones() {
        let c = counts();
        let mut n = booted();
        assert_eq!(n.home_zone, HomeZone::Apps);
        n.handle(Action::Up, &c);
        assert_eq!(n.home_zone, HomeZone::Top);
        n.handle(Action::Right, &c);
        assert_eq!(n.home_top, TOP_SETTINGS);
        n.handle(Action::Ok, &c);
        assert_eq!(n.screen, Screen::Settings);
        assert!(n.settings.in_detail);
        n.handle(Action::Back, &c);
        n.handle(Action::Back, &c);
        assert_eq!(n.screen, Screen::Home);
    }

    #[test]
    fn edges_do_not_wrap() {
        let c = counts();
        let mut n = booted();
        assert!(n.handle(Action::Left, &c).is_empty());
        for _ in 0..20 {
            n.handle(Action::Right, &c);
        }
        assert_eq!(n.home_app, 7);
    }

    #[test]
    fn last_home_tile_opens_all_apps_and_back_returns() {
        let c = counts();
        let mut n = booted();
        n.home_app = 7;
        n.handle(Action::Ok, &c);
        assert_eq!(n.screen, Screen::AllApps);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::LaunchApp(0)]);
        n.handle(Action::Back, &c);
        assert_eq!(n.screen, Screen::Home);
    }

    #[test]
    fn all_apps_grid() {
        let c = counts(); // 14 apps: rows of 6, 6, 2
        let mut n = booted();
        n.open_all_apps();
        n.handle(Action::Down, &c);
        n.handle(Action::Right, &c);
        assert_eq!(n.all_apps, 7);
        n.handle(Action::Down, &c);
        assert_eq!(n.all_apps, 13);
        n.handle(Action::Up, &c);
        n.handle(Action::Up, &c);
        assert_eq!(n.all_apps, 1);
        assert!(n.handle(Action::Up, &c).is_empty(), "nothing above the top row");
    }

    #[test]
    fn quick_settings_layout() {
        let c = Counts { notifications: 0, ..counts() };
        let mut n = booted();
        n.handle(Action::Menu, &c);
        assert!(n.quick_open);
        n.handle(Action::Right, &c);
        assert_eq!(n.quick, QS_AUDIO);
        n.handle(Action::Down, &c);
        assert_eq!(n.quick, QS_SETTINGS, "Settings sits under Audio output, on the right");
        assert!(n.handle(Action::Right, &c).is_empty());
        n.handle(Action::Left, &c);
        assert_eq!(n.quick, QS_SLEEP);
        n.handle(Action::Left, &c);
        n.handle(Action::Left, &c);
        assert_eq!(n.quick, QS_POWER_OFF);
        n.handle(Action::Up, &c);
        assert_eq!(n.quick, QS_NETWORK);
        n.handle(Action::Down, &c);
        n.handle(Action::Right, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Restart]);
        n.quick = QS_SLEEP;
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Sleep]);
        assert!(!n.quick_open);
    }

    #[test]
    fn quick_notifications_sit_between_tiles_and_buttons() {
        let c = counts(); // 3 notifications
        let mut n = booted();
        n.handle(Action::Menu, &c);
        n.handle(Action::Down, &c);
        assert_eq!(n.quick_notif, Some(0), "Clear all first");
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        assert_eq!(n.quick_notif, Some(3));
        n.handle(Action::Down, &c);
        assert_eq!((n.quick_notif, n.quick), (None, QS_POWER_OFF));
        n.handle(Action::Up, &c);
        assert_eq!(n.quick_notif, Some(3), "back up into the last one");
        n.quick_notif = Some(0);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::ClearNotifications]);
        assert_eq!((n.quick_notif, n.quick), (None, QS_NETWORK));
        // Without notifications, Down goes straight to the buttons.
        let empty = Counts { notifications: 0, ..counts() };
        n.handle(Action::Down, &empty);
        assert_eq!((n.quick_notif, n.quick), (None, QS_POWER_OFF));
    }

    #[test]
    fn quick_audio_list_skips_unavailable_and_closes_on_choice() {
        let c = counts(); // options: ok, ok, unavailable, ok
        let mut n = booted();
        n.handle(Action::Menu, &c);
        n.handle(Action::Right, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::QuickAudioOpen]);
        n.open_quick_audio(1);
        n.handle(Action::Down, &c);
        assert_eq!(n.quick_audio, Some(3));
        assert!(n.handle(Action::Down, &c).is_empty());
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::QuickAudioChoose(3)]);
        assert_eq!(n.quick_audio, None);
        assert!(n.quick_open, "back to the tiles");
        n.open_quick_audio(0);
        n.handle(Action::Back, &c);
        assert!(n.quick_audio.is_none() && n.quick_open);
    }

    #[test]
    fn player_info_panel_opens_scrolls_and_closes_without_stopping() {
        let c = counts();
        let mut n = booted();
        n.open_player();
        assert_eq!(n.handle(Action::Down, &c), vec![Effect::Moved]);
        assert!(n.player_info);
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        n.handle(Action::Up, &c);
        assert_eq!(n.player_info_scroll, 1);
        // Transport keys still work with the panel open.
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::PlayPause]);
        // Back closes the panel; a second Back stops playback.
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::Moved]);
        assert!(!n.player_info);
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::StopPlayback]);
        // The remote's Info key opens it too.
        n.handle(Action::Info, &c);
        assert!(n.player_info);
    }

    #[test]
    fn player_keys() {
        let c = counts();
        let mut n = booted();
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::LaunchApp(0)]);
        n.open_player();
        assert_eq!(n.handle(Action::Right, &c), vec![Effect::Seek(30_000)]);
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::StopPlayback]);
        n.leave_player();
        assert_eq!(n.screen, Screen::Home);
        // Play plays and Pause pauses; only Play/Pause (and OK) toggle.
        n.open_player();
        assert_eq!(n.handle(Action::Play, &c), vec![Effect::Play]);
        assert_eq!(n.handle(Action::Pause, &c), vec![Effect::Pause]);
        assert_eq!(n.handle(Action::PlayPause, &c), vec![Effect::PlayPause]);
        n.open_player_tracks(0);
        assert_eq!(n.handle(Action::Pause, &c), vec![Effect::Pause]);
        assert_eq!(n.handle(Action::Play, &c), vec![Effect::Play]);
    }

    #[test]
    fn home_from_the_player_stops_playback() {
        let c = counts();
        let mut n = booted();
        n.open_player();
        assert_eq!(n.handle(Action::Home, &c), vec![Effect::StopPlayback]);
        assert_eq!(n.screen, Screen::Home);
        // Elsewhere, Home only goes home.
        n.open_settings(CAT_SYSTEM);
        assert_eq!(n.handle(Action::Home, &c), vec![Effect::Moved]);
    }

    #[test]
    fn home_key_resets_everything() {
        let c = counts();
        let mut n = booted();
        n.open_settings(CAT_SYSTEM);
        n.open_power_dialog();
        n.handle(Action::Home, &c);
        assert_eq!(n.screen, Screen::Home);
        assert!(n.dialog.is_none() && !n.quick_open);
    }

    #[test]
    fn menu_opens_quick_settings_everywhere_but_player() {
        let c = counts();
        let mut n = booted();
        n.open_settings(CAT_DISPLAY);
        n.handle(Action::Menu, &c);
        assert!(n.quick_open);
        n.handle(Action::Back, &c);
        n.open_player();
        assert_eq!(n.handle(Action::Menu, &c), vec![Effect::PlayerTracks]);
        assert!(!n.quick_open);
    }

    #[test]
    fn player_track_list() {
        let c = counts(); // 4 rows
        let mut n = booted();
        n.open_player();
        assert_eq!(n.handle(Action::Tracks, &c), vec![Effect::PlayerTracks]);
        n.open_player_tracks(1);
        n.handle(Action::Down, &c);
        n.handle(Action::Down, &c);
        assert!(n.handle(Action::Down, &c).is_empty(), "last row");
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::PickTrack(3)]);
        assert_eq!(n.player_tracks, Some(3), "stays open on a pick");
        assert_eq!(n.handle(Action::PlayPause, &c), vec![Effect::PlayPause]);
        n.handle(Action::Back, &c);
        assert_eq!(n.player_tracks, None);
        // The list and the information panel replace each other.
        n.handle(Action::Info, &c);
        assert!(n.player_info);
        n.open_player_tracks(0);
        assert!(!n.player_info);
    }

    #[test]
    fn home_key_lands_on_apps_row() {
        let c = counts();
        let mut n = booted();
        n.handle(Action::Up, &c);
        assert_eq!(n.home_zone, HomeZone::Top);
        n.handle(Action::Home, &c);
        assert_eq!(n.home_zone, HomeZone::Apps);
    }

    #[test]
    fn choice_screen_skips_unavailable_options() {
        let c = counts(); // options: available, unavailable, available
        let mut n = booted();
        n.open_settings(CAT_DISPLAY);
        n.open_choice(0);
        assert_eq!(n.screen, Screen::Choice);
        n.handle(Action::Down, &c);
        assert_eq!(n.choice_focus, 2, "the unavailable option is skipped");
        assert!(n.handle(Action::Down, &c).is_empty());
        n.handle(Action::Up, &c);
        assert_eq!(n.choice_focus, 0);
        n.choice_focus = 1; // even if focus lands there somehow, OK does nothing
        assert!(n.handle(Action::Ok, &c).is_empty());
        n.choice_focus = 2;
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Choose(2)]);
        assert_eq!(n.screen, Screen::Settings, "choosing returns to Settings");
        n.open_choice(0);
        n.handle(Action::Back, &c);
        assert_eq!(n.screen, Screen::Settings);
    }

    #[test]
    fn a_question_is_answered_no_unless_yes_is_chosen() {
        let c = counts();
        let mut n = booted();
        for no in [Action::Ok, Action::Back] {
            n.ask(DialogKind::JellyfinSignOut);
            assert_eq!(n.handle(no, &c), vec![Effect::Moved]);
            assert!(n.dialog.is_none());
        }
        n.ask(DialogKind::JellyfinSignOut);
        n.handle(Action::Down, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Confirmed(DialogKind::JellyfinSignOut)]);
    }

    #[test]
    fn confirm_refresh_rate_dialog() {
        let c = counts();
        let mut n = booted();
        n.dialog = Some(Dialog { kind: DialogKind::ConfirmMode, focus: CONFIRM_REVERT });
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::ConfirmMode(false)], "OK on the default goes back");
        n.dialog = Some(Dialog { kind: DialogKind::ConfirmMode, focus: CONFIRM_REVERT });
        n.handle(Action::Up, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::ConfirmMode(true)]);
        n.dialog = Some(Dialog { kind: DialogKind::ConfirmMode, focus: CONFIRM_KEEP });
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::ConfirmMode(false)], "Back never keeps");
    }

    #[test]
    fn keyboard_screen() {
        let c = counts();
        let mut n = booted();
        n.open_settings(CAT_NETWORK);
        n.open_keyboard();
        assert_eq!(n.screen, Screen::Keyboard);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::KeyPress(1, 0)], "starts on 'q'");
        n.handle(Action::Right, &c);
        n.handle(Action::Down, &c);
        assert_eq!(n.keyboard_focus, (2, 1), "'w' down is 's'");
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::KeyboardCancel]);
        assert_eq!(n.screen, Screen::Settings);
    }

    #[test]
    fn apps_launch_at_their_root_and_exit_where_they_were_opened() {
        let c = counts();
        let mut n = booted();
        n.open_all_apps();
        n.launch(SystemApp::Files);
        assert_eq!(n.screen, Screen::Files);
        assert!(!n.files.in_list, "Files starts on the drives");
        // Back at the app's root closes it, back to All apps.
        assert_eq!(n.handle(Action::Back, &c), vec![Effect::Moved]);
        assert_eq!(n.screen, Screen::AllApps);
        n.launch(SystemApp::Settings);
        assert_eq!((n.screen, n.settings.category, n.settings.in_detail), (Screen::Settings, CAT_DISPLAY, true));
        n.handle(Action::Back, &c);
        n.handle(Action::Back, &c);
        assert_eq!(n.screen, Screen::AllApps);
    }

    #[test]
    fn app_effects_reach_the_shell() {
        let c = counts();
        let mut n = booted();
        n.launch(SystemApp::Files);
        n.handle(Action::Right, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Files(tvos_app_files::Effect::Open(0))]);
        n.open_settings(CAT_DISPLAY);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Settings(tvos_app_settings::Effect::Activate { row: 0 })]);
    }

    #[test]
    fn jellyfin_opens_and_comes_back_from_the_keyboard_and_the_player() {
        let c = counts();
        let mut n = booted();
        n.launch(SystemApp::Jellyfin);
        n.handle(Action::Right, &c);
        assert_eq!(n.handle(Action::Ok, &c), vec![Effect::Jellyfin(tvos_app_jellyfin::Effect::Open(0))]);
        n.open_keyboard();
        n.handle(Action::Back, &c);
        assert_eq!(n.screen, Screen::Jellyfin);
        n.open_player();
        n.leave_player();
        assert_eq!((n.screen, n.jellyfin.in_content), (Screen::Jellyfin, true));
        n.handle(Action::Back, &c);
        n.handle(Action::Back, &c);
        assert_eq!(n.screen, Screen::Home);
    }

    #[test]
    fn back_to_names_where_back_goes() {
        let c = counts();
        let mut n = booted();
        n.open_all_apps();
        n.launch(SystemApp::Settings);
        assert_eq!(n.back_to(), Screen::AllApps);
        n.launch(SystemApp::Files); // Settings > Apps > Files > Open
        assert_eq!(n.back_to(), Screen::Settings);
        n.handle(Action::Back, &c);
        assert_eq!((n.screen, n.back_to()), (Screen::Settings, Screen::AllApps));
        n.handle(Action::Home, &c);
        assert_eq!(n.back_to(), Screen::Home);
    }

    #[test]
    fn files_keeps_the_drive_last_browsed() {
        let c = counts();
        let mut n = booted();
        n.launch(SystemApp::Files);
        n.handle(Action::Down, &c);
        n.handle(Action::Back, &c);
        n.launch(SystemApp::Files);
        assert_eq!(n.files.volume, 1);
    }

    #[test]
    fn clamp_reaches_the_apps() {
        let mut c = counts();
        let mut n = booted();
        n.open_settings(CAT_NETWORK);
        n.settings.row = 4;
        c.settings.rows = 2;
        n.files.volume = 1;
        c.files.volumes = 1;
        n.clamp(&c);
        assert_eq!((n.settings.row, n.files.volume), (1, 0));
    }
}
