#![recursion_limit = "256"] // for the state of the page, which is one long json!
// Without a console window. Debug builds have one, for the tests.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
#[cfg(target_os = "macos")]
mod battery;
#[cfg(target_os = "macos")]
mod clipboard;
mod browse;
mod config;
mod crypto;
mod files;
mod folder;
mod hid;
#[cfg(target_os = "macos")]
mod input;
#[cfg(target_os = "macos")]
mod keys;
mod lan;
mod history;
mod near;
mod net;
mod notes;
#[cfg(target_os = "macos")]
mod mac_notes;
mod settings;
mod share;
mod updates;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "macos"))]
mod pictures;
#[cfg(windows)]
mod win;
#[cfg(target_os = "linux")]
use linux::{battery, clipboard, input, keys};
#[cfg(windows)]
use win::{battery, clipboard, input, keys};

use anyhow::{Context, Result, bail};
use config::Config;
use net::{Client, Cmd, Event, MAX_TEXT, Progress};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::PathBuf,
    time::Duration,
};
use tokio::sync::mpsc;

const HELP: &str = "\
Titip: clipboard sync between your own devices

  titip                          run the app
  titip init <relay URL>         start a group (relay key is read from stdin)
  titip join                     join a group (pairing code is read from stdin)
  titip pair                     show a pairing code and wait for the new device
  titip devices                  list the devices in the group
  titip remove <device id>       remove a device from the group
  titip send [<device id>]       send stdin as a clipboard text, to all or to one device
  titip send-image <path> [<device id>]
                                 send a PNG or JPEG file to the clipboard
  titip send-file <path> [<device id> [<its folder>]]
                                 send a file
  titip ls <device id> [folder]  list a folder of a device that allows it
  titip pair guest               the same for a device of somebody else
  titip role <device id> mine|guest
  titip allow <device id> clipboard|files|browse|readonly|control|pointer|notes on|off
  titip share [<folder>]         share a folder with devices that may browse, or list them
  titip unshare <folder>
  titip beside <device id> left|right|above|below|off
                                 on which side another computer is, to use the mouse and keyboard there
  titip routes                   how each device is connected now
  titip ask <device id> <json>   anything else about its files; see PROTOCOL.md
  titip get <device id> <path> [folder]
                                 get a file from a device that allows it
  titip get-folder <device id> <path> [folder]
  titip listen [folder]          print clipboard texts, and save files in the folder
  titip update [check]           install the newest version, or only look for it
  titip autostart on|off         start the app at login

While the app runs, use its window instead.
";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        // Windows: `install` does not ask first, and the others say why the app was started.
        [] | ["run" | "install" | "installed" | "restarted"] => run(),
        ["init", relay] => {
            let _lock = ensure_new()?;
            let cfg = Config::new(relay, stdin()?.trim(), &device_name())?;
            // Connecting creates the room, so a wrong URL or key shows up now.
            drive(cfg, None, 30, |e| matches!(e, Event::Connected).then_some(()))?;
            println!("Group created.");
            Ok(())
        }
        ["join"] => {
            let _lock = ensure_new()?;
            let cfg = Config::from_pairing(&stdin()?, &device_name())?;
            drive(cfg, None, 60, |e| matches!(e, Event::Joined(_)).then_some(()))?;
            println!("Joined.");
            Ok(())
        }
        ["pair", ref guest @ ..] if matches!(guest, [] | ["guest"]) => {
            let _lock = config::lock()?;
            let cfg = Config::load()?;
            if cfg.is_guest() {
                bail!("this device is a guest, so it cannot add others");
            }
            let name = drive(cfg, Some(Cmd::Invite(!guest.is_empty())), net::INVITE_TTL_S, |e| match e {
                Event::Invite(uri) => {
                    if let Ok(qr) = qrcode::QrCode::new(uri) {
                        eprintln!("{}", qr.render::<qrcode::render::unicode::Dense1x2>().build());
                    }
                    println!("{uri}");
                    let _ = std::io::stdout().flush();
                    None
                }
                Event::Joined(name) => Some(name.clone()),
                _ => None,
            })?;
            eprintln!("Added {name}.");
            Ok(())
        }
        ["update", ref only @ ..] if matches!(only, [] | ["check"]) => {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            match rt.block_on(updates::check())? {
                None => println!("{} is the newest version", env!("CARGO_PKG_VERSION")),
                Some(u) if !only.is_empty() => println!("{} is available: {}", u.version, u.notes),
                Some(u) => {
                    rt.block_on(updates::install(&u))?;
                    println!("Installed {}. It runs after a restart of Titip.", u.version);
                }
            }
            Ok(())
        }
        // The address of the relay, or another one for all devices.
        ["server"] => { println!("{}", Config::load()?.relay); Ok(()) }
        ["server", url] => {
            let _lock = config::lock()?;
            drive(Config::load()?, Some(Cmd::Move((*url).into())), 40, |e| match e {
                Event::Moved { .. } => Some(Ok(())),
                Event::MoveFailed(why) => Some(Err(anyhow::anyhow!("{why}"))),
                _ => None,
            })?
        }
        ["devices"] => {
            let c = Config::load()?;
            for d in &c.devices {
                let p = c.perm(&d.id);
                println!("{}  {}{}{}{}{}{}{}{}", d.id, d.name, if d.id == c.device { " (this device)" } else { "" },
                    if d.guest { " (guest)" } else { "" },
                    if d.id != c.device && !p.clipboard { ", no clipboard" } else { "" },
                    if d.id != c.device && !p.files { ", no files" } else { "" },
                    match p { _ if !p.browse => "", _ if p.readonly => ", can look at my files", _ => ", can change my files" },
                    if p.control { ", can control this computer" } else { "" },
                    if p.pointer { ", can use its mouse and keyboard" } else { "" });
            }
            Ok(())
        }
        ["remove", id] => {
            let _lock = config::lock()?;
            let c = Config::load()?;
            if c.is_guest() {
                bail!("this device is a guest, so it cannot remove others");
            }
            if !c.peers().any(|d| d.id == id) {
                bail!("no other device has the id {id}; see `titip devices`");
            }
            drive(c, Some(Cmd::Remove(id.into())), 30, |e| matches!(e, Event::Idle).then_some(()))
        }
        ["role", id, role @ ("mine" | "guest")] => {
            let _lock = config::lock()?;
            let (c, guest) = (Config::load()?, role == "guest");
            if c.is_guest() {
                bail!("this device is a guest, so it cannot change others");
            }
            if !c.peers().any(|d| d.id == id && d.guest != guest) {
                bail!("nothing to change; see `titip devices`");
            }
            drive(c, Some(Cmd::Role { id: id.into(), guest }), 30, |e| matches!(e, Event::Idle).then_some(()))
        }
        ["allow", id, what, on @ ("on" | "off")] => {
            let _lock = config::lock()?;
            let mut c = Config::load()?;
            if !c.allow(id, what, on == "on") {
                bail!("use `titip allow <device id> clipboard|files|browse|readonly|control|pointer|notes on|off`");
            }
            if what != "clipboard" || c.is_guest() {
                return c.save();
            }
            let cmd = Cmd::Allow { id: id.into(), what: what.into(), on: on == "on" };
            drive(Config::load()?, Some(cmd), 30, |e| matches!(e, Event::Idle).then_some(()))
        }
        ["folders", id, ref folders @ ..] => {
            let _lock = config::lock()?;
            let mut c = Config::load()?;
            if !c.peers().any(|d| d.id == id) || folders.is_empty() {
                bail!("use `titip folders <device id> all|none|<shared folder>...`");
            }
            let some = match folders {
                ["all"] => None,
                ["none"] => Some(vec![]),
                f => Some(f.iter().map(|f| browse::real(f.as_ref())).collect::<Result<Vec<_>, _>>()?),
            };
            if let Some(f) = some.iter().flatten().find(|f| !c.shares.contains(f)) {
                bail!("{} is not shared; see `titip share`", f.display());
            }
            c.show_only(id, some);
            c.save()
        }
        ["share"] => {
            for f in Config::load()?.shares {
                println!("{}", f.display());
            }
            Ok(())
        }
        [what @ ("share" | "unshare"), folder] => {
            let _lock = config::lock()?;
            let mut c = Config::load()?;
            if what == "unshare" {
                let f = std::path::absolute(folder)?;
                let real = browse::real(&f).ok();
                c.unshare(|x| *x == f || Some(x) == real.as_ref());
            } else {
                let f = browse::can_share(folder.as_ref())?;
                if !c.shares.contains(&f) {
                    c.shares.push(f);
                }
            }
            c.save()
        }
        ["send", ref to @ ..] if to.len() <= 1 => {
            let _lock = config::lock()?;
            let (c, text) = (Config::load()?, stdin()?);
            if text.is_empty() || text.len() > MAX_TEXT {
                bail!("the text must have 1 to {MAX_TEXT} bytes");
            }
            if let Some(&to) = to.first() {
                if !c.peers().any(|d| d.id == to) {
                    bail!("no other device has the id {to}; see `titip devices`");
                }
                return drive(c, Some(Cmd::ClipTo { to: to.into(), text }), 30, |e| matches!(e, Event::Sent).then_some(()));
            }
            if !c.peers().any(|d| c.perm(&d.id).clipboard) {
                bail!("no other device shares the clipboard with this one");
            }
            drive(c, Some(Cmd::Clip(text)), 30, |e| matches!(e, Event::Sent).then_some(()))
        }
        ["send-image", path, ref to @ ..] if to.len() <= 1 => {
            let _lock = config::lock()?;
            let format = if path.ends_with(".png") { "image/png" } else { "image/jpeg" };
            let c = Cmd::Image { path: path.into(), format: format.into(), to: to.first().map(|d| d.to_string()) };
            drive(Config::load()?, Some(c), 60, |e| matches!(e, Event::Sent).then_some(()))
        }
        ["send-file", path, ref rest @ ..] if rest.len() <= 2 => {
            let _lock = config::lock()?;
            let c = Cmd::SendFile {
                path: path.into(),
                to: rest.first().map(|d| d.to_string()),
                dir: rest.get(1).map(|d| d.to_string()),
            };
            drive(Config::load()?, Some(c), 1800, |e| match e {
                Event::Transfer(t) => finished(t),
                _ => None,
            })?
        }
        ["ls", on, ref path @ ..] if path.len() <= 1 => {
            let l = ask(on, json!({"what": "list", "path": path.first().unwrap_or(&""), "sort": "name"}))?;
            let entries = l["entries"].as_array().cloned().unwrap_or_default();
            for e in &entries {
                println!("{:>12}  {}{}", e["size"], e["name"].as_str().unwrap_or_default(),
                    if e["dir"] == true { "/" } else { "" });
            }
            let more = l["total"].as_u64().unwrap_or(0).saturating_sub(entries.len() as u64);
            if more > 0 {
                eprintln!("and {more} more");
            }
            Ok(())
        }
        ["routes"] => {
            let _lock = config::lock()?;
            let cfg = Config::load()?;
            let mut left: Vec<_> = cfg.peers().map(|d| (d.id.clone(), d.name.clone())).collect();
            if left.is_empty() {
                return Ok(());
            }
            drive(cfg, Some(Cmd::Check), 30, |e| {
                let Event::Route { device, route } = e else { return None };
                let i = left.iter().position(|d| d.0 == *device)?;
                println!("{}  {}: {route:?}", device, left.remove(i).1);
                left.is_empty().then_some(Ok(()))
            })?
        }
        // Then waits for what is done with it.
        #[cfg(debug_assertions)]
        ["note", to, note] => {
            let _lock = config::lock()?;
            drive(Config::load()?, Some(Cmd::Note { to: to.into(), note: serde_json::from_str(note)? }), 25, |_| None::<()>)
        }
        ["ask", on, question] => {
            println!("{}", ask(on, serde_json::from_str(question)?)?);
            Ok(())
        }
        [get @ ("get" | "get-folder"), on, path, ref dir @ ..] if dir.len() <= 1 => {
            let _lock = config::lock()?;
            let c = if get == "get" {
                Cmd::Fetch { on: on.into(), path: path.into(), size: 0, time: 0 }
            } else {
                Cmd::FetchFolder { on: on.into(), path: path.into() }
            };
            let dir = dir.first().map(PathBuf::from);
            drive_in(dir, Config::load()?, Some(c), 1800, |e| match e {
                Event::Transfer(t) => finished(t),
                _ => None,
            })?
        }
        ["autostart", on @ ("on" | "off")] => settings::autostart::set(on == "on"),
        ["beside", id, edge] => {
            if !Config::load()?.devices.iter().any(|d| d.id == id) { bail!("there is no such device") }
            let mut s = settings::Settings::load();
            match edge {
                "off" => drop(s.place(id, None)),
                e => drop(s.place(id, Some(share::Edge::parse(e).context("say left, right, above, below or off")?))),
            }
            s.save()
        }
        ["listen", ref dir @ ..] if dir.len() <= 1 => {
            let _lock = config::lock()?;
            let dir = dir.first().map(|d| Cmd::ReceiveIn(d.into()));
            drive(Config::load()?, dir, u64::MAX, |e| {
                match e {
                    Event::Clip { text, .. } => {
                        println!("{text}");
                        let _ = std::io::stdout().flush();
                    }
                    Event::Note { note, .. } => println!("note: {}", serde_json::to_string(note).unwrap_or_default()),
                    Event::Image { path, .. } => {
                        println!("image: {}", path.display());
                        let _ = std::io::stdout().flush();
                    }
                    Event::Transfer(t) if t.state == Progress::Done => {
                        println!("file{}: {}", if t.direct == Some(true) { " (direct)" } else { "" }, t.path.as_ref().unwrap().display());
                        let _ = std::io::stdout().flush();
                    }
                    Event::Transfer(t) if matches!(t.state, Progress::Failed(_)) => {
                        eprintln!("{}: {:?}", t.name, t.state);
                    }
                    Event::Mouse { device, how } => eprintln!("mouse {device}: {how}"),
                    Event::Connected => eprintln!("connected"),
                    Event::Local(on) => eprintln!("local network only: {on}"),
                    _ => {}
                }
                None
            })
        }
        ["help" | "--help" | "-h"] => {
            print!("{HELP}");
            Ok(())
        }
        _ => {
            eprint!("{HELP}");
            std::process::exit(2);
        }
    }
}

fn run() -> Result<()> {
    app::run()
}

fn ensure_new() -> Result<std::fs::File> {
    let p = config::dir()?.join("config.json");
    if p.exists() {
        bail!("already set up; move {} away to start over", p.display());
    }
    config::lock()
}

/// Asked for once, because finding it out can take a while.
pub fn device_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        #[cfg(windows)]
        let name = win::computer_name();
        #[cfg(target_os = "linux")]
        let name = linux::computer_name();
        #[cfg(target_os = "macos")]
        let name = std::process::Command::new("scutil").args(["--get", "ComputerName"]).output().ok().and_then(|o| String::from_utf8(o.stdout).ok());
        name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Computer".into())
    }).clone()
}

fn stdin() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

/// Asks a device about its files.
fn ask(on: &str, ask: Value) -> Result<Value> {
    let _lock = config::lock()?;
    let req = config::random_hex::<16>();
    let answer = drive(Config::load()?, Some(Cmd::Ask { on: on.into(), req, ask }), 600, |e| match e {
        Event::Answer { answer, direct, .. } => {
            if *direct {
                eprintln!("over the local network");
            }
            Some(answer.clone())
        }
        _ => None,
    })?;
    match answer["error"].as_str() {
        Some(e) => bail!("{e}"),
        None => Ok(answer),
    }
}

/// The result of a transfer that has ended.
fn finished(t: &net::Transfer) -> Option<Result<()>> {
    match &t.state {
        Progress::Waiting | Progress::Active => None,
        Progress::Done => {
            if t.direct == Some(true) {
                eprintln!("over the local network");
            }
            if !t.note.is_empty() {
                eprintln!("{}", t.note);
            }
            Some(Ok(()))
        }
        Progress::Failed(why) => Some(Err(anyhow::anyhow!("{why}"))),
    }
}

/// Run a connection until `done` returns something.
fn drive<T>(cfg: Config, cmd: Option<Cmd>, seconds: u64, done: impl FnMut(&Event) -> Option<T>) -> Result<T> {
    drive_in(None, cfg, cmd, seconds, done)
}

#[tokio::main(flavor = "current_thread")]
async fn drive_in<T>(
    dir: Option<PathBuf>,
    cfg: Config,
    cmd: Option<Cmd>,
    seconds: u64,
    mut done: impl FnMut(&Event) -> Option<T>,
) -> Result<T> {
    let (ev, mut evs) = mpsc::unbounded_channel();
    let dir = dir.or_else(dirs::download_dir).unwrap_or_else(|| ".".into());
    let (client, tx) = Client::new(cfg, None, dir, std::sync::Arc::new(move |e| drop(ev.send(e))));
    if std::env::var("TITIP_LAN").is_ok_and(|v| v == "on") {
        let s = settings::Settings::load();
        if !s.places.is_empty() { let _ = tx.send(Cmd::Places(s.mouse())); }
        let _ = tx.send(Cmd::Lan(true));
    }
    if let Some(c) = cmd {
        let _ = tx.send(c);
    }
    let client = tokio::spawn(client.run());
    let wait = async {
        while let Some(e) = evs.recv().await {
            if let Some(v) = done(&e) {
                return Ok(v);
            }
            match e {
                Event::Rejected => bail!("the relay does not know this device; pair it again"),
                Event::Offline(why) => eprintln!("offline, retrying: {why}"),
                _ => {}
            }
        }
        bail!("the connection task ended")
    };
    let v = tokio::time::timeout(Duration::from_secs(seconds.min(1 << 32)), wait)
        .await
        .context("timed out")??;
    // Let queued frames, such as a roster, leave before the process ends.
    let _ = tx.send(Cmd::Finish);
    let _ = tokio::time::timeout(Duration::from_secs(5), client).await;
    Ok(v)
}
