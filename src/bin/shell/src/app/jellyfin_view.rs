//! Jellyfin: the server's data behind the app's focus rules
//! (`tvos_app_jellyfin`), and what is told to the server while a title from
//! it plays. Every request runs on a worker thread; answers to a question
//! that is no longer asked (another user, another page) are dropped.

use super::*;
use crate::PosterTile;
use slint::{Rgb8Pixel, SharedPixelBuffer};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use tvos_app_jellyfin::api::{self, Api, Item, Items, Kind, PublicUser, Report, Server, Session, User};
use tvos_app_jellyfin::{Place, COLUMNS, SECTIONS, SECTION_ACCOUNT, SECTION_FILMS, SECTION_SEARCH, SECTION_SHOWS};
use tvos_http::{Client, Error};

/// Geometry of ui/jellyfin.slint: list rows and poster rows, and how much
/// shows above and below.
const ROW: f32 = 96.0;
const POSTER_ROW: f32 = 452.0;
const LIST_TOP: [f32; 4] = [370.0, 170.0, 430.0, 370.0];
/// Under the search bar.
const SEARCH_LIST_TOP: f32 = 280.0;
/// Under a code.
const CODE_LIST_TOP: f32 = 700.0;
const SETUP_ROW: f32 = 120.0;
/// Posters are kept at the size they are drawn at.
const POSTER: (u32, u32) = (320, 480);
/// About 460 kB each.
const POSTERS_KEPT: usize = 80;
/// Posters asked for and not loaded yet, newest first; more are forgotten
/// (asked again if they come back on screen).
const POSTERS_QUEUED: usize = 40;
const POSTER_WORKERS: usize = 3;
/// Memory one picture may take while decoding.
const MAX_DECODE_BYTES: u64 = 48 << 20;
/// How often the server is asked whether the code was entered, and how long.
const CODE_POLL: Duration = Duration::from_secs(2);
const CODE_LIFE: Duration = Duration::from_secs(600);
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// Films or shows, loaded a page at a time.
#[derive(Default)]
struct Library {
    items: Vec<Item>,
    /// Where the next page starts; None before the first.
    next: Option<usize>,
    total: usize,
    loading: bool,
    error: Option<String>,
}

/// A film, show, season or episode opened over the library.
struct Page {
    item: Item,
    /// The show a season is of.
    series: String,
    children: Vec<Item>,
    loading: bool,
    error: Option<String>,
}

impl Page {
    fn playable(&self) -> bool {
        matches!(self.item.kind, Kind::Movie | Kind::Episode)
    }
}

struct PosterJob {
    epoch: u64,
    api: Api,
    id: String,
}

type PosterQueue = Arc<(Mutex<Vec<PosterJob>>, Condvar)>;

/// A title of the server being played.
struct Playing {
    api: Api,
    id: String,
    /// Names this playback to the server.
    session: String,
    started: bool,
    /// Where it resumes, until the player is there: a position reported
    /// before that would lose the place.
    resume_ms: Option<u64>,
    reported: Instant,
}

struct Told {
    api: Api,
    what: Report,
    id: String,
    session: String,
    position_ms: u64,
    paused: bool,
}

/// What is over the app's pages, the last one in front.
enum Over {
    Servers,
    /// A server to add, the one in use untouched until it answers.
    Add,
    Code(Code),
}

/// A code on screen. Dropping it stops the thread that waits for it.
struct Code {
    text: String,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Code {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// A row of a list.
#[derive(Default)]
struct Row {
    label: String,
    value: String,
    description: String,
    icon: &'static str,
    open: Open,
}

/// What OK does on a row of the setup.
#[derive(Default, Clone)]
enum Open {
    #[default]
    Nothing,
    /// Ask the server for its users again.
    Retry,
    Address,
    Connect(String),
    User(PublicUser),
    Code,
    Name,
    Servers,
    /// Use this one of the others.
    Switch(usize),
    Add,
    Remove,
    Close,
}

pub(super) struct JellyfinView {
    path: PathBuf,
    session: Session,
    http: Client,
    /// Bumped when the server, the user or what is open changes: answers
    /// to older requests are dropped.
    epoch: u64,
    /// A request of the setup is in flight.
    busy: bool,
    error: Option<String>,
    users: Vec<PublicUser>,
    /// They couldn't be loaded.
    users_failed: bool,
    /// What was searched, the films and the shows, as the sections are.
    libraries: [Library; 3],
    /// What is searched; empty before the first search.
    query: String,
    /// Counts the searches: answers to an older one are dropped.
    searches: u64,
    pages: Vec<Page>,
    posters: HashMap<String, Option<slint::Image>>,
    /// Their ids, oldest used first.
    poster_order: VecDeque<String>,
    queue: Option<PosterQueue>,
    scroll: f32,
    /// The user name and address last typed, to correct rather than type
    /// again.
    typed_user: String,
    typed_server: String,
    /// The server offers sign-in with a code.
    codes: bool,
    over: Vec<Over>,
    /// Counts the addresses tried: the answer of an older one is dropped.
    attempt: u64,
    playing: Option<Playing>,
    tell: Option<Sender<Told>>,
    pub(super) m_tiles: Rc<VecModel<PosterTile>>,
    pub(super) m_rows: Rc<VecModel<SettingRow>>,
}

impl JellyfinView {
    pub(super) fn new() -> Self {
        let path = tvos_settings::data_dir().join("jellyfin.json");
        Self {
            session: Session::load(&path),
            path,
            http: Client::default(),
            epoch: 0,
            busy: false,
            error: None,
            users: Vec::new(),
            users_failed: false,
            libraries: Default::default(),
            query: String::new(),
            searches: 0,
            pages: Vec::new(),
            posters: HashMap::new(),
            poster_order: VecDeque::new(),
            queue: None,
            scroll: 0.0,
            typed_user: String::new(),
            typed_server: String::new(),
            codes: false,
            over: Vec::new(),
            attempt: 0,
            playing: None,
            tell: None,
            m_tiles: Rc::new(VecModel::default()),
            m_rows: Rc::new(VecModel::default()),
        }
    }

    fn api(&self) -> Option<Api> {
        let s = self.session.server.as_ref()?;
        Some(Api::new(self.http.clone(), &s.url, &self.session.device_id, self.session.user.clone()))
    }

    fn place(&self) -> Place {
        if !self.over.is_empty() {
            Place::Over
        } else if self.session.server.is_none() || self.session.user.is_none() {
            Place::Setup
        } else if self.pages.is_empty() {
            Place::Library
        } else {
            Place::Page
        }
    }

    fn code(&self) -> Option<&Code> {
        match self.over.last() {
            Some(Over::Code(c)) => Some(c),
            _ => None,
        }
    }

    /// An address is asked for: the first server, or one to add.
    fn addressing(&self) -> bool {
        match self.over.last() {
            Some(o) => matches!(o, Over::Add),
            None => self.session.server.is_none(),
        }
    }

    /// Nothing of the last server or user is shown any more.
    fn forget(&mut self) {
        self.epoch += 1;
        self.busy = false;
        self.error = None;
        self.users.clear();
        self.users_failed = false;
        self.codes = false;
        self.over.clear();
        self.attempt += 1;
        self.libraries = Default::default();
        self.query.clear();
        self.pages.clear();
        self.posters.clear();
        self.poster_order.clear();
        self.scroll = 0.0;
    }
}

/// What to check when a certificate is refused. Never plain HTTP: the
/// password would go in the clear.
const CERTIFICATE: &str = "Check this device's date and time, and the server's certificate.";

/// What went wrong, for the user.
fn explain(e: &Error) -> String {
    match e {
        Error::Status(401 | 403) => "The server refused access. Sign in again.".into(),
        Error::Status(s) => format!("The server answered with error {s}."),
        Error::Certificate => format!("The server's certificate isn't accepted. {CERTIFICATE}"),
        Error::Network(m) => format!("The server can't be reached: {m}."),
        Error::TooLarge => "The server's answer is too large.".into(),
    }
}

/// No server to use at the address typed.
fn not_found(typed: &str, e: &Error) -> String {
    if *e == Error::Certificate {
        return format!("{typed} answers, but its certificate isn't accepted. {CERTIFICATE}");
    }
    let why = match e {
        Error::Network(_) => "Check the address, and that the server is on.".to_string(),
        e => format!("{e}."),
    };
    let local = api::candidates(typed).len() > 1 || typed.to_ascii_lowercase().starts_with("http");
    let http = if local { "" } else { " If it has no HTTPS, type http:// first." };
    format!("No Jellyfin server answers at {typed}. {why}{http}")
}

fn minutes(ms: u64) -> String {
    let m = (ms + 30_000) / 60_000;
    if m >= 60 { format!("{} h {:02} min", m / 60, m % 60) } else { format!("{} min", m.max(1)) }
}

fn plural(n: u32, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

/// "S1 · E2 · Name" of an episode, else its name.
fn full_name(i: &Item) -> String {
    match (i.kind, i.parent_index_number, i.index_number) {
        (Kind::Episode, Some(s), Some(e)) => format!("S{s} · E{e} · {}", i.name),
        _ => i.name.clone(),
    }
}

/// "2019 · 1 h 32 min · PG".
fn details(i: &Item) -> String {
    let mut d = Vec::new();
    if i.kind == Kind::Episode && !i.series_name.is_empty() {
        d.push(i.series_name.clone());
    }
    d.extend(i.production_year.map(|y| y.to_string()));
    if matches!(i.kind, Kind::Movie | Kind::Episode) {
        d.extend(i.runtime_ms().map(minutes));
    }
    d.extend(i.official_rating.clone().filter(|r| !r.is_empty()));
    if let Some(n) = i.unplayed().filter(|n| *n > 0) {
        d.push(format!("{} to watch", plural(n, "episode")));
    }
    if i.played() {
        d.push("Watched".into());
    }
    d.join(" · ")
}

/// Decode a poster and scale it to fill its frame, cropped in the middle.
fn decode_poster(data: &[u8]) -> Result<SharedPixelBuffer<Rgb8Pixel>, String> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    r.limits(limits);
    let img = r.decode().map_err(|e| e.to_string())?;
    // Cropped first: scaling a very long picture whole would take far more
    // memory than decoding it.
    let (w, h) = (img.width().max(1), img.height().max(1));
    let cw = w.min((h * POSTER.0 / POSTER.1).max(1));
    let ch = h.min((w * POSTER.1 / POSTER.0).max(1));
    let img = img.crop_imm((w - cw) / 2, (h - ch) / 2, cw, ch);
    let img = img.resize_exact(POSTER.0, POSTER.1, image::imageops::FilterType::Triangle).into_rgb8();
    Ok(SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()))
}

fn poster_worker(q: PosterQueue) {
    loop {
        let job = {
            let mut g = q.0.lock().unwrap();
            loop {
                match g.pop() {
                    Some(j) => break j,
                    None => g = q.1.wait(g).unwrap(),
                }
            }
        };
        let r = job.api.poster(&job.id, POSTER.0, POSTER.1).map_err(|e| e.to_string()).and_then(|b| decode_poster(&b));
        if let Err(e) = &r {
            log::info!("jellyfin: poster {}: {e}", job.id);
        }
        on_ui(move |s| {
            if s.jellyfin.epoch == job.epoch {
                if let (Some(slot), Ok(b)) = (s.jellyfin.posters.get_mut(&job.id), r) {
                    *slot = Some(slint::Image::from_rgb8(b));
                }
            }
        });
    }
}

/// What is watched, told to the server in order on a thread of its own.
fn teller() -> Sender<Told> {
    let (tx, rx) = std::sync::mpsc::channel::<Told>();
    let spawned = std::thread::Builder::new().name("jellyfin".into()).spawn(move || {
        for t in rx {
            let tell = || t.api.report(t.what, &t.id, &t.session, t.position_ms, t.paused);
            let mut r = tell();
            if r.is_err() && t.what == Report::Stopped {
                // The one that keeps the place: try again.
                std::thread::sleep(Duration::from_secs(2));
                r = tell();
            }
            match r {
                Ok(()) => log::info!("jellyfin: told {:?} at {} ms", t.what, t.position_ms),
                Err(e) => log::warn!("jellyfin: can't tell the server {:?}: {e}", t.what),
            }
            if t.what == Report::Stopped {
                // Its place, as the server has it now.
                if let Ok(item) = t.api.item(&t.id) {
                    on_ui(move |s| {
                        // Ids of another server may be the same.
                        if s.jellyfin.api().is_some_and(|a| a.same_session(&t.api)) {
                            s.jf_item_changed(item);
                        }
                    });
                }
            }
        }
    });
    if let Err(e) = spawned {
        log::error!("jellyfin: {e}");
    }
    tx
}

impl Shell {
    // -------------------------------------------------------- requests ----

    /// Run `ask` on a worker thread and hand its answer to `then`, unless
    /// the user has moved on meanwhile.
    fn jf_ask<T: Send + 'static>(
        &mut self,
        ask: impl FnOnce(Api) -> Result<T, Error> + Send + 'static,
        then: impl FnOnce(&mut Shell, Result<T, Error>) + Send + 'static,
    ) {
        let Some(api) = self.jellyfin.api() else { return };
        let epoch = self.jellyfin.epoch;
        let signed_in = self.jellyfin.session.user.is_some();
        std::thread::spawn(move || {
            let r = ask(api);
            on_ui(move |s| {
                if s.jellyfin.epoch != epoch {
                    return;
                }
                if signed_in && matches!(r, Err(Error::Status(401))) {
                    s.jf_signed_out("Jellyfin: the server signed you out. Sign in again.");
                } else {
                    then(s, r);
                }
                s.fill_cache();
                let c = s.counts();
                s.nav.clamp(&c);
            });
        });
    }

    fn jf_save(&mut self) {
        if let Err(e) = self.jellyfin.session.save(&self.jellyfin.path) {
            self.save_failed(e);
        }
    }

    /// The app comes to the front.
    pub(super) fn jf_launched(&mut self) {
        let j = &mut self.jellyfin;
        j.epoch += 1; // pages are closed: what they asked for is of no use
        j.busy = false;
        j.error = None;
        j.over.clear();
        j.attempt += 1;
        j.pages.clear();
        j.scroll = 0.0;
        // A fresh look at the server each time.
        j.libraries = Default::default();
        j.query.clear();
        j.posters.retain(|_, p| p.is_some());
        let kept = &j.posters;
        j.poster_order.retain(|id| kept.contains_key(id));
        match j.place() {
            Place::Setup if j.session.server.is_some() => self.jf_load_users(),
            Place::Setup => {}
            _ => self.jf_load_section(),
        }
    }

    fn jf_load_users(&mut self) {
        self.jellyfin.busy = true;
        self.jellyfin.error = None;
        self.jf_ask(
            |api| api.public_users().map(|u| (u, api.quick_connect_enabled().unwrap_or(false))),
            |s, r| {
                s.jellyfin.busy = false;
                s.jellyfin.users_failed = r.is_err();
                match r {
                    Ok((u, codes)) => (s.jellyfin.users, s.jellyfin.codes) = (u, codes),
                    Err(e) => s.jellyfin.error = Some(explain(&e)),
                }
            },
        );
    }

    /// The first page of the section in front, or the next one when focus
    /// nears the end of what is loaded.
    fn jf_load_section(&mut self) {
        let section = self.nav.jellyfin.section;
        let query = (section == SECTION_SEARCH).then(|| self.jellyfin.query.clone());
        if query.as_ref().is_some_and(String::is_empty) {
            return;
        }
        let search = self.jellyfin.searches;
        let Some(l) = self.jellyfin.libraries.get_mut(section) else { return };
        let start = l.next.unwrap_or(0);
        if l.loading || l.error.is_some() || l.next.is_some_and(|n| n >= l.total) {
            return;
        }
        if l.next.is_some() && self.nav.jellyfin.item + 4 * COLUMNS < l.items.len() {
            return;
        }
        l.loading = true;
        let kind = if section == SECTION_SHOWS { Kind::Series } else { Kind::Movie };
        self.jf_ask(
            move |api| match query {
                Some(q) => api.search(&q, start),
                None => api.library(kind, start),
            },
            move |s, r| {
                if section == SECTION_SEARCH && s.jellyfin.searches != search {
                    return;
                }
                let l = &mut s.jellyfin.libraries[section];
                l.loading = false;
                match r {
                    Ok(Items { items, received, total }) => {
                        if section == SECTION_SEARCH && start == 0 {
                            // How many, never what was typed.
                            log::info!("jellyfin: search: {} found", items.len());
                        }
                        l.next = Some(start + received);
                        // An empty page ends the list whatever the total says.
                        l.total = if received == 0 { start } else { total };
                        l.items.extend(items);
                        // The first results of a search: the focus goes to them.
                        let found = section == SECTION_SEARCH && start == 0 && !l.items.is_empty();
                        if found && s.nav.jellyfin.section == SECTION_SEARCH && s.nav.jellyfin.on_bar {
                            (s.nav.jellyfin.on_bar, s.nav.jellyfin.item) = (false, 0);
                        }
                    }
                    Err(e) => {
                        let why = explain(&e);
                        l.error = Some(why.clone());
                        // The list itself has no room to say so.
                        if !l.items.is_empty() {
                            s.toast(&why, 1);
                        }
                    }
                }
            },
        );
    }

    /// After every action: load what focus is getting close to, again if it
    /// failed.
    pub(super) fn jf_reconcile(&mut self) {
        if self.nav.screen == Screen::Jellyfin && self.jellyfin.place() == Place::Library {
            if let Some(l) = self.jellyfin.libraries.get_mut(self.nav.jellyfin.section) {
                l.error = None;
            }
            self.jf_load_section();
        }
    }

    // ----------------------------------------------------------- setup ----

    fn jf_connect(&mut self, typed: &str) {
        self.jellyfin.typed_server = typed.trim().to_string();
        let candidates = api::candidates(typed);
        if candidates.is_empty() {
            self.jellyfin.error = Some("That isn't an address. It looks like 192.168.1.20:8096 or jellyfin.example.com.".into());
            return;
        }
        self.jellyfin.busy = true;
        self.jellyfin.error = None;
        self.jellyfin.attempt += 1;
        let (http, device, attempt) = (self.jellyfin.http.clone(), self.jellyfin.session.device_id.clone(), self.jellyfin.attempt);
        std::thread::spawn(move || {
            let mut last = None;
            let mut found = None;
            for url in candidates {
                match Api::new(http.clone(), &url, &device, None).server() {
                    Ok(s) => {
                        found = Some(s);
                        break;
                    }
                    Err(e) => {
                        log::info!("jellyfin: {url}: {e}");
                        // A refused certificate says more than the silence
                        // of the addresses tried after it.
                        if last != Some(Error::Certificate) {
                            last = Some(e);
                        }
                    }
                }
            }
            on_ui(move |s| {
                if s.jellyfin.attempt != attempt {
                    return;
                }
                s.jellyfin.busy = false;
                match (found, last) {
                    (Some(server), _) => s.jf_connected(server),
                    (None, Some(e)) => s.jellyfin.error = Some(not_found(&s.jellyfin.typed_server, &e)),
                    (None, None) => {}
                }
            });
        });
    }

    fn jf_connected(&mut self, server: Server) {
        log::info!("jellyfin: server {} at {}", server.name, server.url);
        self.jf_use(server);
    }

    /// Use `server`, as it was left; the one in use stays signed in.
    fn jf_use(&mut self, server: Server) {
        self.jellyfin.forget();
        self.jellyfin.typed_server.clear();
        self.jellyfin.typed_user.clear();
        self.jellyfin.session.use_server(server);
        self.jf_show_server();
    }

    /// The server in use changed: its library, or who is watching.
    fn jf_show_server(&mut self) {
        self.jf_save();
        self.nav.jellyfin.reset();
        match self.jellyfin.session.user {
            Some(_) => self.jf_load_section(),
            None if self.jellyfin.session.server.is_some() => self.jf_load_users(),
            None => {}
        }
    }

    // --------------------------------------------------------- servers ----

    fn jf_open_over(&mut self, o: Over) {
        self.jellyfin.error = None;
        self.jellyfin.scroll = 0.0;
        if matches!(o, Over::Add) {
            self.jellyfin.typed_server.clear();
        }
        self.jellyfin.over.push(o);
        self.nav.jellyfin.push();
    }

    /// Back where the list in front was opened from (`Nav` has the focus
    /// there already when it was Back).
    fn jf_close_over(&mut self) {
        if let Some(Over::Add) = self.jellyfin.over.pop() {
            // Whatever was being tried is of no use any more.
            self.jellyfin.attempt += 1;
            self.jellyfin.busy = false;
        }
        self.jellyfin.error = None;
        self.jellyfin.scroll = 0.0;
    }

    /// Forget the server in use, signing out of it.
    fn jf_remove_server(&mut self) {
        self.jf_revoke();
        self.jellyfin.forget();
        self.jellyfin.typed_server.clear();
        self.jellyfin.session.remove_server();
        self.toast("Server removed", 1);
        self.jf_show_server();
    }

    /// What a question asks, and what its button says.
    pub(super) fn jf_question(&self, kind: DialogKind) -> (String, String, &'static str) {
        let s = &self.jellyfin.session;
        let user = s.user.as_ref().map(|u| u.name.as_str()).unwrap_or_default();
        let server = s.server.as_ref().map(|s| s.name.as_str()).unwrap_or_default();
        match kind {
            DialogKind::JellyfinSignOut => (
                format!("Sign out {user}?"),
                format!("Watching from {server} again will take a password or a code. Your other servers stay signed in."),
                "Sign out",
            ),
            _ => (
                format!("Remove {server}?"),
                "It leaves this box's list, and you are signed out of it. Nothing changes on the server itself.".into(),
                "Remove",
            ),
        }
    }

    pub(super) fn jf_confirmed(&mut self, kind: DialogKind) {
        match kind {
            DialogKind::JellyfinSignOut => self.jf_sign_out(),
            DialogKind::JellyfinRemove => self.jf_remove_server(),
            _ => {}
        }
    }

    // -------------------------------------------------- sign in by code ----

    /// Ask for a code, show it and wait for it to be entered elsewhere.
    fn jf_code(&mut self) {
        self.jellyfin.busy = true;
        self.jellyfin.error = None;
        self.jf_ask(
            |api| api.quick_connect().map(|q| (api, q)),
            |s, r| {
                s.jellyfin.busy = false;
                let (api, q) = match r {
                    Ok(x) => x,
                    Err(e) => return s.jellyfin.error = Some(explain(&e)),
                };
                let cancelled = Arc::new(AtomicBool::new(false));
                s.jf_open_over(Over::Code(Code { text: q.code.clone(), cancelled: cancelled.clone() }));
                log::info!("jellyfin: waiting for the code");
                let spawned = std::thread::Builder::new().name("code".into()).spawn(move || {
                    let until = Instant::now() + CODE_LIFE;
                    let r = loop {
                        std::thread::sleep(CODE_POLL);
                        if cancelled.load(Ordering::Relaxed) {
                            return;
                        }
                        match api.quick_connect_approved(&q) {
                            Ok(true) => break api.sign_in_with_code(&q).map_err(|e| explain(&e)),
                            // Gone from the server.
                            Err(Error::Status(404)) => break Err("The code expired. Ask for another one.".into()),
                            _ if Instant::now() > until => break Err("The code expired. Ask for another one.".into()),
                            // Not yet, or the network is away for a moment.
                            _ => {}
                        }
                    };
                    on_ui(move |s| {
                        // Cancelled meanwhile: the session made for it goes.
                        if cancelled.load(Ordering::Relaxed) {
                            return s.jf_drop_session(api, r.ok());
                        }
                        s.jf_close_code();
                        match r {
                            Ok(u) => s.jf_signed_in(u),
                            Err(e) => s.jellyfin.error = Some(e),
                        }
                        s.fill_cache();
                        let c = s.counts();
                        s.nav.clamp(&c);
                    });
                });
                if let Err(e) = spawned {
                    log::error!("jellyfin: {e}");
                    s.jf_close_code();
                }
            },
        );
    }

    fn jf_close_code(&mut self) {
        if self.jellyfin.code().is_some() {
            self.jf_close_over();
            self.nav.jellyfin.pop();
        }
    }

    /// Revoke a sign-in nobody waits for any more.
    fn jf_drop_session(&self, api: Api, user: Option<User>) {
        let Some(user) = user else { return };
        let api = Api::new(self.jellyfin.http.clone(), &api.url, &self.jellyfin.session.device_id, Some(user));
        std::thread::spawn(move || {
            let _ = api.sign_out();
        });
    }


    fn jf_sign_in(&mut self, name: String, password: String) {
        self.jellyfin.busy = true;
        self.jellyfin.error = None;
        let user = name.clone();
        let Some(api) = self.jellyfin.api() else { return };
        let epoch = self.jellyfin.epoch;
        std::thread::spawn(move || {
            let r = api.sign_in(&name, &password);
            on_ui(move |s| {
                // Nobody waits for it any more: the session made for it goes.
                if s.jellyfin.epoch != epoch {
                    return s.jf_drop_session(api, r.ok());
                }
                s.jellyfin.busy = false;
                match r {
                    Ok(u) => s.jf_signed_in(u),
                    // Typed again at once, unless the user has gone elsewhere.
                    Err(Error::Status(401)) if s.nav.screen == Screen::Jellyfin => {
                        s.jf_type(KeyboardFor::JellyfinPassword { user }, String::new());
                        s.keyboard.error = Some("Wrong user name or password. Try again, or press Back to change the name.".into());
                    }
                    Err(Error::Status(401)) => s.jellyfin.error = Some("Wrong user name or password.".into()),
                    Err(e) => s.jellyfin.error = Some(explain(&e)),
                }
                s.fill_cache();
                let c = s.counts();
                s.nav.clamp(&c);
            });
        });
    }

    fn jf_signed_in(&mut self, user: User) {
        log::info!("jellyfin: signed in");
        self.jellyfin.forget();
        self.jellyfin.session.user = Some(user);
        self.jf_save();
        self.nav.jellyfin.reset();
        self.jf_load_section();
    }

    fn jf_signed_out(&mut self, why: &str) {
        log::info!("jellyfin: signed out");
        self.jellyfin.forget();
        self.jellyfin.session.user = None;
        self.jf_save();
        self.nav.jellyfin.reset();
        self.toast(why, 1);
        self.jf_load_users();
    }

    /// Sign out here and, quietly, on the server.
    fn jf_sign_out(&mut self) {
        self.jf_revoke();
        self.jf_signed_out("Signed out of Jellyfin");
    }

    /// The server in use forgets our token.
    fn jf_revoke(&self) {
        if self.jellyfin.session.user.is_none() {
            return;
        }
        if let Some(api) = self.jellyfin.api() {
            std::thread::spawn(move || {
                if let Err(e) = api.sign_out() {
                    log::warn!("jellyfin: sign out: {e}");
                }
            });
        }
    }

    fn jf_type(&mut self, purpose: KeyboardFor, text: String) {
        self.keyboard = KeyboardView { purpose, text, ..Default::default() };
        self.nav.open_keyboard();
    }

    /// The keyboard's text for the address, the user name or the password.
    pub(super) fn jf_typed(&mut self, purpose: KeyboardFor, text: String) {
        match purpose {
            KeyboardFor::JellyfinServer => self.jf_connect(&text),
            KeyboardFor::JellyfinUser => {
                self.jellyfin.typed_user = text.trim().to_string();
                let user = self.jellyfin.typed_user.clone();
                self.jf_type(KeyboardFor::JellyfinPassword { user }, String::new());
            }
            KeyboardFor::JellyfinPassword { user } => self.jf_sign_in(user, text),
            KeyboardFor::JellyfinSearch => self.jf_search(text.trim()),
            _ => {}
        }
    }

    fn jf_search(&mut self, query: &str) {
        let j = &mut self.jellyfin;
        j.query = query.to_string();
        j.searches += 1;
        j.libraries[SECTION_SEARCH] = Library::default();
        j.scroll = 0.0;
        self.nav.jellyfin.item = 0;
        self.jf_load_section();
    }

    // ------------------------------------------------------------ rows ----

    /// The rows of the setup, what to do next first.
    fn jf_setup_rows(&self) -> Vec<Row> {
        let j = &self.jellyfin;
        let row = |label: &str, description: &str, icon, open| Row {
            label: label.into(),
            description: description.into(),
            icon,
            open,
            ..Default::default()
        };
        match j.over.last() {
            Some(Over::Code(_)) => return vec![row("Cancel", "", "chevron-left", Open::Close)],
            Some(Over::Servers) => {
                let about = |s: &Server, u: &Option<User>| match u {
                    Some(u) => format!("{} · {}", u.name, s.url),
                    None => format!("Not signed in · {}", s.url),
                };
                let mut rows = Vec::new();
                if let Some(s) = &j.session.server {
                    let mut r = row(&s.name, &about(s, &j.session.user), "check", Open::Close);
                    r.value = "In use".into();
                    rows.push(r);
                }
                for (i, a) in j.session.others.iter().enumerate() {
                    rows.push(row(&a.server.name, &about(&a.server, &a.user), "ethernet", Open::Switch(i)));
                }
                rows.push(row("Add a server", "The others stay signed in", "keyboard", Open::Add));
                return rows;
            }
            Some(Over::Add) | None => {}
        }
        if j.addressing() {
            let mut rows = Vec::new();
            // The likeliest slip, one press away.
            if let Some(a) = j.error.as_ref().and_then(|_| api::usual_port(&j.typed_server)) {
                rows.push(row(&format!("Try {a}"), "Jellyfin usually answers on port 8096", "restart", Open::Connect(a)));
            }
            rows.push(match j.typed_server.as_str() {
                "" => row("Enter the server's address", "Like 192.168.1.20:8096 or jellyfin.example.com", "keyboard", Open::Address),
                a => row("Correct the address", a, "keyboard", Open::Address),
            });
            return rows;
        }
        let mut rows = Vec::new();
        if j.users_failed {
            rows.push(row("Try again", "", "restart", Open::Retry));
        }
        rows.extend(
            j.users
                .iter()
                .map(|u| row(&u.name, if u.has_password { "" } else { "No password" }, "accessibility", Open::User(u.clone()))),
        );
        if j.codes {
            rows.push(row("Use your phone", "A code to enter in Jellyfin there; nothing to type here", "phone", Open::Code));
        }
        rows.push(row("Type a user name and password", "", "keyboard", Open::Name));
        rows.push(row("Servers", "Use another one, or add one", "ethernet", Open::Servers));
        rows.push(row("Remove this server", "", "info", Open::Remove));
        rows
    }

    /// Every row of the list in front.
    fn jf_rows(&self) -> Vec<Row> {
        let j = &self.jellyfin;
        let row = |l: &str, v: &str, icon| Row { label: l.into(), value: v.into(), icon, ..Default::default() };
        match j.place() {
            Place::Setup | Place::Over => self.jf_setup_rows(),
            Place::Library => {
                let user = j.session.user.as_ref().map(|u| u.name.as_str()).unwrap_or_default();
                let server = j.session.server.as_ref().map(|s| s.name.as_str()).unwrap_or_default();
                vec![
                    row("Servers", server, "ethernet"),
                    row("Sign out", user, "accessibility"),
                    row("Remove this server", "", "info"),
                ]
            }
            Place::Page => {
                let Some(p) = j.pages.last() else { return vec![] };
                if p.playable() {
                    let at = p.item.resume_ms();
                    return if at > 0 {
                        vec![
                            row(&format!("Resume from {}", data::fmt_duration(at)), "", "play"),
                            row("Play from the beginning", "", "restart"),
                        ]
                    } else {
                        vec![row("Play", "", "play")]
                    };
                }
                if p.error.is_some() && p.children.is_empty() {
                    return vec![row("Try again", "", "restart")];
                }
                p.children
                    .iter()
                    .map(|c| {
                        let value = match (c.kind, c.played(), c.resume_ms()) {
                            (Kind::Season, true, _) | (_, true, 0) => "Watched".to_string(),
                            (Kind::Season, ..) => c.unplayed().map(|n| format!("{n} to watch")).unwrap_or_default(),
                            (_, _, at) if at > 0 => format!("At {}", data::fmt_duration(at)),
                            _ => c.runtime_ms().map(minutes).unwrap_or_default(),
                        };
                        let label = match (c.kind, c.index_number) {
                            (Kind::Episode, Some(n)) => format!("{n}. {}", c.name),
                            _ => c.name.clone(),
                        };
                        row(&label, &value, if c.kind == Kind::Season { "folder" } else { "play" })
                    })
                    .collect()
            }
        }
    }

    pub(super) fn jf_counts(&self) -> tvos_app_jellyfin::Counts {
        let place = self.jellyfin.place();
        let items = match (place, self.jellyfin.libraries.get(self.nav.jellyfin.section)) {
            (Place::Library, Some(l)) => l.items.len(),
            _ => self.jf_rows().len(),
        };
        tvos_app_jellyfin::Counts { place, items }
    }

    // --------------------------------------------------------- effects ----

    pub(super) fn jf_effect(&mut self, e: tvos_app_jellyfin::Effect) {
        use tvos_app_jellyfin::Effect as E;
        match e {
            E::Section(_) => {
                self.jellyfin.scroll = 0.0;
                // Coming back to a section that failed tries again.
                if let Some(l) = self.jellyfin.libraries.get_mut(self.nav.jellyfin.section) {
                    l.error = None;
                }
                self.jf_load_section();
            }
            E::Search => self.jf_type(KeyboardFor::JellyfinSearch, self.jellyfin.query.clone()),
            E::Parent if !self.jellyfin.over.is_empty() => self.jf_close_over(),
            E::Parent => {
                self.jellyfin.pages.pop();
                self.jellyfin.scroll = 0.0;
            }
            E::Open(i) => match self.jellyfin.place() {
                Place::Setup | Place::Over => self.jf_setup_open(i),
                Place::Library if self.nav.jellyfin.section == SECTION_ACCOUNT => match i {
                    0 => self.jf_open_over(Over::Servers),
                    1 => self.nav.ask(DialogKind::JellyfinSignOut),
                    _ => self.nav.ask(DialogKind::JellyfinRemove),
                },
                Place::Library => {
                    let item = self.jellyfin.libraries.get(self.nav.jellyfin.section).and_then(|l| l.items.get(i)).cloned();
                    if let Some(item) = item {
                        self.jf_open(item, String::new());
                    }
                }
                Place::Page => self.jf_page_open(i),
            },
        }
    }

    fn jf_setup_open(&mut self, i: usize) {
        if self.jellyfin.busy {
            return;
        }
        match self.jf_setup_rows().get(i).map(|r| r.open.clone()).unwrap_or_default() {
            Open::Nothing => {}
            Open::Retry => self.jf_load_users(),
            Open::Address => self.jf_type(KeyboardFor::JellyfinServer, self.jellyfin.typed_server.clone()),
            Open::Connect(a) => self.jf_connect(&a),
            Open::User(u) if u.has_password => self.jf_type(KeyboardFor::JellyfinPassword { user: u.name }, String::new()),
            Open::User(u) => self.jf_sign_in(u.name, String::new()),
            Open::Code => self.jf_code(),
            Open::Name => self.jf_type(KeyboardFor::JellyfinUser, self.jellyfin.typed_user.clone()),
            Open::Servers => self.jf_open_over(Over::Servers),
            Open::Add => self.jf_open_over(Over::Add),
            Open::Remove => self.nav.ask(DialogKind::JellyfinRemove),
            Open::Switch(i) => {
                if let Some(a) = self.jellyfin.session.others.get(i) {
                    let server = a.server.clone();
                    log::info!("jellyfin: server {} at {}", server.name, server.url);
                    self.jf_use(server);
                }
            }
            Open::Close => {
                self.jf_close_over();
                self.nav.jellyfin.pop();
            }
        }
    }

    /// The page of `item`, its seasons or episodes loading.
    fn jf_open(&mut self, item: Item, series: String) {
        let loading = matches!(item.kind, Kind::Series | Kind::Season);
        self.jellyfin.pages.push(Page { item, series, children: vec![], loading, error: None });
        self.nav.jellyfin.push();
        self.jellyfin.scroll = 0.0;
        if loading {
            self.jf_load_children();
        }
    }

    /// The seasons or episodes of the page in front.
    fn jf_load_children(&mut self) {
        let Some(p) = self.jellyfin.pages.last_mut() else { return };
        p.loading = true;
        p.error = None;
        let (id, kind, series) = (p.item.id.clone(), p.item.kind, p.series.clone());
        let of = id.clone();
        self.jf_ask(
            move |api| if kind == Kind::Series { api.seasons(&id) } else { api.episodes(&series, &id) },
            move |s, r| {
                // Not necessarily the page in front any more.
                let Some(p) = s.jellyfin.pages.iter_mut().find(|p| p.item.id == of) else { return };
                p.loading = false;
                match r {
                    Ok(l) => p.children = l.items,
                    Err(e) => p.error = Some(explain(&e)),
                }
            },
        );
    }

    fn jf_page_open(&mut self, i: usize) {
        let Some(p) = self.jellyfin.pages.last() else { return };
        if p.playable() {
            let (item, at) = (p.item.clone(), p.item.resume_ms());
            return self.jf_play(item, if i == 0 { at } else { 0 });
        }
        if p.error.is_some() && p.children.is_empty() {
            return self.jf_load_children();
        }
        let series = if p.item.kind == Kind::Series { p.item.id.clone() } else { p.series.clone() };
        let Some(c) = p.children.get(i).cloned() else { return };
        match c.kind {
            Kind::Episode if c.resume_ms() == 0 => self.jf_play(c, 0),
            Kind::Season | Kind::Episode | Kind::Movie => self.jf_open(c, series),
            _ => self.toast("TV OS can't open this", 1),
        }
    }

    // -------------------------------------------------------- playback ----

    fn jf_play(&mut self, item: Item, at_ms: u64) {
        let Some(api) = self.jellyfin.api() else { return };
        let title = if item.kind == Kind::Episode && !item.series_name.is_empty() { item.series_name.clone() } else { item.name.clone() };
        let server = self.jellyfin.session.server.as_ref().map(|s| s.name.clone()).unwrap_or_default();
        let subtitle = if item.kind == Kind::Episode { full_name(&item) } else { server };
        let source = PlaySource { uri: api.stream_url(&item.id), headers: api.headers(), start_ms: at_ms };
        if !self.start_playback(source, NowPlaying { title, subtitle }) {
            return;
        }
        self.jellyfin.playing = Some(Playing {
            api,
            id: item.id,
            session: tvos_app_jellyfin::session::device_id(),
            started: false,
            resume_ms: (at_ms > 0).then_some(at_ms),
            reported: Instant::now(),
        });
    }

    fn jf_tell(&mut self, what: Report) {
        let position = self.player.position_ms;
        let paused = self.player.state != Some(PlaybackState::Playing);
        let j = &mut self.jellyfin;
        let Some(p) = j.playing.as_mut().filter(|p| p.started) else { return };
        let position_ms = match p.resume_ms {
            Some(at) if position + 15_000 < at => at,
            _ => {
                p.resume_ms = None;
                position
            }
        };
        p.reported = Instant::now();
        let told = Told { api: p.api.clone(), what, id: p.id.clone(), session: p.session.clone(), position_ms, paused };
        let _ = j.tell.get_or_insert_with(teller).send(told);
    }

    /// The player opened the title.
    pub(super) fn jf_opened(&mut self) {
        if let Some(p) = &mut self.jellyfin.playing {
            p.started = true;
            self.jf_tell(Report::Started);
        }
    }

    /// Play, pause, and every few seconds in between.
    pub(super) fn jf_progress(&mut self) {
        self.jf_tell(Report::Progress);
    }

    pub(super) fn jf_tick(&mut self) {
        let due = self.jellyfin.playing.as_ref().is_some_and(|p| p.reported.elapsed() >= REPORT_EVERY);
        if due && self.player.state == Some(PlaybackState::Playing) {
            self.jf_progress();
        }
    }

    /// The user chose a position: it is where they are from now on.
    pub(super) fn jf_seeked(&mut self) {
        if let Some(p) = &mut self.jellyfin.playing {
            p.resume_ms = None;
        }
    }

    /// Playback is over, however it ended.
    pub(super) fn jf_stopped(&mut self) {
        self.jf_tell(Report::Stopped);
        self.jellyfin.playing = None;
    }

    /// The server's word on an item after it was watched.
    fn jf_item_changed(&mut self, item: Item) {
        // The show and season it is of have one more or less to watch.
        let above: Vec<String> = match item.kind {
            Kind::Episode => self.jellyfin.pages.iter().map(|p| &p.item).filter(|i| matches!(i.kind, Kind::Series | Kind::Season)).map(|i| i.id.clone()).collect(),
            _ => vec![],
        };
        for id in above {
            self.jf_ask(move |api| api.item(&id), |s, r| if let Ok(i) = r { s.jf_item_changed(i) });
        }
        let j = &mut self.jellyfin;
        let put = |i: &mut Item| {
            if i.id == item.id {
                *i = item.clone();
            }
        };
        j.libraries.iter_mut().flat_map(|l| l.items.iter_mut()).for_each(put);
        for p in &mut j.pages {
            put(&mut p.item);
            p.children.iter_mut().for_each(put);
        }
        let c = self.counts();
        self.nav.clamp(&c);
    }

    // ------------------------------------------------------------ view ----

    /// The poster of `item` if it is here; asked for if not.
    fn jf_poster(&mut self, item: &Item) -> Option<slint::Image> {
        if !item.has_poster() {
            return None;
        }
        let j = &mut self.jellyfin;
        if let Some(p) = j.posters.get(&item.id) {
            let p = p.clone();
            if let Some(i) = j.poster_order.iter().position(|x| *x == item.id) {
                if let Some(id) = j.poster_order.remove(i) {
                    j.poster_order.push_back(id);
                }
            }
            return p;
        }
        let api = j.api()?;
        let queue = j.queue.get_or_insert_with(|| {
            let q: PosterQueue = Default::default();
            for _ in 0..POSTER_WORKERS {
                let q = q.clone();
                let _ = std::thread::Builder::new().name("posters".into()).spawn(move || poster_worker(q));
            }
            q
        });
        let mut forgotten = Vec::new();
        {
            let mut g = queue.0.lock().unwrap();
            if g.len() >= POSTERS_QUEUED {
                forgotten.push(g.remove(0).id);
            }
            g.push(PosterJob { epoch: j.epoch, api, id: item.id.clone() });
            queue.1.notify_one();
        }
        j.posters.insert(item.id.clone(), None);
        j.poster_order.push_back(item.id.clone());
        if j.poster_order.len() > POSTERS_KEPT {
            forgotten.extend(j.poster_order.pop_front());
        }
        for id in forgotten {
            j.posters.remove(&id);
            j.poster_order.retain(|x| *x != id);
        }
        None
    }

    /// Scroll so that row `row` of `n`, `pitch` high, shows with a little
    /// of its neighbours.
    fn jf_scroll(&mut self, row: usize, n: usize, pitch: f32, top: f32) -> f32 {
        let viewport = 1080.0 - top;
        let content = n as f32 * pitch + 48.0;
        let at = row as f32 * pitch;
        let margin = if pitch > 200.0 { 40.0 } else { pitch };
        let mut s = self.jellyfin.scroll;
        s = s.max(at + pitch + margin - viewport).min(at - margin.min(at));
        self.jellyfin.scroll = s.clamp(0.0, (content - viewport).max(0.0));
        self.jellyfin.scroll
    }

    pub(super) fn sync_jellyfin(&mut self, ui: &AppWindow) {
        let place = self.jellyfin.place();
        let section = self.nav.jellyfin.section;
        let grid = place == Place::Library && section != SECTION_ACCOUNT;
        let top = if self.jellyfin.code().is_some() { CODE_LIST_TOP } else if grid && section == SECTION_SEARCH { SEARCH_LIST_TOP } else { LIST_TOP[place as usize] };
        ui.set_jf_place(place as i32);
        ui.set_jf_section(section as i32);
        ui.set_jf_in_content(self.nav.jellyfin.in_content);
        ui.set_jf_on_bar(self.nav.jellyfin.on_bar);
        ui.set_jf_query(self.jellyfin.query.as_str().into());

        let (mut title, mut info, mut overview, mut empty) = (String::new(), String::new(), String::new(), String::new());
        let j = &self.jellyfin;
        match place {
            Place::Over if j.code().is_some() => {
                title = "Enter this code on your phone".into();
                info = "Open Jellyfin there, signed in. In your profile, choose Quick Connect and enter the code. This screen then goes on by itself.".into();
            }
            Place::Over if matches!(j.over.last(), Some(Over::Servers)) => {
                title = "Your servers".into();
                info = "Choose the one to watch from. Each stays signed in.".into();
            }
            Place::Setup | Place::Over => {
                match j.session.server.as_ref().filter(|_| !j.addressing()) {
                    None => {
                        title = "Connect to your server".into();
                        info = "Enter the address you open in a browser to use Jellyfin.".into();
                    }
                    Some(s) => {
                        title = "Who's watching?".into();
                        let plain = if s.url.starts_with("http://") { " · Not encrypted" } else { "" };
                        info = format!("{} · {}{plain}", s.name, s.url);
                    }
                }
                empty = match (&j.error, j.busy) {
                    (Some(e), _) => e.clone(),
                    (None, true) if j.addressing() => format!("Connecting to {}…", j.typed_server),
                    (None, true) => "Connecting…".into(),
                    _ => String::new(),
                };
            }
            Place::Library => {
                title = SECTIONS[section].into();
                if let Some(l) = j.libraries.get(section) {
                    if l.items.is_empty() {
                        empty = match (&l.error, l.next) {
                            (Some(e), _) => e.clone(),
                            _ if section == SECTION_SEARCH && j.query.is_empty() => "Find a film or a show by its name.".into(),
                            (None, None) if section == SECTION_SEARCH => "Searching…".into(),
                            (None, None) => "Loading…".into(),
                            _ if section == SECTION_SEARCH => format!("No film or show matches “{}”.", j.query),
                            _ if section == SECTION_FILMS => "This server has no films.".into(),
                            _ => "This server has no shows.".into(),
                        };
                    }
                }
            }
            Place::Page => {
                if let Some(p) = j.pages.last() {
                    title = full_name(&p.item);
                    info = details(&p.item);
                    overview = p.item.overview.clone();
                    if !p.playable() && p.children.is_empty() {
                        empty = match (&p.error, p.loading) {
                            (Some(e), _) => e.clone(),
                            (None, true) => "Loading…".into(),
                            _ => "Nothing to watch here.".into(),
                        };
                    }
                }
            }
        }
        ui.set_jf_title(title.into());
        ui.set_jf_info(info.into());
        ui.set_jf_overview(overview.into());
        ui.set_jf_empty(empty.into());
        ui.set_jf_error(matches!(place, Place::Setup | Place::Over) && self.jellyfin.error.is_some());
        ui.set_jf_step(match self.jellyfin.over.last() {
            Some(Over::Servers) => 0,
            _ if self.jellyfin.addressing() => 1,
            _ => 2,
        });
        ui.set_jf_code(self.jellyfin.code().map(|c| c.text.as_str()).unwrap_or_default().into());

        if place == Place::Page {
            // A season without a poster shows its show's.
            let items: Vec<Item> = self.jellyfin.pages.iter().rev().map(|p| p.item.clone()).filter(|i| i.has_poster()).take(1).collect();
            let poster = items.first().and_then(|i| self.jf_poster(i));
            ui.set_jf_has_poster(poster.is_some());
            ui.set_jf_poster(poster.unwrap_or_default());
        }

        if grid {
            let n = self.jellyfin.libraries[section].items.len();
            let item = self.nav.jellyfin.item;
            let scroll = self.jf_scroll(item / COLUMNS, n.div_ceil(COLUMNS), POSTER_ROW, top);
            let first = ((scroll / POSTER_ROW) as usize).saturating_sub(1) * COLUMNS;
            let shown: Vec<Item> = self.jellyfin.libraries[section].items.iter().skip(first).take(5 * COLUMNS).cloned().collect();
            // Asked for last, loaded first: the top of the screen.
            let mut tiles: Vec<PosterTile> = shown
                .iter()
                .rev()
                .map(|i| {
                    let poster = self.jf_poster(i);
                    let subtitle = match (i.kind, i.unplayed()) {
                        // Films and shows together: which one it is.
                        (k, _) if section == SECTION_SEARCH => {
                            let what = if k == Kind::Series { "Show" } else { "Film" };
                            i.production_year.map(|y| format!("{what} · {y}")).unwrap_or_else(|| what.into())
                        }
                        (Kind::Series, Some(n)) if n > 0 => plural(n, "episode"),
                        _ => i.production_year.map(|y| y.to_string()).unwrap_or_default(),
                    };
                    PosterTile {
                        title: i.name.as_str().into(),
                        subtitle: subtitle.into(),
                        has_poster: poster.is_some(),
                        poster: poster.unwrap_or_default(),
                        progress: i.progress(),
                        watched: i.played(),
                    }
                })
                .collect();
            tiles.reverse();
            update_model(&self.jellyfin.m_tiles, tiles);
            ui.set_jf_focus(item as i32);
            ui.set_jf_first(first as i32);
            ui.set_jf_scroll(scroll);
            return;
        }
        let rows = self.jf_rows();
        let focus = if place == Place::Library { self.nav.jellyfin.item } else { self.nav.jellyfin.row };
        let pitch = if matches!(place, Place::Setup | Place::Over) { SETUP_ROW } else { ROW };
        let scroll = self.jf_scroll(focus, rows.len(), pitch, top);
        let first = ((scroll / pitch) as usize).saturating_sub(1);
        let count = ((1080.0 - top) / pitch).ceil() as usize + 3;
        let rows: Vec<SettingRow> = rows
            .into_iter()
            .skip(first)
            .take(count)
            .map(|r| SettingRow {
                label: r.label.into(),
                value: r.value.into(),
                description: r.description.into(),
                icon: icon(r.icon, ui),
                kind: 2,
                ..Default::default()
            })
            .collect();
        update_model(&self.jellyfin.m_rows, rows);
        ui.set_jf_focus(focus as i32);
        ui.set_jf_first(first as i32);
        ui.set_jf_scroll(scroll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_names() {
        assert_eq!(minutes(5_520_000), "1 h 32 min");
        assert_eq!(minutes(20_000), "1 min");
        assert_eq!(plural(1, "episode"), "1 episode");
        let mut e = Item::default();
        e.name = "Pilot".into();
        e.kind = Kind::Episode;
        (e.parent_index_number, e.index_number) = (Some(1), Some(2));
        assert_eq!(full_name(&e), "S1 · E2 · Pilot");
        e.kind = Kind::Movie;
        assert_eq!(full_name(&e), "Pilot");
    }

    #[test]
    fn posters_fill_their_frame_and_damaged_ones_are_refused() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(300, 100, image::Rgb([9, 8, 7])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let p = decode_poster(png.get_ref()).unwrap();
        assert_eq!((p.width(), p.height()), POSTER);
        let mut thin = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1, 8000).write_to(&mut thin, image::ImageFormat::Png).unwrap();
        assert_eq!(decode_poster(thin.get_ref()).unwrap().height(), POSTER.1);
        assert!(decode_poster(b"not a picture").is_err());
    }

    #[test]
    fn a_server_not_found_says_what_to_check() {
        let e = Error::Network("Connect error".into());
        assert!(!not_found("nas:1", &e).contains("http://"));
        assert!(not_found("a.example", &e).contains("http://"));
    }

    #[test]
    fn a_refused_certificate_never_suggests_plain_http() {
        for m in [not_found("a.example", &Error::Certificate), not_found("nas:1", &Error::Certificate), explain(&Error::Certificate)] {
            assert!(m.contains("date") && !m.contains("http://"), "{m}");
        }
    }

    #[test]
    fn errors_name_no_address() {
        assert!(explain(&Error::Status(500)).contains("500"));
        assert!(explain(&Error::Status(401)).contains("Sign in"));
    }
}
