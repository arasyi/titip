#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod clipboard;
mod config;
mod crypto;
mod files;
mod net;
#[cfg(target_os = "macos")]
mod settings;

use anyhow::{Context, Result, bail};
use config::Config;
use net::{Client, Cmd, Event, MAX_TEXT, Progress};
use std::{
    io::{Read, Write},
    time::Duration,
};
use tokio::sync::mpsc;

const HELP: &str = "\
Titip: clipboard sync between your own devices

  titip                          run the menu bar app
  titip init <relay URL>         start a group (relay key is read from stdin)
  titip join                     join a group (pairing code is read from stdin)
  titip pair                     show a pairing code and wait for the new device
  titip devices                  list the devices in the group
  titip remove <device id>       remove a device from the group
  titip send                     send stdin as a clipboard text
  titip send-file <path>         send a file
  titip listen [folder]          print clipboard texts, and save files in the folder
  titip autostart on|off         start the app at login

While the menu bar app runs, use its menu instead.
";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["run"] => run(),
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
        ["pair"] => {
            let _lock = config::lock()?;
            let name = drive(Config::load()?, Some(Cmd::Invite), net::INVITE_TTL_S, |e| match e {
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
        ["devices"] => {
            let c = Config::load()?;
            for d in &c.devices {
                println!("{}  {}{}", d.id, d.name, if d.id == c.device { " (this device)" } else { "" });
            }
            Ok(())
        }
        ["remove", id] => {
            let _lock = config::lock()?;
            let c = Config::load()?;
            if !c.peers().any(|d| d.id == id) {
                bail!("no other device has the id {id}; see `titip devices`");
            }
            drive(c, Some(Cmd::Remove(id.into())), 30, |e| matches!(e, Event::Idle).then_some(()))
        }
        ["send"] => {
            let _lock = config::lock()?;
            let (c, text) = (Config::load()?, stdin()?);
            if text.is_empty() || text.len() > MAX_TEXT {
                bail!("the text must have 1 to {MAX_TEXT} bytes");
            }
            if c.peers().next().is_none() {
                bail!("there is no other device in the group");
            }
            drive(c, Some(Cmd::Clip(text)), 30, |e| matches!(e, Event::Sent).then_some(()))
        }
        ["send-file", path] => {
            let _lock = config::lock()?;
            let c = Cmd::SendFile { path: path.into(), to: None };
            drive(Config::load()?, Some(c), 1800, |e| match e {
                Event::Transfer(t) => match &t.state {
                    Progress::Active => None,
                    Progress::Done => Some(Ok(())),
                    Progress::Failed(why) => Some(Err(anyhow::anyhow!("{why}"))),
                },
                _ => None,
            })?
        }
        #[cfg(target_os = "macos")]
        ["autostart", on @ ("on" | "off")] => settings::autostart::set(on == "on"),
        ["listen", ref dir @ ..] if dir.len() <= 1 => {
            let _lock = config::lock()?;
            let dir = dir.first().map(|d| Cmd::ReceiveIn(d.into()));
            drive(Config::load()?, dir, u64::MAX, |e| {
                match e {
                    Event::Clip { text, .. } => {
                        println!("{text}");
                        let _ = std::io::stdout().flush();
                    }
                    Event::Transfer(t) if t.state == Progress::Done => {
                        println!("file: {}", t.path.as_ref().unwrap().display());
                        let _ = std::io::stdout().flush();
                    }
                    Event::Transfer(t) if matches!(t.state, Progress::Failed(_)) => {
                        eprintln!("{}: {:?}", t.name, t.state);
                    }
                    Event::Connected => eprintln!("connected"),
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

#[cfg(target_os = "macos")]
fn run() -> Result<()> {
    app::run()
}

#[cfg(not(target_os = "macos"))]
fn run() -> Result<()> {
    bail!("the tray app only supports macOS so far; the other commands work here")
}

fn ensure_new() -> Result<std::fs::File> {
    let p = config::dir()?.join("config.json");
    if p.exists() {
        bail!("already set up; move {} away to start over", p.display());
    }
    config::lock()
}

pub fn device_name() -> String {
    let out = if cfg!(target_os = "macos") {
        std::process::Command::new("scutil").args(["--get", "ComputerName"]).output()
    } else {
        std::process::Command::new("hostname").output()
    };
    out.ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Computer".into())
}

fn stdin() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

/// Run a connection until `done` returns something.
#[tokio::main(flavor = "current_thread")]
async fn drive<T>(
    cfg: Config,
    cmd: Option<Cmd>,
    seconds: u64,
    mut done: impl FnMut(&Event) -> Option<T>,
) -> Result<T> {
    let (ev, mut evs) = mpsc::unbounded_channel();
    let dir = dirs::download_dir().unwrap_or_else(|| ".".into());
    let (client, tx) = Client::new(cfg, None, dir, std::sync::Arc::new(move |e| drop(ev.send(e))));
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
