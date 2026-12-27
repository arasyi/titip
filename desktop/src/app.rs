//! Menu bar app: watches the clipboard and shows the connection state.
use crate::{
    clipboard::Clipboard,
    config::{self, Config},
    net::{Client, Event, MAX_TEXT, now_ms},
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
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

const POLL: Duration = Duration::from_millis(400);

enum Ui {
    Net(Event),
    Menu(MenuEvent),
}

pub fn run(cfg: Config) -> Result<()> {
    fs::create_dir_all(config::dir()?)?;
    // Two copies with one device id would keep disconnecting each other.
    let lock = fs::File::create(config::dir()?.join("lock"))?;
    if lock.try_lock().is_err() {
        eprintln!("Titip is already running");
        return Ok(());
    }

    let mut events = EventLoopBuilder::<Ui>::with_user_event().build();
    events.set_activation_policy(ActivationPolicy::Accessory);
    let _awake = prevent_app_nap();

    let proxy = events.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = proxy.send_event(Ui::Menu(e));
    })));

    let last_seen = fs::read_to_string(config::dir()?.join("last-seen")).ok();
    let proxy = events.create_proxy();
    let client = Client::new(cfg.clone(), last_seen, move |e| {
        let _ = proxy.send_event(Ui::Net(e));
    })?;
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
    let pair = MenuItem::new("Show Pairing Code…", true, None);
    let quit = MenuItem::new("Quit Titip", true, None);
    let menu = Menu::with_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &send_now,
        &pause,
        &pair,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let mut tray: Option<TrayIcon> = None;
    let mut menu = Some(menu);
    let mut qr: Option<QrWindow> = None;
    let mut clip = Clipboard::new();
    let mut last_local = 0u64;
    let mut last_text = String::new();
    let mut next_poll = Instant::now();

    events.run(move |event, target, flow| {
        let _keep = &lock;
        match event {
            // macOS wants the status item created once the loop is running.
            TaoEvent::NewEvents(StartCause::Init) => {
                tray = TrayIconBuilder::new()
                    .with_menu(Box::new(menu.take().unwrap()))
                    .with_icon_templated(icon(false))
                    .with_tooltip("Titip")
                    .build()
                    .map_err(|e| eprintln!("no menu bar icon: {e}"))
                    .ok();
            }
            TaoEvent::UserEvent(Ui::Net(e)) => {
                let (text, on) = match e {
                    Event::Connecting => ("Connecting…".to_owned(), false),
                    Event::Connected => ("Connected".to_owned(), true),
                    Event::Offline(why) => {
                        eprintln!("offline: {why}");
                        ("Offline, retrying…".to_owned(), false)
                    }
                    Event::Rejected => ("Refused by relay: pair again".to_owned(), false),
                    Event::Sent => ("Connected, clipboard sent".to_owned(), true),
                    Event::Clip { id, ts, text } => {
                        if let Err(e) = config::write_private("last-seen", id.as_bytes()) {
                            eprintln!("cannot save state: {e:#}");
                        }
                        // Keep something copied here after the other device sent its clip.
                        // Five seconds allow for clocks that differ a little.
                        if ts + 5000 >= last_local {
                            clip.set(&text);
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
                        let _ = send.send(t);
                    }
                } else if e.id == *pair.id() {
                    match QrWindow::open(target, &cfg.pairing()) {
                        Ok(w) => qr = Some(w),
                        Err(e) => eprintln!("cannot show the pairing code: {e:#}"),
                    }
                }
            }
            TaoEvent::WindowEvent { event: WindowEvent::CloseRequested, .. } => qr = None,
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
                if !pause.is_checked()
                    && let Some(t) = clip.text()
                    && t != last_text
                {
                    if t.len() <= MAX_TEXT {
                        last_text = t.clone();
                        let _ = send.send(t);
                    } else {
                        status.set_text("Connected, last copy was too large");
                    }
                }
            }
        }
        *flow = ControlFlow::WaitUntil(next_poll);
    })
}

/// Without this, macOS slows down timers of apps that have no visible window.
fn prevent_app_nap() -> impl Sized {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Clipboard sync"),
    )
}

/// Two opposite arrows; faint while disconnected. macOS tints template icons itself.
fn icon(on: bool) -> Icon {
    const N: usize = 36;
    let mut px = vec![0u8; N * N * 4];
    let alpha = if on { 255 } else { 90 };
    let mut arrow = |cy: i32, right: bool| {
        for y in 0..N as i32 {
            for x in 0..N as i32 {
                let u = if right { x } else { N as i32 - 1 - x };
                let d = (y - cy).abs();
                let shaft = d <= 1 && (4..=26).contains(&u);
                let head = (22..=32).contains(&u) && d <= (32 - u) * 7 / 10;
                if shaft || head {
                    px[(y as usize * N + x as usize) * 4 + 3] = alpha;
                }
            }
        }
    };
    arrow(11, true);
    arrow(25, false);
    Icon::from_rgba(px, N as u32, N as u32).expect("valid icon")
}

struct QrWindow {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    code: qrcode::QrCode,
}

impl QrWindow {
    fn open(target: &EventLoopWindowTarget<Ui>, data: &str) -> Result<Self> {
        let window = Rc::new(
            WindowBuilder::new()
                .with_title("Scan with Titip on your phone")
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
        Ok(QrWindow { window, surface, code: qrcode::QrCode::new(data)? })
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
