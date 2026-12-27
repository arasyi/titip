//! Menu bar app: watches the clipboard and shows the connection state.
use crate::{
    clipboard::Clipboard,
    config::{self, Config, Device},
    net::{Client, Cmd, Event, INVITE_TTL_S, MAX_TEXT, now_ms},
};
use anyhow::{Context, Result};
use softbuffer::{Context as SoftContext, Surface};
use std::{
    fs,
    num::NonZeroU32,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event as TaoEvent, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget},
    platform::macos::{ActivationPolicy, EventLoopExtMacOS},
    window::{Window, WindowBuilder},
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
};

const POLL: Duration = Duration::from_millis(300);
/// Apps clear the clipboard, write the text, and may then mark it as private, but only the first
/// step is signalled. So wait before reading, and keep looking for a while if there is no text yet.
const SETTLE: Duration = Duration::from_millis(200);
const GIVE_UP: Duration = Duration::from_secs(3);

enum Ui {
    Net(Event),
    Menu(MenuEvent),
}

pub fn run(cfg: Config) -> Result<()> {
    let lock = config::lock()?;
    let mut events = EventLoopBuilder::<Ui>::with_user_event().build();
    events.set_activation_policy(ActivationPolicy::Accessory);
    let _awake = prevent_app_nap();

    let proxy = events.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = proxy.send_event(Ui::Menu(e));
    })));

    let last_seen = fs::read_to_string(config::dir()?.join("last-seen")).ok();
    let proxy = events.create_proxy();
    let client = Client::new(cfg, last_seen, move |e| {
        let _ = proxy.send_event(Ui::Net(e));
    });
    let (send, recv) = tokio::sync::mpsc::unbounded_channel();
    std::thread::Builder::new().name("net".into()).spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
            .block_on(client.run(recv));
    })?;

    let status = MenuItem::new("Starting…", false, None);
    let send_now = MenuItem::new("Send Clipboard Now", true, None);
    let pause = CheckMenuItem::new("Pause Automatic Sync", true, false, None);
    let pair = MenuItem::new("Add Device…", true, None);
    let devices = Submenu::new("Remove Device", false);
    let quit = MenuItem::new("Quit Titip", true, None);
    let menu = Menu::with_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &send_now,
        &pause,
        &pair,
        &devices,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let mut tray: Option<TrayIcon> = None;
    let mut menu = Some(menu);
    let mut qr: Option<QrWindow> = None;
    let mut peers: Vec<(MenuItem, Device)> = Vec::new();
    let mut clip = Clipboard::new();
    let mut last_local = 0u64;
    let mut last_text = String::new();
    let mut next_poll = Instant::now();
    let mut copied: Option<Instant> = None; // a change that has not been read yet

    events.run(move |event, target, flow| {
        let _keep = &lock;
        match event {
            // macOS wants the status item created once the loop is running.
            TaoEvent::NewEvents(StartCause::Init) => {
                tray = TrayIconBuilder::new()
                    .with_menu(Box::new(menu.take().unwrap()))
                    .with_icon_templated(icon(false))
                    .with_tooltip("Titip")
                    // Lets macOS and menu bar managers remember where the user put it.
                    .with_autosave_name("Titip")
                    .build()
                    .map_err(|e| eprintln!("no menu bar icon: {e}"))
                    .ok();
            }
            TaoEvent::UserEvent(Ui::Net(Event::Peers(list))) => {
                for (item, _) in peers.drain(..) {
                    let _ = devices.remove(&item);
                }
                devices.set_enabled(!list.is_empty());
                for d in list {
                    let item = MenuItem::new(format!("{}…", d.name), true, None);
                    let _ = devices.append(&item);
                    peers.push((item, d));
                }
            }
            TaoEvent::UserEvent(Ui::Net(Event::Invite(code))) => {
                match QrWindow::open(target, &code) {
                    Ok(w) => qr = Some(w),
                    Err(e) => eprintln!("cannot show the pairing code: {e:#}"),
                }
            }
            // Opened again from Finder or Spotlight. Menu bar managers and a full menu bar can hide
            // the icon, so this must work without it.
            TaoEvent::Reopen { .. } => {
                let _ = send.send(Cmd::Invite);
            }
            TaoEvent::UserEvent(Ui::Net(Event::Idle)) => {}
            TaoEvent::UserEvent(Ui::Net(e)) => {
                let (text, on) = match e {
                    Event::Connecting => ("Connecting…".to_owned(), false),
                    Event::Connected => ("Connected".to_owned(), true),
                    Event::Offline(why) => {
                        eprintln!("offline: {why}");
                        ("Offline, retrying…".to_owned(), false)
                    }
                    Event::Rejected => ("Not in a group any more: pair again".to_owned(), false),
                    Event::Joined(name) => {
                        qr = None;
                        (format!("Connected, added {name}"), true)
                    }
                    Event::Peers(_) | Event::Invite(_) | Event::Idle => unreachable!("handled above"),
                    Event::Sent => ("Connected, clipboard sent".to_owned(), true),
                    Event::Clip { id, ts, text } => {
                        if let Err(e) = config::write_private("last-seen", id.as_bytes()) {
                            eprintln!("cannot save state: {e:#}");
                        }
                        // Keep something copied here after the other device sent its clip.
                        // Five seconds allow for clocks that differ a little.
                        if ts + 5000 >= last_local {
                            clip.set(&text);
                            copied = None;
                            last_text = text;
                        }
                        ("Connected, clipboard received".to_owned(), true)
                    }
                };
                status.set_text(text);
                if let Some(t) = &tray {
                    let _ = t.set_icon_templated(Some(icon(on)));
                }
            }
            TaoEvent::UserEvent(Ui::Menu(e)) => {
                if e.id == *quit.id() {
                    *flow = ControlFlow::Exit;
                    return;
                } else if e.id == *send_now.id() {
                    if let Some(t) = clip.text().filter(|t| t.len() <= MAX_TEXT) {
                        last_local = now_ms();
                        last_text = t.clone();
                        let _ = send.send(Cmd::Clip(t));
                    }
                } else if e.id == *pair.id() {
                    let _ = send.send(Cmd::Invite);
                } else if let Some((_, d)) = peers.iter().find(|(i, _)| *i.id() == e.id)
                    && confirm_removal(&d.name)
                {
                    let _ = send.send(Cmd::Remove(d.id.clone()));
                }
            }
            TaoEvent::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                qr = None;
                let _ = send.send(Cmd::CancelInvite);
            }
            // The invite has expired.
            _ if qr.as_ref().is_some_and(|w| w.opened.elapsed().as_secs() >= INVITE_TTL_S) => qr = None,
            TaoEvent::RedrawRequested(_) => {
                if let Some(Err(e)) = qr.as_mut().map(QrWindow::draw) {
                    eprintln!("cannot draw the pairing code: {e:#}");
                }
            }
            _ => {}
        }

        if Instant::now() >= next_poll {
            next_poll = Instant::now() + POLL;
            if clip.changed() {
                last_local = now_ms();
                copied = Some(Instant::now());
            }
            if let Some(since) = copied.map(|t| t.elapsed()).filter(|&d| d >= SETTLE) {
                let text = clip.text();
                if text.is_some() || since > GIVE_UP {
                    copied = None;
                }
                if let Some(t) = text.filter(|t| !pause.is_checked() && *t != last_text) {
                    if t.len() <= MAX_TEXT {
                        last_text = t.clone();
                        let _ = send.send(Cmd::Clip(t));
                    } else {
                        status.set_text("Connected, last copy was too large");
                    }
                }
            }
        }
        *flow = ControlFlow::WaitUntil(next_poll);
    })
}

fn confirm_removal(name: &str) -> bool {
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication};
    use objc2_foundation::{MainThreadMarker, NSString};
    let mtm = MainThreadMarker::new().expect("menu events arrive on the main thread");
    #[allow(deprecated)] // the replacement does not bring a menu bar app forward
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!("Remove “{name}” from your devices?")));
    alert.setInformativeText(&NSString::from_str(
        "It stops syncing at once. To use it again, add it again."));
    alert.addButtonWithTitle(&NSString::from_str("Remove"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    alert.runModal() == NSAlertFirstButtonReturn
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

struct QrWindow {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    code: qrcode::QrCode,
    opened: Instant,
}

impl QrWindow {
    fn open(target: &EventLoopWindowTarget<Ui>, data: &str) -> Result<Self> {
        let window = Rc::new(
            WindowBuilder::new()
                .with_title("Scan with Titip on Your Phone")
                .with_inner_size(LogicalSize::new(360.0, 360.0))
                .with_resizable(false)
                .with_always_on_top(true)
                .with_content_protection(true)
                .build(target)?,
        );
        window.set_focus();
        let err = |e: softbuffer::SoftBufferError| anyhow::anyhow!("{e}");
        let ctx = SoftContext::new(window.clone()).map_err(err)?;
        let surface = Surface::new(&ctx, window.clone()).map_err(err)?;
        window.request_redraw();
        Ok(QrWindow { window, surface, code: qrcode::QrCode::new(data)?, opened: Instant::now() })
    }

    fn draw(&mut self) -> Result<()> {
        let err = |e: softbuffer::SoftBufferError| anyhow::anyhow!("{e}");
        let s = self.window.inner_size();
        let (w, h) = (s.width as usize, s.height as usize);
        self.surface
            .resize(
                NonZeroU32::new(s.width).context("empty window")?,
                NonZeroU32::new(s.height).context("empty window")?,
            )
            .map_err(err)?;
        let n = self.code.width();
        let cells = self.code.to_colors();
        let scale = (w.min(h) / (n + 8)).max(1);
        let (ox, oy) = ((w.saturating_sub(n * scale)) / 2, (h.saturating_sub(n * scale)) / 2);
        let mut buf = self.surface.buffer_mut().map_err(err)?;
        for y in 0..h {
            for x in 0..w {
                let dark = x >= ox && y >= oy && {
                    let (cx, cy) = ((x - ox) / scale, (y - oy) / scale);
                    cx < n && cy < n && cells[cy * n + cx] == qrcode::Color::Dark
                };
                buf[y * w + x] = if dark { 0 } else { 0xffffff };
            }
        }
        buf.present().map_err(err)
    }
}
