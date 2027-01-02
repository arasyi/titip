//! The app: an icon in the menu bar or taskbar, a window, and what watches the clipboard.
use crate::{
    share::Edge,
    clipboard::{Clipboard, Content}, crypto::State, history::{self, History, Image, What}, keys, updates::{self, Update},
    config::{self, Config, Device, Perm},
    net::{Client, Cmd, Event, INVITE_TTL_S, MAX_TEXT, Progress, Route, Transfer, now_ms},
    settings::{Settings, autostart},
    notes::{self, Did, Note},
};
use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event as TaoEvent, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
    window::{Window, WindowBuilder},
};
#[cfg(target_os = "macos")]
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS, EventLoopWindowTargetExtMacOS};
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};
use wry::{DragDropEvent, WebView, WebViewBuilder};

const POLL: Duration = Duration::from_millis(300);
const DRAW: Duration = Duration::from_millis(100);
const SLOW: Duration = Duration::from_millis(250);
/// Apps clear the clipboard, write the text, and may then mark it as private, but only the first
/// step is signalled. So wait before reading, and keep looking for a while if there is no text yet.
const SETTLE: Duration = Duration::from_millis(200);
/// How long "Clipboard sent" is there.
const SAY: Duration = Duration::from_secs(4);
const GIVE_UP: Duration = Duration::from_secs(3);
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
const MAX_TRANSFERS: usize = 50;
/// How many of the last clips are in the menu.
const IN_MENU: usize = 10;

/// What a file or folder is chosen for.
enum Pick {
    Send { to: Option<String>, dir: Option<String> },
    /// To share it, and maybe to let this device browse then.
    Share(Option<String>),
    ReceiveIn,
}

/// Why the clipboard is read.
enum Read {
    /// Something was copied, this long ago. The number says which copy it was.
    Copied(Duration, u64),
    /// The user wants to send it.
    Send(Option<String>),
}

/// What the window does not show yet.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Stale { Nothing, Transfers, Everything }

enum Ui {
    Quit,
    #[cfg(not(target_os = "macos"))]
    Picked(Pick, Result<Vec<PathBuf>, String>),
    #[cfg(not(target_os = "macos"))]
    Read(Content, Read),
    /// The number tells events of an earlier connection apart.
    Net(u32, Event),
    Menu(MenuEvent),
    Page(Do),
    Dropped(Vec<PathBuf>),
    /// Show the window.
    #[cfg(windows)]
    Open,
    /// The result of looking for a new version, and whether the user asked for it.
    Checked(Result<Option<Update>, String>, bool),
    Installed(Result<(), String>),
    /// A picture that was copied here. The number says which copy it was.
    Copied { got: Result<Image, String>, copy: u64, to: SendTo },
    /// A picture from another device, also as PNG.
    Arrived { id: String, ts: u64, from: String, got: Result<(Image, Vec<u8>), String> },
    /// The user has done something with this notification.
    Note(String, Did),
    /// A small version of a picture for the page, in base64.
    Small { id: String, data: String },
}

/// Where a copied picture goes.
#[derive(Clone)]
enum SendTo {
    /// To the shared clipboard, if that happens by itself.
    Auto,
    Shared,
    One(String),
}

/// What the page can ask for.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
enum Do {
    Ready,
    Create { server: String, key: String, name: String },
    Join { code: String, name: String },
    CancelSetup,
    Invite,
    InviteAs { guest: bool },
    Role { id: String, guest: bool },
    Allow { id: String, what: String, on: bool },
    Share,
    Unshare { path: PathBuf },
    Folders { id: String, folders: Option<Vec<PathBuf>> },
    CancelInvite,
    CopyCode,
    Remove { id: String },
    SendClipboard { to: Option<String> },
    CopyClip { id: String },
    SendClip { id: String, to: Option<String> },
    DeleteClip { id: String },
    ClearClips,
    History { on: bool },
    Small { id: String },
    KeySettings,
    /// The button `act` of a notification, perhaps with a text. Without one, it is dismissed.
    Note { key: String, act: Option<usize>, text: Option<String> },
    /// Dismisses all, or those of one phone.
    ClearNotes { on: Option<String> },
    NoteSettings,
    /// The user has had time to read the notice.
    Seen,
    CheckUpdate,
    InstallUpdate,
    Updates { on: bool },
    PickFiles { to: Option<String> },
    Target { to: Option<String> },
    Ask { on: String, req: String, ask: Value },
    View { view: String, sort: String, reverse: bool, columns: [u16; 2] },
    Fetch { on: String, files: Vec<Wanted> },
    Cancel { id: String },
    Upload { to: String, dir: String },
    /// Files dropped on the window go to this folder of another device.
    DropInto { at: Option<(String, String)> },
    Show { id: String },
    AutoSend { on: bool },
    Login { on: bool },
    Lan { on: bool },
    /// On which side of this computer another one is. Without `edge`, it does not get the mouse.
    Place { id: String, edge: Option<Edge> },
    Swap { on: bool },
    ShareMouse { id: String, on: bool },
    PauseMouse { on: bool },
    /// How fast the pointer is on that computer. 1 is as usual.
    Speed { id: String, speed: f64 },
    Theme { theme: String },
    Check,
    PickDir,
    Rename { name: String },
    Move { url: String },
    Leave,
    Quit,
}

#[derive(Deserialize)]
struct Wanted {
    path: String,
    dir: bool,
    size: u64,
    time: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Status {
    Wait,
    On,
    Error,
}

struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    pause: CheckMenuItem,
    update: MenuItem,
    recent: Submenu,
    mouse: Submenu,
    /// What is in `mouse`.
    mice: RefCell<(Vec<(String, String, bool)>, bool)>,
}

/// A notification that is still on a phone.
struct Shown {
    key: String,
    on: String,
    note: Note,
    /// The question that carries out what the user did with it.
    req: String,
    /// How that went.
    how: String,
    bad: bool,
}

struct App {
    /// The newest first.
    notes: Vec<Shown>,
    /// Open questions about notifications.
    note_reqs: RefCell<HashMap<String, String>>,
    tell: notes::Tell,
    /// The system shows no notifications of Titip.
    notes_blocked: bool,
    next_notes_check: Instant,
    /// The phones that were asked what they show, and their `since`.
    notes_from: HashMap<String, u64>,
    /// Phones that did not answer when they were asked for theirs: when to ask again, and how often that was done.
    notes_again: HashMap<String, (Instant, u32)>,
    /// Where the page should go next: a number that changes each time, and the notification to answer there.
    go: (u32, String),
    proxy: EventLoopProxy<Ui>,
    settings: Settings,
    clip: Clipboard,
    history: History,
    tray: Option<Tray>,
    page: Option<(Window, WebView)>,
    session: u32,
    send: Option<UnboundedSender<Cmd>>,
    /// The group is saved. Until then, a first connection is being tried.
    ready: bool,
    server: String,
    /// The server had another address before.
    moved: bool,
    me: Option<Device>,
    others: Vec<Device>,
    routes: HashMap<String, Route>,
    /// How it goes with the mouse on other computers.
    mice: HashMap<String, &'static str>,
    /// Whether it can be browsed, and whether it is a computer.
    phones: HashMap<String, (bool, bool, State)>,
    invite: Option<(String, Instant)>,
    invite_guest: bool,
    perms: HashMap<String, Perm>,
    /// The system lets Titip press keys.
    can_press: bool,
    shares: Vec<PathBuf>,
    /// What the devices may see of them, if not everything.
    only: BTreeMap<String, Vec<PathBuf>>,
    transfers: Vec<Transfer>,
    target: Option<String>,
    drop_into: Option<(String, String)>,
    status: (Status, String),
    /// Since when it says something that is only for a moment.
    said: Option<Instant>,
    /// The server cannot be reached, but devices nearby can.
    local: bool,
    /// One message for the user, such as why setting up failed.
    notice: String,
    last_local: u64,
    /// What was sent or received last: a text, or the hash of a picture.
    last: Option<Result<String, String>>,
    /// When the newest clip of each device was copied. A picture can take longer than what came after it.
    latest: HashMap<String, u64>,
    /// Counts what is copied here.
    copies: u64,
    copied: Option<Instant>, // a change that has not been read yet
    update: Option<Update>,
    /// What is happening with updates, for the settings page.
    updating: String,
    next_check: Instant,
    stale: Cell<Stale>,
    /// What the tray icon shows, because changing it is slow on Windows.
    in_tray: RefCell<String>,
    /// A dialog is open.
    picking: bool,
    #[cfg(not(target_os = "macos"))]
    reading: bool,
}

/// The one that is being replaced ends only once its window has opened, and that took 20 s on a slow computer.
/// If this one gave up before, none would be left. Five tries take a second.
#[cfg(not(target_os = "macos"))]
const REPLACE_TRIES: u32 = 450;

pub fn run() -> Result<()> {
    #[cfg(windows)]
    let lock = {
        let start = std::env::args().nth(1).unwrap_or_default();
        if !cfg!(debug_assertions) { crate::win::setup::log()? }
        if (start.is_empty() || start == "install") && crate::win::setup::install(start.is_empty())? { return Ok(()) }
        let tries = if start.is_empty() { 1 } else { REPLACE_TRIES };
        let Some(lock) = (0..tries).find_map(|i| {
            if i > 0 { std::thread::sleep(Duration::from_millis(200)) }
            config::lock().ok()
        }) else {
            config::signal("open"); // it is running already, so show that one
            return Ok(());
        };
        config::signalled(); // meant for an earlier one
        if start == "installed" && let Err(e) = autostart::set(true) { eprintln!("does not start with Windows: {e:#}") }
        lock
    };
    #[cfg(target_os = "macos")]
    let lock = config::lock()?;
    #[cfg(target_os = "linux")]
    let (lock, by_hand) = {
        let start = std::env::args().nth(1).unwrap_or_default();
        let tries = if start == "restarted" { REPLACE_TRIES } else { 1 };
        let Some(lock) = (0..tries).find_map(|i| {
            if i > 0 { std::thread::sleep(Duration::from_millis(200)) }
            config::lock().ok()
        }) else {
            config::signal("open"); // it is running already, so show that one
            return Ok(());
        };
        config::signalled(); // meant for an earlier one
        gtk::glib::set_prgname(Some(crate::linux::setup::ID)); // Wayland takes the icon of the window from there
        if !config::dir()?.join("settings.json").exists() && !cfg!(debug_assertions) && let Err(e) = autostart::set(true).and_then(|()| Settings::load().save()) {
            eprintln!("does not start at login: {e:#}")
        }
        // GNOME has no place for the icon, so somebody who starts Titip has to see the window.
        (lock, start.is_empty())
    };
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut events = EventLoopBuilder::<Ui>::with_user_event().build();
    #[cfg(target_os = "macos")]
    events.set_activation_policy(ActivationPolicy::Accessory);
    #[cfg(target_os = "macos")]
    let _awake = prevent_app_nap();
    #[cfg(windows)]
    {
        use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
        let proxy = events.create_proxy();
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e { drop(proxy.send_event(Ui::Open)) }
        }));
    }

    let proxy = events.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = proxy.send_event(Ui::Menu(e));
    })));

    let settings = Settings::load();
    #[cfg(target_os = "linux")]
    { crate::linux::look::choose(settings.theme()); crate::linux::look::follow(); }
    let proxy = Mutex::new(events.create_proxy());
    let tell: notes::Tell = Arc::new(move |key, did| drop(proxy.lock().unwrap().send_event(Ui::Note(key, did))));
    let mut app = App {
        notes: vec![], note_reqs: RefCell::default(), tell, notes_blocked: false, next_notes_check: Instant::now(), notes_from: HashMap::new(), notes_again: HashMap::new(), go: (0, String::new()),
        proxy: events.create_proxy(),
        history: History::load(settings.history),
        settings,
        clip: Clipboard::new(),
        tray: None,
        page: None,
        session: 0,
        send: None,
        ready: false,
        server: String::new(), moved: false,
        me: None,
        others: vec![],
        routes: HashMap::new(), mice: HashMap::new(),
        phones: HashMap::new(),
        invite: None,
        invite_guest: false,
        perms: HashMap::new(), can_press: keys::allowed(),
        shares: vec![],
        only: BTreeMap::new(),
        transfers: vec![],
        target: None,
        drop_into: None,
        status: (Status::Wait, "Not set up".into()), said: None,
        local: false,
        notice: String::new(),
        last_local: 0,
        last: None,
        latest: HashMap::new(),
        copies: 0,
        copied: None,
        update: None,
        updating: String::new(),
        next_check: Instant::now() + Duration::from_secs(20),
        stale: Cell::new(Stale::Nothing),
        in_tray: RefCell::default(),
        picking: false,
        #[cfg(not(target_os = "macos"))]
        reading: false,
    };
    // In the background, because macOS may first ask whether Titip can use this folder.
    let (dir, start) = (app.settings.receive_dir.clone(), std::time::SystemTime::now());
    std::thread::spawn(move || crate::folder::clean(&dir, start));
    let has_config = config::dir()?.join("config.json").exists();
    if has_config {
        app.ready = true;
        app.connect(Config::load()?);
    }
    let (mut next_poll, mut next_draw) = (Instant::now(), Instant::now());
    // Here, `ControlFlow::WaitUntil` waits for the next event, however long that takes. This is one.
    #[cfg(target_os = "linux")]
    gtk::glib::timeout_add_local(Duration::from_millis(150), || gtk::glib::ControlFlow::Continue);

    events.run(move |event, target, flow| {
        let _keep = &lock;
        *flow = ControlFlow::Wait;
        let began = Instant::now();
        match event {
            // macOS wants menus and the status item created once the loop is running.
            // A call to the notifications of Windows that takes forever would also hold up the usual end of a program.
            #[cfg(windows)]
            TaoEvent::LoopDestroyed => {
                if cfg!(debug_assertions) { eprintln!("quitting") }
                app.tray = None; // otherwise its icon stays until the pointer touches it
                crate::win::end();
            }
            TaoEvent::NewEvents(StartCause::Init) => {
                #[cfg(target_os = "macos")]
                app_menu().unwrap_or_else(|e| eprintln!("no menu: {e}"));
                #[cfg(target_os = "macos")]
                crate::mac_notes::start(&app.tell);
                app.tray = tray().map_err(|e| eprintln!("no menu bar icon: {e}")).ok();
                app.show_recent();
                app.show_status();
                #[cfg(target_os = "linux")]
                if by_hand { app.open(target) }
                if !has_config || (cfg!(debug_assertions) && std::env::var_os("TITIP_TEST_JS").is_some()) {
                    app.open(target);
                }
            }
            // Opened again from Finder, Spotlight or the Dock. Menu bar managers and a full menu
            // bar can hide the icon, so everything must work without it.
            TaoEvent::Reopen { .. } => app.open(target),
            #[cfg(windows)]
            TaoEvent::UserEvent(Ui::Open) => app.open(target),
            TaoEvent::UserEvent(Ui::Net(session, e)) if session == app.session => app.on_net(e),
            TaoEvent::UserEvent(Ui::Menu(e)) => match e.id.0.as_str() {
                "quit" => *flow = ControlFlow::Exit,
                "open" => app.open(target),
                "send" => app.send_clipboard(None),
                "pause" => app.set_auto_send(!app.settings.auto_send),
                "update" => {
                    app.open(target);
                    if app.update.is_none() { app.check_update(true) }
                }
                "add" => {
                    app.open(target);
                    app.invite_guest = false;
                    app.command(Cmd::Invite(false));
                }
                "mice-pause" => app.pause_mouse(!app.settings.mouse_paused),
                id => if let Some(id) = id.strip_prefix("clip-") { app.copy_clip(&id.to_owned()) } else if let Some(id) = id.strip_prefix("mouse-") {
                    app.share_mouse(id, app.settings.mouse_off.contains(id));
                }
            },
            TaoEvent::UserEvent(Ui::Quit) => *flow = ControlFlow::Exit,
            TaoEvent::UserEvent(Ui::Note(key, did)) => app.on_did(key, did, Some(target)),
            TaoEvent::UserEvent(Ui::Page(d)) => app.on_page(d),
            TaoEvent::UserEvent(Ui::Checked(r, asked)) => app.on_checked(r, asked),
            TaoEvent::UserEvent(Ui::Copied { got, copy, to }) => app.on_copied(got, copy, to),
            TaoEvent::UserEvent(Ui::Arrived { id, ts, from, got }) => app.on_arrived(id, ts, from, got),
            #[cfg(not(target_os = "macos"))]
            TaoEvent::UserEvent(Ui::Picked(what, got)) => app.on_picked(what, got),
            #[cfg(not(target_os = "macos"))]
            TaoEvent::UserEvent(Ui::Read(got, why)) => {
                app.reading = false;
                app.on_read(got, why);
            }
            TaoEvent::UserEvent(Ui::Small { id, data }) => if let Some((_, view)) = &app.page {
                let _ = view.evaluate_script(&format!("small({}, {})", json!(id), json!(data)));
            },
            TaoEvent::UserEvent(Ui::Installed(r)) => match r.and_then(|_| updates::restart_after_exit().map_err(|e| format!("{e:#}"))) {
                Ok(()) => *flow = ControlFlow::Exit,
                Err(e) => {
                    app.updating.clear();
                    app.notice = format!("The update was not installed: {e}");
                    app.show_status();
                }
            },
            TaoEvent::UserEvent(Ui::Dropped(paths)) => match app.drop_into.clone() {
                Some((to, dir)) => app.send_files(paths, Some(to), Some(dir)),
                None => app.send_files(paths, app.target.clone(), None),
            },
            TaoEvent::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                app.page = None;
                app.drop_into = None;
                app.cancel_invite();
                #[cfg(target_os = "macos")]
                target.set_activation_policy_at_runtime(ActivationPolicy::Accessory);
            }
            _ => {}
        }
        if Instant::now() >= next_poll {
            next_poll = Instant::now() + POLL;
            app.poll();
            app.ask_notes_again();
            // The user may be allowing them in the settings right now.
            if app.notes_blocked && app.page.is_some() && Instant::now() >= app.next_notes_check {
                app.next_notes_check = Instant::now() + Duration::from_secs(2);
                notes::check(&app.tell);
            }
            #[cfg(not(target_os = "macos"))]
            match config::signalled().as_deref() {
                Some("open") => app.open(target),
                Some("quit") => *flow = ControlFlow::Exit,
                _ => {}
            }
        }
        // Many things can change at once, and drawing takes longer than that.
        if app.stale.get() != Stale::Nothing && Instant::now() >= next_draw {
            app.draw();
            next_draw = Instant::now() + DRAW;
        }
        // Meanwhile the window does not react. Dialogs on the Mac count, too, but there that is expected.
        if began.elapsed() > SLOW && cfg!(windows) { eprintln!("the window had to wait for {} ms", began.elapsed().as_millis()) }
        if *flow != ControlFlow::Exit {
            *flow = ControlFlow::WaitUntil(if app.stale.get() == Stale::Nothing { next_poll } else { next_poll.min(next_draw) });
        }
    })
}

impl App {
    fn connect(&mut self, cfg: Config) {
        self.disconnect();
        (self.server, self.moved) = (cfg.relay.clone(), cfg.moved);
        self.status = (Status::Wait, "Connecting…".into());
        let last_seen = config::dir().ok().and_then(|d| fs::read_to_string(d.join("last-seen")).ok());
        let (session, proxy) = (self.session, Mutex::new(self.proxy.clone()));
        let (client, send) = Client::new(cfg, last_seen, self.settings.receive_dir.clone(),
            Arc::new(move |e| drop(proxy.lock().unwrap().send_event(Ui::Net(session, e)))));
        let _ = send.send(Cmd::Places(self.settings.mouse()));
        let _ = send.send(Cmd::Lan(self.settings.lan));
        self.send = Some(send);
        let run = move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build()
                .expect("tokio runtime").block_on(client.run());
        };
        std::thread::Builder::new().name("net".into()).spawn(run).expect("a new thread");
    }

    /// Ends the connection and forgets everything about the group.
    fn disconnect(&mut self) {
        self.session += 1;
        self.send = None;
        self.me = None;
        self.others.clear();
        self.routes.clear();
        self.mice.clear();
        self.phones.clear();
        for n in std::mem::take(&mut self.notes) { notes::remove(&n.key) }
        self.invite = None;
        self.target = None;
        self.drop_into = None;
    }

    /// Looks for a new version. Problems are only shown if the user `asked`.
    fn check_update(&mut self, asked: bool) {
        self.next_check = Instant::now() + UPDATE_EVERY;
        if !self.updating.is_empty() { return }
        self.updating = "Looking for a new version…".into();
        let proxy = self.proxy.clone();
        in_background(async move {
            let r = updates::check().await.map_err(|e| format!("{e:#}"));
            let _ = proxy.send_event(Ui::Checked(r, asked));
        });
        self.show_status();
    }

    fn on_checked(&mut self, r: Result<Option<Update>, String>, asked: bool) {
        self.updating.clear();
        match r {
            Ok(u) => {
                if u.is_none() && asked { self.notice = "This is the newest version.".into() }
                self.update = u;
            }
            Err(e) => {
                eprintln!("cannot look for updates: {e}");
                if asked { self.notice = format!("Cannot look for a new version: {e}") }
            }
        }
        self.show_status();
    }

    fn install_update(&mut self) {
        let Some(u) = self.update.clone().filter(|_| self.updating.is_empty()) else { return };
        self.updating = format!("Installing {}…", u.version);
        let proxy = self.proxy.clone();
        in_background(async move {
            let r = updates::install(&u).await.map_err(|e| format!("{e:#}"));
            let _ = proxy.send_event(Ui::Installed(r));
        });
    }

    /// Says this instead of "Connected" for a moment.
    fn say(&mut self, what: &str) {
        self.status = (Status::On, what.into());
        self.said = Some(Instant::now());
    }

    /// What to say about the connection.
    fn shown(&self) -> (Status, &str) {
        if self.ready && self.local && self.status.0 == Status::Wait { return (Status::On, "Local network only") }
        (self.status.0, &self.status.1)
    }

    fn command(&self, c: Cmd) {
        if let Some(s) = &self.send {
            let _ = s.send(c);
        }
    }

    fn on_net(&mut self, e: Event) {
        match e {
            Event::Local(on) => {
                self.local = on;
                if on { self.find_notes() }
            }
            Event::Connecting => self.status = (Status::Wait, "Connecting…".into()),
            Event::Connected => {
                // A new group exists once its creator has connected. Joining takes one more step.
                self.ready |= self.others.is_empty();
                let text = if self.ready { "Connected" } else { "Waiting for the other device…" };
                self.status = (Status::On, text.into());
                self.find_notes();
            }
            Event::Offline(why) => {
                eprintln!("offline: {why}");
                if self.ready {
                    self.status = (Status::Wait, "Offline, retrying…".into());
                } else {
                    self.setup_failed(format!("Cannot reach the server: {why}"));
                }
            }
            Event::Rejected => {
                eprintln!("refused by the relay");
                if self.ready {
                    self.status = (Status::Error, "This computer was removed from the group".into());
                } else if self.others.is_empty() {
                    self.setup_failed("The server does not accept this access key.".into());
                } else {
                    self.setup_failed("This code was already used, replaced, or is older than \
                        five minutes. Show a new one.".into());
                }
            }
            Event::Joined(name) => {
                self.ready = true;
                self.invite = None;
                self.status = (Status::On, "Connected".into());
                self.notice = format!("Paired with {name}");
            }
            Event::Devices { me, others, shares, only } => {
                self.only = only;
                self.shares = shares;
                if self.target.as_ref().is_some_and(|t| !others.iter().any(|(d, p)| d.id == *t && p.files)) {
                    self.target = None;
                }
                self.me = Some(me);
                self.perms = others.iter().map(|(d, p)| (d.id.clone(), *p)).collect();
                self.others = others.into_iter().map(|(d, _)| d).collect();
                let gone = |n: &Shown| !self.perms.get(&n.on).is_some_and(|p| p.notes && !p.guest);
                self.notes.iter().filter(|n| gone(n)).for_each(|n| notes::remove(&n.key));
                self.notes.retain(|n| !gone(n));
            }
            Event::Route { device, route } => {
                self.routes.insert(device, route);
            }
            Event::Mouse { device, how } => if { if cfg!(debug_assertions) { eprintln!("mouse: {how}") } self.mice.insert(device, how) == Some(how) } { return },
            Event::Phone { device, phone, computer, state } => {
                if !state.notes || computer {
                    self.notes_from.remove(&device);
                    self.notes_again.remove(&device);
                } else if self.notes_from.insert(device.clone(), state.since) != Some(state.since) {
                    self.ask_note(&device, "", json!({ "do": "list" }), format!("list {device}"));
                }
                let new = (phone, computer, state);
                if self.phones.get(&device) == Some(&new) {
                    return;
                }
                self.phones.insert(device, new);
            }
            Event::Invite(code) => self.invite = Some((code, Instant::now())),
            Event::Sent => self.say("Clipboard sent"),
            Event::Seen(id) => return seen(&id),
            Event::Image { id, ts, from, path, .. } => {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let got = Image::read(&path).and_then(|p| Ok((history::png(&p)?, p))).map(|(data, p)| (p, data));
                    if got.is_err() { let _ = fs::remove_file(&path); }
                    let _ = proxy.send_event(Ui::Arrived { id, ts, from, got: got.map_err(|e| format!("{e:#}")) });
                });
                return;
            }
            Event::Clip { id, ts, from, text, secret } => {
                seen(&id);
                if self.is_newest(ts, &from) {
                    self.clip.set(&text, secret);
                    self.last = Some(Ok(text.clone()));
                }
                if !secret { self.remember(What::Text(text), &from) }
                self.say("Clipboard received");
            }
            Event::Transfer(t) => {
                if let Progress::Failed(why) = &t.state {
                    eprintln!("transfer failed: {why}");
                }
                match self.transfers.iter_mut().find(|x| x.id == t.id) {
                    Some(x) => {
                        let only_more = x.state == t.state && x.note == t.note;
                        *x = t;
                        if only_more { return self.outdated(Stale::Transfers) }
                    }
                    None => {
                        self.transfers.insert(0, t);
                        self.transfers.truncate(MAX_TRANSFERS);
                    }
                }
            }
            Event::Note { from, note } => self.on_note(from, note),
            Event::Answer { req, answer, direct } => {
                let mark = self.note_reqs.borrow_mut().remove(&req);
                if let Some(mark) = mark { return self.note_answered(&mark, &answer) }
                if cfg!(debug_assertions) {
                    eprintln!("answer {}", if direct { "over the local network" } else { "through the relay" });
                }
                if let Some((_, view)) = &self.page {
                    let _ = view.evaluate_script(&format!("answered({}, {answer})", json!(req)));
                }
                return;
            }
            Event::Left => {
                self.reset();
                self.notice = "This computer has left the group.".into();
            }
            Event::Moved { url, here } => {
                (self.server, self.moved) = (url, true);
                if here { self.notice = "The address was changed. Your other devices follow when they are connected.".into() }
            }
            Event::MoveFailed(why) => self.notice = why,
            Event::Idle => return,
        }
        self.show_status();
    }

    /// This computer may have missed some. The phones answer how they are, and are then asked.
    fn find_notes(&mut self) {
        self.notes_from.clear();
        self.notes_again.clear();
        if self.ready { self.command(Cmd::Check) }
    }

    /// All that a phone shows now. Nothing pops up for these.
    fn on_notes(&mut self, from: &str, all: Vec<Note>) {
        if !self.perms.get(from).is_some_and(|p| p.notes && !p.guest) { return }
        let (mut old, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.notes).into_iter().partition(|n| n.on == from);
        self.notes = rest;
        let (mut keys, mut new) = (vec![], vec![]);
        for note in all.into_iter().take(notes::MAX).map(Note::trimmed) {
            let key = notes::key(from, &note.id);
            keys.push(key.clone());
            let mut x = Shown { key, on: from.into(), note, req: String::new(), how: String::new(), bad: false };
            match old.iter().position(|o| o.key == x.key) {
                Some(i) => { let o = old.remove(i); (x.req, x.how, x.bad) = (o.req, o.how, o.bad) }
                None => new.push(x.note.clone()),
            }
            self.notes.push(x);
        }
        self.notes.sort_by_key(|n| std::cmp::Reverse(n.note.ts));
        old.iter().for_each(|n| notes::remove(&n.key));
        let name = self.others.iter().find(|d| d.id == from).map(|d| d.name.as_str()).unwrap_or("phone");
        notes::restore(from, name, &new, keys, &self.tell);
        self.show_status();
    }

    fn on_note(&mut self, from: String, note: Note) {
        let key = notes::key(&from, &note.id);
        self.notes.retain(|n| n.key != key);
        if note.gone {
            notes::remove(&key);
        } else {
            let name = self.others.iter().find(|d| d.id == from).map(|d| d.name.as_str()).unwrap_or("phone");
            notes::show(&from, name, &note, &self.tell);
            self.notes.insert(0, Shown { key, on: from, note, req: String::new(), how: String::new(), bad: false });
            notes::limit(&mut self.notes, |n| &n.on);
        }
    }

    /// The user did something with a notification, in the system or on the page.
    fn on_did(&mut self, key: String, did: Did, target: Option<&EventLoopWindowTarget<Ui>>) {
        if let Did::Blocked(on) = did {
            if self.notes_blocked != on {
                self.notes_blocked = on;
                if cfg!(debug_assertions) { eprintln!("notifications blocked: {on}") }
                self.show_status();
            }
            return;
        }
        let Some(i) = self.notes.iter().position(|n| n.key == key) else {
            // From before a restart. The phone still knows it.
            if let Some((on, id)) = key.split_once('.') {
                match did {
                    Did::Dismiss => self.ask_note(on, id, json!({ "do": "dismiss" }), String::new()),
                    Did::Act(n, text) => self.ask_note(on, id, json!({ "do": "act", "n": n, "text": text }), format!("note-{key}")),
                    _ => if let Some(t) = target { self.open(t) }
                }
            }
            return;
        };
        let (on, id) = (self.notes[i].on.clone(), self.notes[i].note.id.clone());
        match did {
            Did::Dismiss => {
                self.notes.remove(i);
                self.ask_note(&on, &id, json!({ "do": "dismiss" }), String::new());
            }
            Did::Act(n, text) => {
                let Some(a) = self.notes[i].note.actions.get(n).cloned() else { return };
                let text = text.filter(|t| !t.trim().is_empty());
                if a.reply && text.is_none() {
                    // This desktop has no place for a text, or nothing was typed.
                    self.go = (self.go.0 + 1, key);
                    if let Some(t) = target { self.open(t) }
                } else {
                    let x = &mut self.notes[i];
                    (x.req, x.bad) = (format!("note-{key}"), false);
                    x.how = if a.reply { "Sending…".into() } else { format!("{}…", a.name) };
                    let req = x.req.clone();
                    self.ask_note(&on, &id, json!({ "do": "act", "n": n, "name": a.name, "text": text }), req);
                }
            }
            _ => {
                self.go = (self.go.0 + 1, String::new());
                if let Some(t) = target { self.open(t) }
            }
        }
        self.show_status();
    }

    /// The answer comes back with a `req` that starts with `mark`, if there is one.
    fn ask_note(&self, on: &str, id: &str, mut ask: Value, mark: String) {
        (ask["what"], ask["id"]) = ("note".into(), id.into());
        // The phone carries out every `req` once, and expects 32 hexadecimal digits.
        let req = config::random_hex::<16>();
        if !mark.is_empty() { self.note_reqs.borrow_mut().insert(req.clone(), mark); }
        self.command(Cmd::Ask { on: on.into(), req, ask });
    }

    /// The question or its answer can get lost while both devices stay connected.
    fn ask_notes_again(&mut self) {
        let now = Instant::now();
        let due: Vec<_> = self.notes_again.iter().filter(|(d, a)| now >= a.0 && !self.notes_from.contains_key(*d))
            .map(|(d, _)| d.clone()).collect();
        for d in due {
            let since = self.phones.get(&d).filter(|(_, computer, s)| s.notes && !computer).map(|p| p.2.since);
            let Some(since) = since.filter(|_| self.routes.get(&d) != Some(&Route::Offline)) else {
                self.notes_again.remove(&d); // it says so when it is back
                continue;
            };
            self.notes_from.insert(d.clone(), since);
            self.ask_note(&d, "", json!({ "do": "list" }), format!("list {d}"));
        }
    }

    fn note_answered(&mut self, mark: &str, answer: &Value) {
        if let Some(from) = mark.strip_prefix("list ") {
            match serde_json::from_value(answer["notes"].clone()) {
                Ok(all) => {
                    self.notes_again.remove(from);
                    self.on_notes(from, all);
                }
                Err(_) => {
                    // Asked when it says that it is there, but it may never have been away.
                    self.notes_from.remove(from);
                    let n = self.notes_again.get(from).map_or(0, |a| a.1);
                    let wait = Duration::from_secs((5 << n.min(6)).min(300));
                    self.notes_again.insert(from.into(), (Instant::now() + wait, n + 1));
                }
            }
            return;
        }
        let error = answer["error"].as_str().map(str::to_owned);
        if let Some(x) = self.notes.iter_mut().find(|n| n.req == mark) {
            x.req.clear();
            x.bad = error.is_some();
            x.how = error.clone().unwrap_or_else(|| "Done".into());
        }
        if let Some(why) = error {
            if self.page.is_none() {
                // Nobody would see it otherwise, and think that it was sent.
                let n = Note { id: config::random_hex::<8>(), title: "The phone did not do that".into(), text: why.clone(), ..Note::default() };
                notes::show("titip", "Titip", &n, &self.tell);
            }
            self.notice = why;
        }
        self.show_status();
    }

    fn setup_failed(&mut self, why: String) {
        self.disconnect();
        self.status = (Status::Wait, "Not set up".into());
        self.local = false;
        self.notice = why;
    }

    fn reset(&mut self) {
        self.disconnect();
        self.ready = false;
        self.transfers.clear();
        self.status = (Status::Wait, "Not set up".into());
        self.local = false;
        for f in ["config.json", "last-seen"] {
            if let Ok(d) = config::dir() {
                let _ = fs::remove_file(d.join(f));
            }
        }
    }

    fn on_page(&mut self, d: Do) {
        if !matches!(d, Do::Ready | Do::Target { .. } | Do::DropInto { .. } | Do::Ask { .. } | Do::Check) {
            self.notice.clear();
        }
        match d {
            Do::Ready => {
                // Lets the end-to-end check use the real page in debug builds.
                #[cfg(debug_assertions)]
                if let (Ok(js), Some((_, view))) = (std::env::var("TITIP_TEST_JS"), &self.page) {
                    let _ = view.evaluate_script(&format!("{{{js}}}")); // a block, so names cannot clash
                }
            }
            Do::CopyCode => {
                if let Some((code, _)) = &self.invite {
                    self.clip.set(code, true); // not sent on, because this app set it
                    self.notice = "Code copied. It works once.".into();
                }
            }
            Do::Create { server, key, name } if !self.ready => {
                match Config::new(server.trim(), key.trim(), name.trim()) {
                    Ok(c) => self.connect(c),
                    Err(e) => self.notice = format!("{e:#}"),
                }
            }
            Do::Join { code, name } if !self.ready => match Config::from_pairing(&code, name.trim()) {
                Ok(c) => self.connect(c),
                Err(e) => self.notice = format!("{e:#}"),
            },
            Do::Create { .. } | Do::Join { .. } => {}
            Do::CancelSetup if !self.ready => self.setup_failed(String::new()),
            Do::CancelSetup => {}
            Do::Invite => {
                self.invite_guest = false;
                if self.status.0 != Status::On {
                    self.notice = "The code appears as soon as the server can be reached.".into();
                }
                self.command(Cmd::Invite(false));
            }
            Do::InviteAs { guest } => {
                self.invite_guest = guest;
                self.command(Cmd::InviteAs(guest));
            }
            Do::Role { id, guest } => self.command(Cmd::Role { id, guest }),
            // Without a folder there would be nothing to see, so that comes first.
            Do::Allow { id, what, on: true } if what == "browse" && self.shares.is_empty() => self.pick(Pick::Share(Some(id))),
            Do::Allow { id, what, on } => {
                if on && (what == "control" || what == "pointer") { keys::request() }
                let notes = on && what == "notes";
                self.command(Cmd::Allow { id, what, on });
                if notes { self.find_notes() } // they were not taken until now
            }
            Do::Note { key, act, text } => {
                if act.is_none() { notes::remove(&key) }
                return self.on_did(key, act.map_or(Did::Dismiss, |n| Did::Act(n, text)), None);
            }
            Do::ClearNotes { on } => for key in self.notes.iter().filter(|n| on.as_ref().is_none_or(|on| *on == n.on)).map(|n| n.key.clone()).collect::<Vec<_>>() {
                notes::remove(&key);
                self.on_did(key, Did::Dismiss, None);
            },
            Do::NoteSettings => notes::open_settings(),
            Do::KeySettings => keys::open_settings(),
            Do::Seen => {} // the notice was cleared above
            Do::CheckUpdate => self.check_update(true),
            Do::InstallUpdate => self.install_update(),
            Do::Updates { on } => {
                self.settings.updates = on;
                self.save_settings();
            }
            Do::Share => self.pick(Pick::Share(None)),
            Do::Folders { id, folders } => self.command(Cmd::ShowOnly { id, folders }),
            Do::Unshare { path } => self.command(Cmd::Unshare(path)),
            Do::CancelInvite => self.cancel_invite(),
            Do::Remove { id } => self.command(Cmd::Remove(id)),
            Do::SendClipboard { to } => self.send_clipboard(to),
            Do::CopyClip { id } => self.copy_clip(&id),
            Do::SendClip { id, to } => if let Some(i) = self.history.get(&id) {
                self.command(match (i.what.clone(), to) {
                    (What::Text(text), Some(to)) => Cmd::ClipTo { to, text },
                    (What::Text(t), None) => Cmd::Clip(t),
                    (What::Image(p), to) => return self.send_picture(&p, to),
                });
            },
            Do::DeleteClip { id } => {
                self.history.remove(&id);
                self.show_recent();
            }
            Do::ClearClips => {
                self.history.clear();
                self.show_recent();
            }
            Do::History { on } => {
                self.settings.history = on;
                self.history.set(on);
                self.show_recent();
                self.save_settings();
            }
            Do::Small { id } => {
                let Some(What::Image(p)) = self.history.get(&id).map(|i| i.what.clone()) else { return };
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    use base64::{Engine, engine::general_purpose::STANDARD};
                    let made = p.path().and_then(|f| crate::browse::preview(&f, 480));
                    let _ = proxy.send_event(Ui::Small { id, data: made.map(|b| STANDARD.encode(b)).unwrap_or_default() });
                });
                return;
            }
            Do::PickFiles { to } => self.pick(Pick::Send { to, dir: None }),
            Do::Upload { to, dir } => self.pick(Pick::Send { to: Some(to), dir: Some(dir) }),
            // The page shows these by itself, so there is nothing to update.
            Do::Check => {
                self.command(Cmd::Check);
                if self.can_press == keys::allowed() { return }
                self.can_press = !self.can_press; // the user changed it in the system settings
            }
            Do::Quit => return drop(self.proxy.send_event(Ui::Quit)),
            Do::Ask { on, req, ask } => return self.command(Cmd::Ask { on, req, ask }),
            Do::View { view, sort, reverse, columns } => {
                (self.settings.view, self.settings.sort, self.settings.reverse, self.settings.columns) = (view, sort, reverse, columns);
                self.save_settings();
            }
            Do::Fetch { on, files } => {
                for f in files {
                    let on = on.clone();
                    self.command(if f.dir { Cmd::FetchFolder { on, path: f.path } }
                        else { Cmd::Fetch { on, path: f.path, size: f.size, time: f.time } });
                }
            }
            Do::Cancel { id } => self.command(Cmd::Cancel(id)),
            Do::DropInto { at } => {
                self.drop_into = at;
                return;
            }
            Do::Target { to } => self.target = to,
            Do::Show { id } => {
                if let Some(p) = self.transfers.iter().find(|t| t.id == id).and_then(|t| t.path.as_ref()) {
                    #[cfg(target_os = "linux")]
                    crate::linux::setup::reveal(p);
                    #[cfg(windows)]
                    crate::win::setup::reveal(p);
                    #[cfg(target_os = "macos")]
                    let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
                }
            }
            Do::AutoSend { on } => self.set_auto_send(on),
            Do::Lan { on } => {
                self.settings.lan = on;
                self.command(Cmd::Lan(on));
                self.command(Cmd::Check);
                self.save_settings();
            }
            Do::Place { id, edge } => {
                self.mice.remove(&id);
                if edge.is_some() { Self::ask_for_mouse() }
                let other = self.settings.place(&id, edge);
                self.mouse_changed(other);
            }
            Do::PauseMouse { on } => self.pause_mouse(on),
            Do::ShareMouse { id, on } => self.share_mouse(&id, on),
            Do::Speed { id, speed } => {
                if speed == 1.0 { self.settings.speeds.remove(&id); } else { self.settings.speeds.insert(id, speed); }
                self.command(Cmd::Places(self.settings.mouse()));
                self.save_settings();
            }
            Do::Swap { on } => {
                self.settings.swap = on;
                self.command(Cmd::Places(self.settings.mouse()));
                self.save_settings();
            }
            Do::Theme { theme } => {
                self.settings.theme = theme;
                #[cfg(target_os = "linux")]
                crate::linux::look::choose(self.settings.theme());
                if let Some((window, _)) = &self.page {
                    window.set_theme(self.settings.theme());
                }
                self.save_settings();
            }
            Do::Login { on } => {
                if let Err(e) = autostart::set(on) {
                    self.notice = format!("Cannot change this: {e:#}");
                }
            }
            Do::PickDir => self.pick(Pick::ReceiveIn),
            Do::Move { url } => {
                self.notice = "Looking for the server…".into();
                self.command(Cmd::Move(url));
            }
            Do::Rename { name } => self.command(Cmd::Rename(name)),
            // A device that was already removed has nobody to tell.
            Do::Leave if self.status.0 == Status::Error => self.reset(),
            Do::Leave => {
                self.command(Cmd::Leave);
                self.status = (Status::Wait, "Leaving…".into());
            }
        }
        self.show_status();
    }

    /// Lets the user choose files or a folder. `on_picked` gets them.
    fn pick(&mut self, what: Pick) {
        if std::mem::replace(&mut self.picking, true) { return }
        let dialog = rfd::FileDialog::new();
        #[cfg(not(target_os = "macos"))]
        let dialog = match &self.page { Some((window, _)) => dialog.set_parent(window), None => dialog };
        let start = self.settings.receive_dir.clone();
        let ask = move || {
            let got = match &what {
                Pick::Send { dir, .. } => Ok(dialog.set_title(if dir.is_some() { "Add Files" } else { "Send Files" }).pick_files().unwrap_or_default()),
                Pick::ReceiveIn => Ok(dialog.set_directory(start).pick_folder().into_iter().collect()),
                Pick::Share(_) => dialog.set_title("Share a Folder").set_directory(start).pick_folder().map(|f| crate::browse::can_share(&f))
                    .transpose().map(|f| f.into_iter().collect()).map_err(|e| format!("This folder is not shared: {e:#}")),
            };
            (what, got)
        };
        // macOS only allows dialogs on the main thread, and keeps the window alive meanwhile. The others need their own for that.
        #[cfg(target_os = "macos")]
        {
            let (what, got) = ask();
            self.on_picked(what, got);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                let (what, got) = ask();
                let _ = proxy.send_event(Ui::Picked(what, got));
            });
        }
    }

    fn on_picked(&mut self, what: Pick, got: Result<Vec<PathBuf>, String>) {
        self.picking = false;
        match got {
            Err(why) => self.notice = why,
            Ok(files) => match (what, files.first().cloned()) {
                (_, None) => {} // cancelled
                (Pick::Send { to, dir }, _) => self.send_files(files, to, dir),
                (Pick::Share(browser), Some(f)) => {
                    self.command(Cmd::Share(f));
                    // Without a folder there would have been nothing to see.
                    if let Some(id) = browser { self.command(Cmd::Allow { id, what: "browse".into(), on: true }) }
                }
                (Pick::ReceiveIn, Some(d)) => {
                    self.settings.receive_dir = d.clone();
                    self.command(Cmd::ReceiveIn(d));
                    self.save_settings();
                }
            },
        }
        self.show_status();
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save() {
            self.notice = format!("Cannot save the settings: {e:#}");
        }
    }

    /// The system has to allow it. Linux has another question for this, which comes once the other computer is there.
    fn ask_for_mouse() {
        #[cfg(not(target_os = "linux"))]
        keys::request();
        #[cfg(target_os = "linux")]
        crate::input::allow_again();
    }

    fn share_mouse(&mut self, id: &str, on: bool) {
        if on { Self::ask_for_mouse() }
        if cfg!(debug_assertions) { eprintln!("share the mouse: {on}") }
        self.mice.remove(id);
        let other = self.settings.share_mouse(id, on);
        self.mouse_changed(other);
    }

    /// Stops for all computers, and goes on with the same ones later.
    fn pause_mouse(&mut self, on: bool) {
        if !on { Self::ask_for_mouse() }
        self.mice.clear();
        self.settings.mouse_paused = on;
        self.mouse_changed(None);
    }

    /// `other` had to give way, because it is on the same side.
    fn mouse_changed(&mut self, other: Option<String>) {
        if let Some(d) = other.and_then(|o| self.others.iter().find(|d| d.id == o)) {
            self.notice = format!("“{}” is on the same side, so it no longer shares this mouse and keyboard.", d.name);
        }
        self.command(Cmd::Places(self.settings.mouse()));
        self.save_settings();
        self.show_status();
    }

    /// For the menu: the computers that have a place, and whether they share the mouse.
    fn mouse_menu(&self) -> Vec<(String, String, bool)> {
        self.others.iter().filter_map(|d| {
            let side = match self.settings.places.get(&d.id)? { Edge::Left => "left", Edge::Right => "right", Edge::Above => "above", Edge::Below => "below" };
            Some((format!("mouse-{}", d.id), format!("{} ({side})", d.name).replace('&', "&&"), !self.settings.mouse_off.contains(&d.id)))
        }).collect()
    }

    fn set_auto_send(&mut self, on: bool) {
        self.settings.auto_send = on;
        self.save_settings();
        self.show_status();
    }

    fn cancel_invite(&mut self) {
        if self.invite.take().is_some() {
            self.command(Cmd::CancelInvite);
        }
    }

    fn send_files(&mut self, paths: Vec<PathBuf>, to: Option<String>, dir: Option<String>) {
        for path in paths {
            self.command(Cmd::SendFile { path, to: to.clone(), dir: dir.clone() });
        }
    }

    fn send_clipboard(&mut self, to: Option<String>) { self.read(Read::Send(to)) }

    /// Looks what is on the clipboard. `on_read` gets it.
    fn read(&mut self, why: Read) {
        #[cfg(target_os = "macos")]
        self.on_read(self.clip.read(), why);
        // Here the program that owns the clipboard may only make its content now, and can take long for that.
        #[cfg(not(target_os = "macos"))]
        {
            if matches!(why, Read::Copied(..)) && self.reading { return }
            self.reading = true;
            let (clip, proxy) = (self.clip.clone(), self.proxy.clone());
            std::thread::spawn(move || drop(proxy.send_event(Ui::Read(clip.read(), why))));
        }
    }

    fn on_read(&mut self, got: Content, why: Read) {
        match why {
            Read::Send(to) => self.send_read(got, to),
            // Something else may have been copied, or have come, in the meantime.
            Read::Copied(since, copy) => if copy == self.copies && self.copied.is_some() { self.take_read(got, since) },
        }
    }

    fn send_read(&mut self, got: Content, to: Option<String>) {
        match got {
            Content::Nothing => self.notice = "There is no text or picture on the clipboard.".into(),
            Content::Private => self.notice = "This is marked as private, so it is not sent.".into(),
            Content::Text(t) if t.len() > MAX_TEXT => self.notice = "The text is too large to send.".into(),
            Content::Text(t) => {
                self.last_local = now_ms();
                self.last = Some(Ok(t.clone()));
                self.command(match to { Some(to) => Cmd::ClipTo { to, text: t }, None => Cmd::Clip(t) });
            }
            Content::Picture(data, ext) => self.take_picture(data, ext, to.map_or(SendTo::Shared, SendTo::One)),
        }
        self.show_status();
    }

    /// Whether what another device has copied belongs on the clipboard now.
    fn is_newest(&mut self, ts: u64, from: &str) -> bool {
        let last = self.latest.entry(from.into()).or_default();
        // Keep something copied here after the other device sent its clip.
        // Five seconds allow for clocks that differ a little.
        if ts < *last || ts + 5000 < self.last_local {
            return false;
        }
        *last = ts;
        self.copied = None; // a clipboard that is replaced needs no reading
        true
    }

    /// Puts something on the list, from a device or, without one, from here.
    fn remember(&mut self, what: What, from: &str) {
        let name = self.others.iter().find(|d| d.id == from).map(|d| d.name.clone()).unwrap_or_default();
        self.history.add(what, &name, now_ms());
        self.show_recent();
    }

    /// Makes a file of a copied picture, which can take a moment.
    fn take_picture(&self, data: Vec<u8>, ext: &'static str, to: SendTo) {
        let (proxy, copy) = (self.proxy.clone(), self.copies);
        std::thread::spawn(move || {
            let got = history::keep(&data, ext).map_err(|e| format!("{e:#}"));
            let _ = proxy.send_event(Ui::Copied { got, copy, to });
        });
    }

    fn on_copied(&mut self, got: Result<Image, String>, copy: u64, to: SendTo) {
        let auto = matches!(to, SendTo::Auto);
        match got {
            Ok(p) => {
                let known = self.last == Some(Err(p.hash.clone()));
                self.remember(What::Image(p.clone()), "");
                match to {
                    SendTo::Auto if known || copy != self.copies || !self.settings.auto_send || !self.ready => {}
                    SendTo::One(to) => self.send_picture(&p, Some(to)),
                    _ => self.send_picture(&p, None),
                }
            }
            Err(e) if auto && !e.contains("larger") => eprintln!("a copied picture is left out: {e}"),
            Err(e) => self.notice = format!("The picture was not sent: {e}"),
        }
        self.show_status();
    }

    fn send_picture(&mut self, p: &Image, to: Option<String>) {
        if to.is_none() { self.last = Some(Err(p.hash.clone())) }
        if let Ok(path) = p.path() {
            self.command(Cmd::Image { path, format: p.format().into(), to });
        }
    }

    fn on_arrived(&mut self, id: String, ts: u64, from: String, got: Result<(Image, Vec<u8>), String>) {
        if !id.is_empty() { seen(&id) }
        match got {
            Ok((p, data)) => {
                if self.is_newest(ts, &from) {
                    self.clip.set_png(&data);
                    self.last = Some(Err(p.hash.clone()));
                }
                self.remember(What::Image(p), &from);
                self.say("Clipboard received");
            }
            Err(e) => eprintln!("a received picture is left out: {e}"),
        }
        self.show_status();
    }

    /// Puts something from the list on the clipboard again, as if it had been copied now.
    fn copy_clip(&mut self, id: &str) {
        let Some(i) = self.history.get(id).cloned() else { return };
        let share = self.settings.auto_send && self.ready;
        match &i.what {
            What::Text(t) => {
                self.clip.set(t, false);
                self.last = Some(Ok(t.clone()));
                if share { self.command(Cmd::Clip(t.clone())) }
            }
            What::Image(p) => match history::png(p) {
                Ok(data) => {
                    self.clip.set_png(&data);
                    if share { self.send_picture(p, None) }
                }
                Err(e) => {
                    self.notice = format!("This picture cannot be copied: {e:#}");
                    return self.show_status();
                }
            },
        }
        (self.copied, self.last_local) = (None, now_ms());
        self.copies += 1;
        self.history.add(i.what, &i.from, now_ms());
        self.show_recent();
        self.show_status();
    }

    /// Brings the list in the menu up to date.
    fn show_recent(&self) {
        let Some(t) = &self.tray else { return };
        while t.recent.remove_at(0).is_some() {}
        for i in self.history.items.iter().take(IN_MENU) {
            let label = match &i.what {
                What::Text(t) => {
                    let line = t.split_whitespace().take(20).collect::<Vec<_>>().join(" ");
                    let short: String = line.chars().take(48).collect();
                    // A single & would mark a key.
                    format!("{short}{}", if short.len() < line.len() { "…" } else { "" }).replace('&', "&&")
                }
                What::Image(p) => format!("Picture, {} × {}", p.width, p.height),
            };
            let _ = t.recent.append(&MenuItem::with_id(format!("clip-{}", i.id), label, true, None));
        }
        t.recent.set_enabled(!self.history.items.is_empty());
    }

    fn poll(&mut self) {
        // In tests, each new line of this file is something the page asks for. Timers in a hidden window hardly run.
        if cfg!(debug_assertions) && let Some(f) = std::env::var_os("TITIP_DO") {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static DONE: AtomicUsize = AtomicUsize::new(0);
            for l in fs::read_to_string(f).unwrap_or_default().lines().skip(DONE.load(Ordering::Relaxed)) {
                DONE.fetch_add(1, Ordering::Relaxed);
                match serde_json::from_str(l) { Ok(d) => self.on_page(d), Err(e) => eprintln!("not understood: {l}: {e}") }
            }
        }
        if self.settings.updates && Instant::now() >= self.next_check && !cfg!(debug_assertions) {
            self.check_update(false);
        }
        if self.said.is_some_and(|t| t.elapsed() >= SAY) {
            self.said = None;
            // Unless something else has happened since.
            if self.status.1.starts_with("Clipboard ") {
                self.status = (Status::On, "Connected".into());
                self.show_status();
            }
        }
        if self.invite.as_ref().is_some_and(|(_, at)| at.elapsed().as_secs() >= INVITE_TTL_S) {
            self.invite = None;
            self.show_status();
        }
        if self.clip.changed() {
            self.last_local = now_ms();
            self.copies += 1;
            self.copied = Some(Instant::now());
        }
        let Some(since) = self.copied.map(|t| t.elapsed()).filter(|&d| d >= SETTLE) else { return };
        self.read(Read::Copied(since, self.copies));
    }

    fn take_read(&mut self, got: Content, since: Duration) {
        let share = self.settings.auto_send && self.ready;
        #[cfg(all(target_os = "linux", debug_assertions))]
        eprintln!("copied: {}, shared: {share}, again: {}", match &got { Content::Nothing => "nothing".into(), Content::Private => "private".into(), Content::Text(t) => format!("text of {}", t.len()), Content::Picture(d, x) => format!("{x} of {}", d.len()) },
            matches!(&got, Content::Text(t) if self.last.as_ref() == Some(&Ok(t.clone()))));
        match got {
            Content::Nothing if since <= GIVE_UP => return,
            Content::Nothing | Content::Private => {}
            Content::Text(t) if t.len() > MAX_TEXT => if share {
                self.notice = "The last copy was too large to send.".into();
            },
            Content::Text(t) => {
                if share && self.last.as_ref() != Some(&Ok(t.clone())) {
                    self.last = Some(Ok(t.clone()));
                    self.command(Cmd::Clip(t.clone()));
                }
                self.remember(What::Text(t), "");
            }
            Content::Picture(data, ext) => if share || self.history.is_on() {
                self.take_picture(data, ext, SendTo::Auto);
            },
        }
        self.copied = None;
        self.show_status();
    }

    fn open(&mut self, target: &EventLoopWindowTarget<Ui>) {
        #[cfg(target_os = "linux")]
        crate::linux::notes::use_permit();
        #[cfg(target_os = "macos")]
        target.set_activation_policy_at_runtime(ActivationPolicy::Regular);
        if self.page.is_none() {
            match self.build_page(target) {
                Ok(p) => self.page = Some(p),
                Err(e) => return eprintln!("cannot open the window: {e:#}"),
            }
        }
        if let Some((w, _)) = &self.page {
            w.set_minimized(false);
            w.set_focus();
        }
    }

    fn build_page(&self, target: &EventLoopWindowTarget<Ui>) -> Result<(Window, WebView)> {
        let hidden = cfg!(debug_assertions) && std::env::var_os("TITIP_TEST_JS").is_some() && std::env::var_os("TITIP_SHOW").is_none();
        let window = WindowBuilder::new()
            .with_title("Titip")
            .with_inner_size(LogicalSize::new(920.0, 640.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0))
            .with_visible(!hidden)
            .with_theme(self.settings.theme());
        #[cfg(windows)]
        let window = {
            use tao::{dpi::PhysicalSize, platform::windows::{IconExtWindows, WindowBuilderExtWindows}, window::Icon};
            let icon = |n| Icon::from_resource(1, Some(PhysicalSize::new(n, n))).ok(); // from build.rs
            window.with_window_icon(icon(32)).with_taskbar_icon(icon(48))
        };
        let window = window.build(target)?;
        let (ipc, drop_) = (self.proxy.clone(), self.proxy.clone());
        // Next to the settings. Otherwise Windows makes a folder beside the program.
        #[cfg(windows)]
        let mut context = wry::WebContext::new(config::dir().ok().map(|d| d.join("window")));
        #[cfg(windows)]
        let view = WebViewBuilder::new_with_web_context(&mut context);
        #[cfg(not(windows))]
        let view = WebViewBuilder::new();
        let view = view
            .with_html(include_str!(env!("TITIP_PAGE")))
            .with_ipc_handler(move |r| match serde_json::from_str(r.body()) {
                Ok(d) => drop(ipc.send_event(Ui::Page(d))),
                Err(e) => eprintln!("page: {e}: {}", if cfg!(debug_assertions) { r.body() } else { "" }),
            })
            .with_drag_drop_handler(move |e| {
                if let DragDropEvent::Drop { paths, .. } = e {
                    let _ = drop_.send_event(Ui::Dropped(paths));
                }
                false // the page also needs the event, to highlight the drop area
            })
            // Only the built-in page is ever shown.
            .with_navigation_handler(|url| url.starts_with("about:") || url.starts_with("data:"))
            .with_devtools(false);
        #[cfg(target_os = "linux")]
        let view = {
            use {tao::platform::unix::WindowExtUnix, wry::WebViewBuilderExtUnix};
            view.build_gtk(window.default_vbox().ok_or_else(|| anyhow::anyhow!("no place in the window"))?)?
        };
        #[cfg(not(target_os = "linux"))]
        let view = view.build(&window)?;
        Ok((window, view))
    }

    /// The files, for the page.
    fn moves(&self) -> Vec<Value> {
        self.transfers.iter().map(|t| json!({
            "id": t.id, "name": t.name, "incoming": t.incoming, "size": t.size, "done": t.done,
            "state": match &t.state { Progress::Waiting => "waiting", Progress::Active => "active", Progress::Done => "done", _ => "failed" },
            "why": if let Progress::Failed(w) = &t.state { w } else { "" },
            "path": t.path.is_some(), "note": t.note, "canCancel": t.can_cancel, "direct": t.direct,
        })).collect()
    }

    fn state(&self) -> Value {
        let device = |d: &Device| json!({ "id": d.id, "name": d.name, "guest": d.guest, "clip": d.clip() });
        let invite = self.invite.as_ref().map(|(code, at)| {
            let svg = qrcode::QrCode::new(code).map(|q| q.render::<qrcode::render::svg::Color>()
                .min_dimensions(240, 240).build()).unwrap_or_default();
            json!({ "svg": svg, "guest": self.invite_guest, "left": INVITE_TTL_S.saturating_sub(at.elapsed().as_secs()) })
        });
        json!({
            "ready": self.ready,
            "trying": !self.ready && self.send.is_some(),
            "status": { "text": self.shown().1, "kind": match self.shown().0 {
                Status::On => "on", Status::Wait => "wait", Status::Error => "error" } },
            "notice": self.notice,
            "me": self.me.as_ref().map(device),
            "name": crate::device_name(),
            "others": self.others.iter().map(|d| {
                let route = self.routes.get(&d.id).filter(|_| self.shown().0 == Status::On).map(|r| match r {
                    Route::Lan => "lan",
                    Route::Relay => "relay",
                    Route::Offline => "offline",
                });
                json!({"id": d.id, "name": d.name, "route": route, "phone": self.phones.get(&d.id).map(|p| p.0),
                    "computer": self.phones.get(&d.id).map(|p| p.1),
                    "guest": d.guest,
                    // Among my own devices, this is about the other one alone.
                    "clipboard": if self.me.as_ref().is_some_and(|m| m.guest) { self.perms[&d.id].clipboard } else { d.clip() }, "files": self.perms[&d.id].files,
                    "browse": self.perms[&d.id].browse, "folders": self.only.get(&d.id), "readonly": self.perms[&d.id].readonly,
                    "state": self.phones.get(&d.id).map(|p| &p.2),
                    "place": self.settings.places.get(&d.id), "mouse": self.mice.get(&d.id), "sharing": !self.settings.mouse_off.contains(&d.id), "speed": self.settings.speeds.get(&d.id).unwrap_or(&1.0),
                    "notes": self.perms[&d.id].notes, "control": self.perms[&d.id].control, "pointer": self.perms[&d.id].pointer})
            }).collect::<Vec<_>>(),
            "server": self.server,
            "moved": self.moved,
            "at": config::address_id(&self.server),
            "shares": self.shares,
            "canPress": self.can_press, "mousePaused": self.settings.mouse_paused,
            "updates": self.settings.updates,
            "updating": self.updating,
            "update": self.update.as_ref().map(|u| json!({ "version": u.version, "notes": u.notes })),
            "invite": invite,
            "transfers": self.moves(),
            "target": self.target,
            "view": self.settings.view,
            "sort": self.settings.sort,
            "reverse": self.settings.reverse,
            "columns": self.settings.columns,
            "autoSend": self.settings.auto_send,
            "lan": self.settings.lan,
            "swap": self.settings.swap,
            "theme": self.settings.theme,
            "history": self.settings.history,
            "go": self.go,
            "notesBlocked": self.notes_blocked,
            "notes": self.notes.iter().map(|n| json!({ "key": n.key, "on": n.on, "app": n.note.app, "title": n.note.title, "text": n.note.text,
                "ts": n.note.ts, "actions": n.note.actions, "how": n.how, "bad": n.bad, "busy": !n.req.is_empty() })).collect::<Vec<_>>(),
            "clips": self.history.items.iter().map(|i| {
                let mut c = json!({ "id": i.id, "ts": i.ts, "from": i.from });
                match &i.what {
                    What::Text(t) => {
                        c["text"] = t.chars().take(400).collect::<String>().into();
                        c["length"] = t.chars().count().into();
                    }
                    What::Image(p) => c["picture"] = json!([p.width, p.height, p.size]),
                }
                c
            }).collect::<Vec<_>>(),
            "login": autostart::is_on(),
            "windows": cfg!(windows),
            "linux": cfg!(target_os = "linux"),
            "dir": self.settings.receive_dir,
            "version": env!("CARGO_PKG_VERSION"),
        })
    }

    /// Brings the menu bar item and the window up to date.
    fn show_status(&self) { self.outdated(Stale::Everything) }

    fn outdated(&self, what: Stale) {
        if what > self.stale.get() { self.stale.set(what) }
    }

    fn draw(&self) {
        if self.stale.replace(Stale::Nothing) == Stale::Transfers {
            if let Some((_, view)) = &self.page {
                let _ = view.evaluate_script(&format!("moved({})", json!(self.moves())));
            }
            return;
        }
        let new = format!("{:?}", (self.shown(), self.settings.auto_send, self.update.as_ref().map(|u| &u.version), self.mouse_menu(), self.settings.mouse_paused));
        if let Some(t) = self.tray.as_ref().filter(|_| self.in_tray.replace(new.clone()) != new) {
            if cfg!(debug_assertions) { eprintln!("status: {}", self.shown().1) }
            t.status.set_text(self.shown().1);
            t.pause.set_checked(!self.settings.auto_send);
            let (mice, paused) = (self.mouse_menu(), self.settings.mouse_paused);
            if *t.mice.borrow() != (mice.clone(), paused) {
                while t.mouse.remove_at(0).is_some() {}
                for (id, label, on) in &mice { let _ = t.mouse.append(&CheckMenuItem::with_id(id, label, true, *on, None)); }
                if mice.len() > 1 || paused {
                    let _ = t.mouse.append_items(&[&PredefinedMenuItem::separator(), &CheckMenuItem::with_id("mice-pause", "Pause Sharing", true, paused, None)]);
                }
                t.mouse.set_enabled(!mice.is_empty());
                t.mice.replace((mice, paused));
            }
            t.update.set_text(match &self.update {
                Some(u) => format!("Update to {}…", u.version),
                None => "Check for Updates…".into(),
            });
            let i = Some(icon(self.shown().0 == Status::On));
            #[cfg(target_os = "macos")]
            let _ = t.icon.set_icon_templated(i);
            #[cfg(not(target_os = "macos"))]
            let _ = t.icon.set_icon(i);
        }
        if let Some((window, view)) = &self.page {
            // Keep the pairing code out of screenshots and shared screens.
            window.set_content_protection(self.invite.is_some());
            if let Err(e) = view.evaluate_script(&format!("render({})", self.state())) {
                eprintln!("cannot update the window: {e}");
            }
        }
    }
}

/// Remembers the newest clip, so that it is not taken again after a restart.
fn seen(id: &str) {
    if let Err(e) = config::write_private("last-seen", id.as_bytes()) {
        eprintln!("cannot save state: {e:#}");
    }
}

fn in_background(f: impl Future<Output = ()> + Send + 'static) {
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build()
        .expect("tokio runtime").block_on(f));
}

fn tray() -> Result<Tray> {
    let status = MenuItem::new("Starting…", false, None);
    let pause = CheckMenuItem::with_id("pause", "Pause Automatic Sync", true, false, None);
    let recent = Submenu::new("Recent Clips", false);
    let update = MenuItem::with_id("update", "Check for Updates…", true, None);
    let mouse = Submenu::new("Share Mouse && Keyboard", false);
    let menu = Menu::with_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("open", "Open Titip", true, None),
        &MenuItem::with_id("send", "Send Clipboard Now", true, None),
        &recent,
        &MenuItem::with_id("add", "Add Device…", true, None),
        &pause,
        &mouse,
        &PredefinedMenuItem::separator(),
        &update,
        &MenuItem::with_id("quit", "Quit Titip", true, None),
    ])?;
    let icon = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Titip");
    #[cfg(target_os = "macos")]
    let icon = icon.with_icon_templated(self::icon(false)).with_autosave_name("Titip"); // lets macOS remember where the user put it
    #[cfg(not(target_os = "macos"))]
    let icon = icon.with_icon(self::icon(false)).with_menu_on_left_click(false);
    let icon = icon.build()?;
    Ok(Tray { icon, status, pause, update, recent, mouse, mice: RefCell::default() })
}

#[cfg(target_os = "macos")]
/// Without an Edit menu, copy and paste shortcuts do nothing in the window.
fn app_menu() -> Result<()> {
    let about = tray_icon::menu::AboutMetadata { version: Some(env!("CARGO_PKG_VERSION").into()), ..Default::default() };
    let menu = Menu::with_items(&[
        &Submenu::with_items("Titip", true, &[
            &PredefinedMenuItem::about(None, Some(about)),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", "Quit Titip", true, Some("Cmd+Q".parse()?)),
        ])?,
        &Submenu::with_items("Edit", true, &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ])?,
        &Submenu::with_items("Window", true, &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::close_window(None),
        ])?,
    ])?;
    menu.init_for_nsapp();
    std::mem::forget(menu); // used until the app quits
    Ok(())
}
#[cfg(target_os = "macos")]
/// Without this, macOS slows down timers of apps that have no visible window.
fn prevent_app_nap() -> impl Sized {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Clipboard sync"),
    )
}

/// Two opposite arrows, as in the app icon; faint while disconnected.
/// macOS tints template icons itself, so only the alpha channel matters. Windows shows it as it is, on a light or
/// dark taskbar, so there it has the background of the app icon, or a grey one.
fn icon(on: bool) -> Icon {
    const N: usize = 36;
    const LINES: [[f32; 4]; 6] = [
        [6.0, 11.5, 30.0, 11.5], [24.5, 6.0, 30.0, 11.5], [24.5, 17.0, 30.0, 11.5],
        [6.0, 24.5, 30.0, 24.5], [11.5, 19.0, 6.0, 24.5], [11.5, 30.0, 6.0, 24.5],
    ];
    let strength = if on { 255.0 } else { 95.0 };
    let mut px = vec![0u8; N * N * 4];
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i % N) as f32 + 0.5, (i / N) as f32 + 0.5);
        let distance = LINES.iter().map(|&[ax, ay, bx, by]| {
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            (x - ax - t * dx).hypot(y - ay - t * dy)
        }).fold(f32::MAX, f32::min);
        let line = (2.1 - distance).clamp(0.0, 1.0);
        if !cfg!(target_os = "macos") {
            let (cx, cy) = (((x - 18.0).abs() - 9.0).max(0.0), ((y - 18.0).abs() - 9.0).max(0.0));
            let back = if on { [14.0, 122.0, 109.0] } else { [120.0, 128.0, 126.0] };
            for c in 0..3 { p[c] = (back[c] + (255.0 - back[c]) * line) as u8 }
            p[3] = ((9.5 - cx.hypot(cy)).clamp(0.0, 1.0) * 255.0) as u8;
        } else {
            p[3] = (line * strength) as u8;
        }
    }
    Icon::from_rgba(px, N as u32, N as u32).expect("valid icon")
}

