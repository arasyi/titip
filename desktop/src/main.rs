#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod clipboard;
mod config;
mod crypto;
mod net;

use anyhow::{Result, bail};
use config::Config;
use net::{Client, Event, MAX_TEXT};
use std::io::{Read, Write};
use tokio::sync::mpsc;

const HELP: &str = "\
Titip: clipboard sync between your own devices

  titip                          run the menu bar app
  titip init <relay URL>         create a group (relay key is read from stdin)
  titip join                     join a group (pairing code is read from stdin)
  titip pair                     print the pairing code as a QR code
  titip send                     send stdin as a clipboard text, then exit
  titip listen                   print every clipboard text that arrives
";

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["run"] => run(),
        ["init", relay] => {
            ensure_new()?;
            Config::new(relay, stdin()?.trim())?.save()?;
            println!("Group created. Run `titip pair` to add a phone.");
            Ok(())
        }
        ["join"] => {
            ensure_new()?;
            Config::from_pairing(&stdin()?)?.save()?;
            println!("Joined.");
            Ok(())
        }
        ["pair"] => {
            let uri = Config::load()?.pairing();
            let qr = qrcode::QrCode::new(&uri)?;
            println!("{}", qr.render::<qrcode::render::unicode::Dense1x2>().build());
            println!("Anyone with this code can read your synced clipboard:\n{uri}");
            Ok(())
        }
        ["send"] => send(stdin()?),
        ["listen"] => listen(),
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
    app::run(Config::load()?)
}

#[cfg(not(target_os = "macos"))]
fn run() -> Result<()> {
    bail!("the tray app only supports macOS so far; `send` and `listen` work here")
}

fn ensure_new() -> Result<()> {
    let p = config::dir()?.join("config.json");
    if p.exists() {
        bail!("already set up; move {} away to start over", p.display());
    }
    Ok(())
}

fn stdin() -> Result<String> {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

/// The command line tools connect as a device of their own, beside the running app.
fn cli_config() -> Result<Config> {
    Ok(Config { device: config::random_hex::<8>(), ..Config::load()? })
}

#[tokio::main(flavor = "current_thread")]
async fn send(text: String) -> Result<()> {
    if text.is_empty() || text.len() > MAX_TEXT {
        bail!("the text must have 1 to {MAX_TEXT} bytes");
    }
    let (ev, mut evs) = mpsc::unbounded_channel();
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(text)?;
    let client = Client::new(cli_config()?, None, move |e| drop(ev.send(e)))?;
    let wait = async {
        while let Some(e) = evs.recv().await {
            match e {
                Event::Sent => return Ok(()),
                Event::Rejected => bail!("the relay refused this device's keys"),
                Event::Offline(why) => eprintln!("offline, retrying: {why}"),
                _ => {}
            }
        }
        bail!("connection task ended")
    };
    tokio::select! {
        _ = client.run(rx) => bail!("connection task ended"),
        r = tokio::time::timeout(std::time::Duration::from_secs(30), wait) => r?,
    }
}

#[tokio::main(flavor = "current_thread")]
async fn listen() -> Result<()> {
    let (_tx, rx) = mpsc::unbounded_channel();
    Client::new(cli_config()?, None, |e| match e {
        Event::Clip { text, .. } => {
            println!("{text}");
            let _ = std::io::stdout().flush();
        }
        Event::Rejected => eprintln!("the relay refused this device's keys"),
        Event::Offline(why) => eprintln!("offline, retrying: {why}"),
        Event::Connected => eprintln!("connected"),
        _ => {}
    })?
    .run(rx)
    .await;
    Ok(())
}
