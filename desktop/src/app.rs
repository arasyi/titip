//! The Mac app: menu bar item, window, and clipboard watcher.
use crate::{
    clipboard::Clipboard, keys, updates::{self, Update},
    config::{self, Config, Device, Perm},
    net::{Client, Cmd, Event, INVITE_TTL_S, MAX_TEXT, Progress, Route, Transfer, now_ms},
    settings::{Settings, autostart},
};
use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event as TaoEvent, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
    platform::macos::{ActivationPolicy, EventLoopExtMacOS, EventLoopWindowTargetExtMacOS},
    window::{Window, WindowBuilder},
};
use tokio::sync::mpsc::UnboundedSender;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{AboutMetadata, CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};
use wry::{DragDropEvent, WebView, WebViewBuilder};

const POLL: Duration = Duration::from_millis(300);
/// Apps clear the clipboard, write the text, and may then mark it as private, but only the first
/// step is signalled. So wait before reading, and keep looking for a while if there is no text yet.
const SETTLE: Duration = Duration::from_millis(200);
const GIVE_UP: Duration = Duration::from_secs(3);
const UPDATE_EVERY: Duration = Duration::from_secs(24 * 3600);
const MAX_TRANSFERS: usize = 50;

enum Ui {
    /// The number tells events of an earlier connection apart.
    Net(u32, Event),
    Menu(MenuEvent),
    Page(Do),
    Dropped(Vec<PathBuf>),
    /// The result of looking for a new version, and whether the user asked for it.
    Checked(Result<Option<Update>, String>, bool),
    Installed(Result<(), String>),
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
    CancelInvite,
    CopyCode,
    Remove { id: String },
    SendClipboard { to: Option<String> },
    KeySettings,
    CheckUpdate,
    InstallUpdate,
    Updates { on: bool },
    PickFiles { to: Option<String> },
    Target { to: Option<String> },
    Ask { on: String, req: String, ask: Value },
    View { view: String, sort: String, reverse: bool },
    Fetch { on: String, files: Vec<Wanted> },
    Cancel { id: String },
    Upload { to: String, dir: String },
    /// Files dropped on the window go to this folder of another device.
    DropInto { at: Option<(String, String)> },
    Show { id: String },
    AutoSend { on: bool },
    Login { on: bool },
    Lan { on: bool },
    Theme { theme: String },
    Check,
    PickDir,
    Rename { name: String },
    Leave,
}

#[derive(Deserialize)]
struct Wanted {
    path: String,
    dir: bool,
    size: u64,
    time: u64,
}

#[derive(Clone, Copy, PartialEq)]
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
}

struct App {
    proxy: EventLoopProxy<Ui>,
    settings: Settings,
    clip: Clipboard,
    tray: Option<Tray>,
    page: Option<(Window, WebView)>,
    session: u32,
    send: Option<UnboundedSender<Cmd>>,
    /// The group is saved. Until then, a first connection is being tried.
    ready: bool,
    server: String,
    me: Option<Device>,
    others: Vec<Device>,
    routes: HashMap<String, Route>,
    /// Whether it can be browsed, and whether it is a computer.
    phones: HashMap<String, (bool, bool)>,
    invite: Option<(String, Instant)>,
    invite_guest: bool,
    perms: HashMap<String, Perm>,
    /// macOS lets Titip press keys.
    can_press: bool,
    shares: Vec<PathBuf>,
    transfers: Vec<Transfer>,
    target: Option<String>,
    drop_into: Option<(String, String)>,
    status: (Status, String),
    /// One message for the user, such as why setting up failed.
    notice: String,
    last_local: u64,
    last_text: String,
    copied: Option<Instant>, // a change that has not been read yet
    update: Option<Update>,
    /// What is happening with updates, for the settings page.
    updating: String,
    next_check: Instant,
}

pub fn run() -> Result<()> {
    let lock = config::lock()?;
    let mut events = EventLoopBuilder::<Ui>::with_user_event().build();
    events.set_activation_policy(ActivationPolicy::Accessory);
    let _awake = prevent_app_nap();

    let proxy = events.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = proxy.send_event(Ui::Menu(e));
    })));

    let mut app = App {
        proxy: events.create_proxy(),
        settings: Settings::load(),
        clip: Clipboard::new(),
        tray: None,
        page: None,
        session: 0,
        send: None,
        ready: false,
        server: String::new(),
        me: None,
        others: vec![],
        routes: HashMap::new(),
        phones: HashMap::new(),
        invite: None,
        invite_guest: false,
        perms: HashMap::new(), can_press: keys::allowed(),
        shares: vec![],
        transfers: vec![],
        target: None,
        drop_into: None,
        status: (Status::Wait, "Not set up".into()),
        notice: String::new(),
        last_local: 0,
        last_text: String::new(),
        copied: None,
        update: None,
        updating: String::new(),
        next_check: Instant::now() + Duration::from_secs(20),
    };
    // In the background, because macOS may first ask whether Titip can use this folder.
    let (dir, start) = (app.settings.receive_dir.clone(), std::time::SystemTime::now());
    std::thread::spawn(move || crate::folder::clean(&dir, start));
    let has_config = config::dir()?.join("config.json").exists();
    if has_config {
        app.ready = true;
        app.connect(Config::load()?);
    }
    let mut next_poll = Instant::now();

    events.run(move |event, target, flow| {
        let _keep = &lock;
        *flow = ControlFlow::Wait;
        match event {
            // macOS wants menus and the status item created once the loop is running.
            TaoEvent::NewEvents(StartCause::Init) => {
                app_menu().unwrap_or_else(|e| eprintln!("no menu: {e}"));
                app.tray = tray().map_err(|e| eprintln!("no menu bar icon: {e}")).ok();
                app.show_status();
                if !has_config || (cfg!(debug_assertions) && std::env::var_os("TITIP_TEST_JS").is_some()) {
                    app.open(target);
                }
            }
            // Opened again from Finder, Spotlight or the Dock. Menu bar managers and a full menu
            // bar can hide the icon, so everything must work without it.
            TaoEvent::Reopen { .. } => app.open(target),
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
                _ => {}
            },
            TaoEvent::UserEvent(Ui::Page(d)) => app.on_page(d),
            TaoEvent::UserEvent(Ui::Checked(r, asked)) => app.on_checked(r, asked),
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
                target.set_activation_policy_at_runtime(ActivationPolicy::Accessory);
            }
            _ => {}
        }
        if Instant::now() >= next_poll {
            next_poll = Instant::now() + POLL;
            app.poll();
        }
        if *flow != ControlFlow::Exit {
            *flow = ControlFlow::WaitUntil(next_poll);
        }
    })
}

impl App {
    fn connect(&mut self, cfg: Config) {
        self.disconnect();
        self.server = cfg.relay.clone();
        self.status = (Status::Wait, "Connecting…".into());
        let last_seen = config::dir().ok().and_then(|d| fs::read_to_string(d.join("last-seen")).ok());
        let (session, proxy) = (self.session, Mutex::new(self.proxy.clone()));
        let (client, send) = Client::new(cfg, last_seen, self.settings.receive_dir.clone(),
            Arc::new(move |e| drop(proxy.lock().unwrap().send_event(Ui::Net(session, e)))));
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
        self.phones.clear();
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

    fn command(&self, c: Cmd) {
        if let Some(s) = &self.send {
            let _ = s.send(c);
        }
    }

    fn on_net(&mut self, e: Event) {
        match e {
            Event::Connecting => self.status = (Status::Wait, "Connecting…".into()),
            Event::Connected => {
                // A new group exists once its creator has connected. Joining takes one more step.
                self.ready |= self.others.is_empty();
                let text = if self.ready { "Connected" } else { "Waiting for the other device…" };
                self.status = (Status::On, text.into());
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
                    self.status = (Status::Error, "This Mac was removed from the group".into());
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
            Event::Devices { me, others, shares } => {
                self.shares = shares;
                if self.target.as_ref().is_some_and(|t| !others.iter().any(|(d, p)| d.id == *t && p.files)) {
                    self.target = None;
                }
                self.me = Some(me);
                self.perms = others.iter().map(|(d, p)| (d.id.clone(), *p)).collect();
                self.others = others.into_iter().map(|(d, _)| d).collect();
            }
            Event::Route { device, route } => {
                self.routes.insert(device, route);
            }
            Event::Phone { device, phone, computer } => {
                if self.phones.insert(device, (phone, computer)) == Some((phone, computer)) {
                    return;
                }
            }
            Event::Invite(code) => self.invite = Some((code, Instant::now())),
            Event::Sent => self.status = (Status::On, "Clipboard sent".into()),
            Event::Clip { id, ts, text } => {
                if let Err(e) = config::write_private("last-seen", id.as_bytes()) {
                    eprintln!("cannot save state: {e:#}");
                }
                // Keep something copied here after the other device sent its clip.
                // Five seconds allow for clocks that differ a little.
                if ts + 5000 >= self.last_local {
                    self.clip.set(&text);
                    self.copied = None; // a clipboard that was replaced needs no reading
                    self.last_text = text;
                }
                self.status = (Status::On, "Clipboard received".into());
            }
            Event::Transfer(t) => {
                if let Progress::Failed(why) = &t.state {
                    eprintln!("transfer failed: {why}");
                }
                match self.transfers.iter_mut().find(|x| x.id == t.id) {
                    Some(x) => *x = t,
                    None => {
                        self.transfers.insert(0, t);
                        self.transfers.truncate(MAX_TRANSFERS);
                    }
                }
            }
            Event::Answer { req, answer, direct } => {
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
                self.notice = "This Mac has left the group.".into();
            }
            Event::Idle => return,
        }
        self.show_status();
    }

    fn setup_failed(&mut self, why: String) {
        self.disconnect();
        self.status = (Status::Wait, "Not set up".into());
        self.notice = why;
    }

    fn reset(&mut self) {
        self.disconnect();
        self.ready = false;
        self.transfers.clear();
        self.status = (Status::Wait, "Not set up".into());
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
                    self.clip.set(code); // not sent on, because this app set it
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
                self.command(Cmd::Invite(false));
            }
            Do::InviteAs { guest } => {
                self.invite_guest = guest;
                self.command(Cmd::InviteAs(guest));
            }
            Do::Role { id, guest } => self.command(Cmd::Role { id, guest }),
            // Without a folder there would be nothing to see.
            Do::Allow { what, on: true, .. } if what == "browse" && self.shares.is_empty() && !self.pick_share() => {}
            Do::Allow { id, what, on } => {
                if on && what == "control" { keys::request() }
                self.command(Cmd::Allow { id, what, on });
            }
            Do::KeySettings => keys::open_settings(),
            Do::CheckUpdate => self.check_update(true),
            Do::InstallUpdate => self.install_update(),
            Do::Updates { on } => {
                self.settings.updates = on;
                self.save_settings();
            }
            Do::Share => drop(self.pick_share()),
            Do::Unshare { path } => self.command(Cmd::Unshare(path)),
            Do::CancelInvite => self.cancel_invite(),
            Do::Remove { id } => self.command(Cmd::Remove(id)),
            Do::SendClipboard { to } => self.send_clipboard(to),
            Do::PickFiles { to } => {
                if let Some(files) = rfd::FileDialog::new().set_title("Send Files").pick_files() {
                    self.send_files(files, to, None);
                }
            }
            Do::Upload { to, dir } => {
                if let Some(files) = rfd::FileDialog::new().set_title("Add Files").pick_files() {
                    self.send_files(files, Some(to), Some(dir));
                }
            }
            // The page shows these by itself, so there is nothing to update.
            Do::Check => {
                self.command(Cmd::Check);
                if self.can_press == keys::allowed() { return }
                self.can_press = !self.can_press; // the user changed it in the system settings
            }
            Do::Ask { on, req, ask } => return self.command(Cmd::Ask { on, req, ask }),
            Do::View { view, sort, reverse } => {
                (self.settings.view, self.settings.sort, self.settings.reverse) = (view, sort, reverse);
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
                    let _ = Command::new("open").arg("-R").arg(p).spawn();
                }
            }
            Do::AutoSend { on } => self.set_auto_send(on),
            Do::Lan { on } => {
                self.settings.lan = on;
                self.command(Cmd::Lan(on));
                self.command(Cmd::Check);
                self.save_settings();
            }
            Do::Theme { theme } => {
                self.settings.theme = theme;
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
            Do::PickDir => {
                let dialog = rfd::FileDialog::new().set_directory(&self.settings.receive_dir);
                if let Some(d) = dialog.pick_folder() {
                    self.settings.receive_dir = d.clone();
                    self.command(Cmd::ReceiveIn(d));
                    self.save_settings();
                }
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

    /// Lets the user choose a folder for others. Returns whether that worked.
    fn pick_share(&mut self) -> bool {
        let dialog = rfd::FileDialog::new().set_title("Share a Folder").set_directory(&self.settings.receive_dir);
        let Some(f) = dialog.pick_folder() else { return false };
        match crate::browse::can_share(&f) {
            Ok(f) => self.command(Cmd::Share(f)),
            Err(e) => {
                self.notice = format!("This folder is not shared: {e:#}");
                return false;
            }
        }
        true
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save() {
            self.notice = format!("Cannot save the settings: {e:#}");
        }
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

    fn send_clipboard(&mut self, to: Option<String>) {
        match self.clip.text() {
            None => self.notice = "The clipboard has no text to send.".into(),
            Some(t) if t.len() > MAX_TEXT => self.notice = "The text is too large to send.".into(),
            Some(t) => {
                self.last_local = now_ms();
                self.last_text = t.clone();
                self.command(match to { Some(to) => Cmd::ClipTo { to, text: t }, None => Cmd::Clip(t) });
            }
        }
        self.show_status();
    }

    fn poll(&mut self) {
        if self.settings.updates && Instant::now() >= self.next_check && !cfg!(debug_assertions) {
            self.check_update(false);
        }
        if self.invite.as_ref().is_some_and(|(_, at)| at.elapsed().as_secs() >= INVITE_TTL_S) {
            self.invite = None;
            self.show_status();
        }
        if self.clip.changed() {
            self.last_local = now_ms();
            self.copied = Some(Instant::now());
        }
        let Some(since) = self.copied.map(|t| t.elapsed()).filter(|&d| d >= SETTLE) else { return };
        let text = self.clip.text();
        if text.is_some() || since > GIVE_UP {
            self.copied = None;
        }
        if let Some(t) = text.filter(|t| self.settings.auto_send && self.ready && *t != self.last_text) {
            if t.len() <= MAX_TEXT {
                self.last_text = t.clone();
                self.command(Cmd::Clip(t));
            } else {
                self.notice = "The last copy was too large to send.".into();
                self.show_status();
            }
        }
    }

    fn open(&mut self, target: &EventLoopWindowTarget<Ui>) {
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
        let hidden = cfg!(debug_assertions) && std::env::var_os("TITIP_TEST_JS").is_some();
        let window = WindowBuilder::new()
            .with_title("Titip")
            .with_inner_size(LogicalSize::new(920.0, 640.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0))
            .with_visible(!hidden)
            .with_theme(self.settings.theme())
            .build(target)?;
        let (ipc, drop_) = (self.proxy.clone(), self.proxy.clone());
        let view = WebViewBuilder::new()
            .with_html(include_str!("ui.html"))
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
            .with_devtools(false)
            .build(&window)?;
        Ok((window, view))
    }

    fn state(&self) -> Value {
        let device = |d: &Device| json!({ "id": d.id, "name": d.name, "guest": d.guest, "clip": d.clip() });
        let invite = self.invite.as_ref().map(|(code, at)| {
            let svg = qrcode::QrCode::new(code).map(|q| q.render::<qrcode::render::svg::Color>()
                .min_dimensions(240, 240).build()).unwrap_or_default();
            json!({ "svg": svg, "guest": self.invite_guest, "left": INVITE_TTL_S.saturating_sub(at.elapsed().as_secs()) })
        });
        let transfers: Vec<_> = self.transfers.iter().map(|t| json!({
            "id": t.id, "name": t.name, "incoming": t.incoming, "size": t.size, "done": t.done,
            "state": match &t.state { Progress::Waiting => "waiting", Progress::Active => "active", Progress::Done => "done", _ => "failed" },
            "why": if let Progress::Failed(w) = &t.state { w } else { "" },
            "path": t.path.is_some(), "note": t.note, "canCancel": t.can_cancel, "direct": t.direct,
        })).collect();
        json!({
            "ready": self.ready,
            "trying": !self.ready && self.send.is_some(),
            "status": { "text": self.status.1, "kind": match self.status.0 {
                Status::On => "on", Status::Wait => "wait", Status::Error => "error" } },
            "notice": self.notice,
            "me": self.me.as_ref().map(device),
            "name": crate::device_name(),
            "others": self.others.iter().map(|d| {
                let route = self.routes.get(&d.id).filter(|_| self.status.0 == Status::On).map(|r| match r {
                    Route::Lan => "lan",
                    Route::Relay => "relay",
                    Route::Offline => "offline",
                });
                json!({"id": d.id, "name": d.name, "route": route, "phone": self.phones.get(&d.id).map(|p| p.0),
                    "computer": self.phones.get(&d.id).map(|p| p.1),
                    "guest": d.guest,
                    // Among my own devices, this is about the other one alone.
                    "clipboard": if self.me.as_ref().is_some_and(|m| m.guest) { self.perms[&d.id].clipboard } else { d.clip() }, "files": self.perms[&d.id].files,
                    "browse": self.perms[&d.id].browse, "readonly": self.perms[&d.id].readonly,
                    "control": self.perms[&d.id].control})
            }).collect::<Vec<_>>(),
            "server": self.server,
            "shares": self.shares,
            "canPress": self.can_press,
            "updates": self.settings.updates,
            "updating": self.updating,
            "update": self.update.as_ref().map(|u| json!({ "version": u.version, "notes": u.notes })),
            "invite": invite,
            "transfers": transfers,
            "target": self.target,
            "view": self.settings.view,
            "sort": self.settings.sort,
            "reverse": self.settings.reverse,
            "autoSend": self.settings.auto_send,
            "lan": self.settings.lan,
            "theme": self.settings.theme,
            "login": autostart::is_on(),
            "dir": self.settings.receive_dir,
            "version": env!("CARGO_PKG_VERSION"),
        })
    }

    /// Brings the menu bar item and the window up to date.
    fn show_status(&self) {
        if let Some(t) = &self.tray {
            t.status.set_text(&self.status.1);
            t.pause.set_checked(!self.settings.auto_send);
            t.update.set_text(match &self.update {
                Some(u) => format!("Update to {}…", u.version),
                None => "Check for Updates…".into(),
            });
            let _ = t.icon.set_icon_templated(Some(icon(self.status.0 == Status::On)));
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

fn in_background(f: impl Future<Output = ()> + Send + 'static) {
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().enable_all().build()
        .expect("tokio runtime").block_on(f));
}

fn tray() -> Result<Tray> {
    let status = MenuItem::new("Starting…", false, None);
    let pause = CheckMenuItem::with_id("pause", "Pause Automatic Sync", true, false, None);
    let update = MenuItem::with_id("update", "Check for Updates…", true, None);
    let menu = Menu::with_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("open", "Open Titip", true, None),
        &MenuItem::with_id("send", "Send Clipboard Now", true, None),
        &MenuItem::with_id("add", "Add Device…", true, None),
        &pause,
        &PredefinedMenuItem::separator(),
        &update,
        &MenuItem::with_id("quit", "Quit Titip", true, None),
    ])?;
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon_templated(icon(false))
        .with_tooltip("Titip")
        // Lets macOS and menu bar managers remember where the user put it.
        .with_autosave_name("Titip")
        .build()?;
    Ok(Tray { icon, status, pause, update })
}

/// Without an Edit menu, copy and paste shortcuts do nothing in the window.
fn app_menu() -> Result<()> {
    let about = AboutMetadata { version: Some(env!("CARGO_PKG_VERSION").into()), ..Default::default() };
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
/// Without this, macOS slows down timers of apps that have no visible window.
fn prevent_app_nap() -> impl Sized {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Clipboard sync"),
    )
}

/// Two opposite arrows, as in the app icon; faint while disconnected.
/// macOS tints template icons itself, so only the alpha channel matters.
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
        p[3] = ((2.1 - distance).clamp(0.0, 1.0) * strength) as u8;
    }
    Icon::from_rgba(px, N as u32, N as u32).expect("valid icon")
}

