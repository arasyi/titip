//! The clipboard of Linux, over X11. That also works in Wayland sessions of GNOME, which keeps both the same, and
//! does not let a program without a window see the clipboard in any other way.
use crate::history::is_address;
use std::{
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering::Relaxed}},
    time::{Duration, Instant},
};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::{Connection, RequestConnection},
    errors::ReplyError,
    protocol::{Event, xfixes::{ConnectionExt as _, SelectionEventMask}, xproto::*},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// Password managers add this to something that must not be kept.
const HINT: &str = "x-kde-passwordManagerHint";
const TEXTS: [&str; 5] = ["UTF8_STRING", "text/plain;charset=utf-8", "text/plain", "STRING", "TEXT"];
const PICTURES: [(&str, &str); 4] = [("image/png", "png"), ("image/jpeg", "jpeg"), ("image/bmp", "bmp"), ("image/tiff", "tiff")];
const FILES: [&str; 2] = ["text/uri-list", "x-special/gnome-copied-files"];
const MAX: usize = 400_000_000;
/// How long the program that owns the clipboard may take for the next piece of it.
const PATIENCE: Duration = Duration::from_secs(3);

pub enum Content {
    Nothing,
    /// Marked as something that must not be kept.
    Private,
    Text(String),
    /// The data, and what it is, such as "png".
    Picture(Vec<u8>, &'static str),
}

type Any<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// What Titip put on the clipboard: the data for each format. X11 asks for it whenever something is pasted.
type Own = Vec<(&'static str, Arc<Vec<u8>>)>;

#[derive(Default)]
struct Shared {
    own: Mutex<Own>,
    /// How often another program changed the clipboard.
    changes: AtomicU64,
    /// The connection that owns what Titip puts there, and its window.
    server: Mutex<Option<(Arc<RustConnection>, Window)>>,
}

#[derive(Clone)]
pub struct Clipboard {
    shared: Arc<Shared>,
    seen: u64,
}

/// Tests use another selection, so that they do not touch the clipboard of the user.
fn selection(c: &RustConnection) -> Any<Atom> {
    let name = std::env::var("TITIP_PASTEBOARD").unwrap_or_else(|_| "CLIPBOARD".into());
    atom(c, &name)
}

fn atom(c: &RustConnection, name: &str) -> Any<Atom> { Ok(c.intern_atom(false, name.as_bytes())?.reply()?.atom) }

/// A connection with a window that nobody sees. It gets messages about its properties.
fn connect() -> Any<(RustConnection, Window)> {
    let (c, screen) = x11rb::connect(None)?;
    let (w, root) = (c.generate_id()?, c.setup().roots[screen].root);
    c.create_window(0, w, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE))?;
    Ok((c, w))
}

impl Clipboard {
    pub fn new() -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::spawn(move || {
            let mut told = false;
            loop {
                if let Err(e) = serve(&s) && !std::mem::replace(&mut told, true) { eprintln!("the clipboard cannot be used now: {e}") }
                *s.server.lock().unwrap() = None;
                std::thread::sleep(Duration::from_secs(3)); // the X server may come back
            }
        });
        Clipboard { shared, seen: 0 }
    }

    /// True once after each change made by another program.
    pub fn changed(&mut self) -> bool {
        let n = self.shared.changes.load(Relaxed);
        std::mem::replace(&mut self.seen, n) != n
    }

    /// What is there now. This waits for the program that owns it.
    pub fn read(&self) -> Content {
        read().unwrap_or_else(|e| { eprintln!("cannot read the clipboard: {e}"); Content::Nothing })
    }

    /// `secret` tells clipboard tools not to keep it.
    pub fn set(&mut self, text: &str, secret: bool) {
        let data = Arc::new(text.as_bytes().to_vec());
        let mut own: Own = TEXTS.iter().map(|t| (*t, data.clone())).collect();
        if secret { own.push((HINT, Arc::new(b"secret".to_vec()))) }
        self.put(own);
    }

    pub fn set_png(&mut self, png: &[u8]) { self.put(vec![("image/png", Arc::new(png.to_vec()))]) }

    fn put(&mut self, own: Own) {
        *self.shared.own.lock().unwrap() = own;
        // Without a connection, it is offered as soon as there is one.
        if let Some((c, w)) = &*self.shared.server.lock().unwrap() && let Err(e) = offer(c, *w) { eprintln!("cannot use the clipboard: {e}") }
    }
}

fn offer(c: &RustConnection, w: Window) -> Any<()> {
    c.set_selection_owner(w, selection(c)?, CURRENT_TIME)?;
    c.flush()?;
    Ok(())
}

/// A large answer goes in pieces: the next one when the other program has taken the last.
struct Pieces { to: Window, property: Atom, kind: Atom, data: Arc<Vec<u8>>, at: usize, since: Instant }

/// Counts changes, and gives other programs what Titip put on the clipboard. Only returns if the connection is lost.
fn serve(s: &Shared) -> Any<()> {
    let (c, w) = connect()?;
    let c = Arc::new(c);
    let clipboard = selection(&c)?;
    c.xfixes_query_version(5, 0)?.reply()?;
    c.xfixes_select_selection_input(w, clipboard, SelectionEventMask::SET_SELECTION_OWNER)?.check()?;
    let (targets, incr) = (atom(&c, "TARGETS")?, atom(&c, "INCR")?);
    let piece = (c.maximum_request_bytes() / 2).min(200_000);
    *s.server.lock().unwrap() = Some((c.clone(), w));
    if !s.own.lock().unwrap().is_empty() { offer(&c, w)? }
    let mut pieces: Vec<Pieces> = vec![];
    loop {
        match c.wait_for_event()? {
            Event::XfixesSelectionNotify(e) if e.owner != w && e.owner != NONE => {
                s.own.lock().unwrap().clear();
                s.changes.fetch_add(1, Relaxed);
            }
            Event::SelectionRequest(e) => {
                let own = s.own.lock().unwrap().clone();
                let mut answer = |property: Atom| -> Any<bool> {
                    if e.target == targets {
                        let mut all = vec![targets];
                        for (n, _) in &own { all.push(atom(&c, n)?) }
                        c.change_property32(PropMode::REPLACE, e.requestor, property, AtomEnum::ATOM, &all)?.check()?;
                        return Ok(true);
                    }
                    for (n, data) in &own {
                        if atom(&c, n)? != e.target { continue }
                        if data.len() <= piece {
                            c.change_property8(PropMode::REPLACE, e.requestor, property, e.target, data)?.check()?;
                        } else {
                            c.change_window_attributes(e.requestor, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))?.check()?;
                            c.change_property32(PropMode::REPLACE, e.requestor, property, incr, &[data.len() as u32])?.check()?;
                            pieces.retain(|p| p.since.elapsed() < Duration::from_secs(60));
                            pieces.push(Pieces { to: e.requestor, property, kind: e.target, data: data.clone(), at: 0, since: Instant::now() });
                        }
                        return Ok(true);
                    }
                    Ok(false)
                };
                // Old programs leave the property out. The other program can also be gone already.
                let property = if e.property == NONE { e.target } else { e.property };
                let ok = answer(property).unwrap_or(false);
                let told = SelectionNotifyEvent { response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: e.time, requestor: e.requestor,
                    selection: e.selection, target: e.target, property: if ok { property } else { NONE } };
                c.send_event(false, e.requestor, EventMask::NO_EVENT, told)?.ignore_error();
                c.flush()?;
            }
            Event::PropertyNotify(e) if e.state == Property::DELETE => {
                let Some(i) = pieces.iter().position(|p| p.to == e.window && p.property == e.atom) else { continue };
                let p = &mut pieces[i];
                let end = (p.at + piece).min(p.data.len());
                // An empty piece is the end.
                let sent = c.change_property8(PropMode::REPLACE, p.to, p.property, p.kind, &p.data[p.at..end])?.check();
                if matches!(sent, Err(ReplyError::ConnectionError(_))) { sent?; }
                let last = p.at == end;
                (p.at, p.since) = (end, Instant::now());
                if last || sent_failed(&c, p.to) { pieces.remove(i); }
            }
            _ => {}
        }
    }
}

/// Whether the window of the other program is gone.
fn sent_failed(c: &RustConnection, w: Window) -> bool { c.get_window_attributes(w).ok().and_then(|r| r.reply().ok()).is_none() }

/// The next message that `want` takes, if it comes in time.
fn wait<T>(c: &RustConnection, mut want: impl FnMut(&Event) -> Option<T>) -> Any<Option<T>> {
    let end = Instant::now() + PATIENCE;
    while Instant::now() < end {
        match c.poll_for_event()? {
            Some(e) => if let Some(t) = want(&e) { return Ok(Some(t)) },
            None => std::thread::sleep(Duration::from_millis(3)),
        }
    }
    Ok(None)
}

fn get(c: &RustConnection, w: Window, from: Atom, format: &str) -> Any<Option<Vec<u8>>> {
    let (target, to, incr) = (atom(c, format)?, atom(c, "TITIP")?, atom(c, "INCR")?);
    c.delete_property(w, to)?;
    c.convert_selection(w, from, target, to, CURRENT_TIME)?;
    c.flush()?;
    let Some(true) = wait(c, |e| match e { Event::SelectionNotify(e) if e.target == target => Some(e.property != NONE), _ => None })? else { return Ok(None) };
    let take = || -> Any<(Atom, Vec<u8>)> {
        let r = c.get_property(true, w, to, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
        c.flush()?;
        Ok((r.type_, r.value))
    };
    let (kind, mut data) = take()?;
    if kind != incr { return Ok(Some(data)) }
    data.clear();
    loop {
        let new = wait(c, |e| matches!(e, Event::PropertyNotify(e) if e.atom == to && e.state == Property::NEW_VALUE).then_some(()))?;
        if new.is_none() { return Ok(None) }
        let (_, piece) = take()?;
        if piece.is_empty() { return Ok(Some(data)) }
        data.extend(piece);
        if data.len() > MAX { return Ok(None) }
    }
}

fn read() -> Any<Content> {
    let (c, w) = connect()?;
    let from = selection(&c)?;
    if c.get_selection_owner(from)?.reply()?.owner == NONE { return Ok(Content::Nothing) }
    let Some(list) = get(&c, w, from, "TARGETS")? else { return Ok(Content::Nothing) };
    let mut types = vec![];
    for a in list.chunks_exact(4) {
        let a = u32::from_ne_bytes(a.try_into()?);
        if a != NONE && let Ok(r) = c.get_atom_name(a)?.reply() { types.push(String::from_utf8_lossy(&r.name).into_owned()) }
    }
    let has = |t: &str| types.iter().any(|x| x == t);
    if has(HINT) && get(&c, w, from, HINT)?.is_none_or(|h| h.starts_with(b"secret")) { return Ok(Content::Private) }
    if FILES.iter().any(|t| has(t)) { return Ok(Content::Nothing) }
    let text = match TEXTS.iter().take(3).find(|t| has(t)) {
        Some(t) => get(&c, w, from, t)?.and_then(|d| String::from_utf8(d).ok()).map(|t| t.trim_end_matches('\0').to_owned()).filter(|t| !t.is_empty()),
        None => None,
    };
    let picture = PICTURES.iter().find(|p| has(p.0));
    Ok(match (text, picture) {
        // Office programs add a picture of the copied text. Browsers add the address of a copied picture.
        (Some(t), p) if p.is_none() || !is_address(&t) => Content::Text(t),
        (_, Some((t, ext))) => match get(&c, w, from, t)? {
            Some(d) if !d.is_empty() => Content::Picture(d, ext),
            _ => Content::Nothing,
        },
        _ => Content::Nothing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs an X server, so the end-to-end checks ask for it.
    #[test]
    #[ignore]
    fn texts_and_large_pictures_go_there_and_back() {
        // SAFETY: the only test that runs then.
        unsafe { std::env::set_var("TITIP_PASTEBOARD", format!("TITIP_{}", std::process::id())) };
        let (mut a, mut b) = (Clipboard::new(), Clipboard::new());
        std::thread::sleep(Duration::from_millis(500));
        a.set("Grüße 👋", false);
        std::thread::sleep(Duration::from_millis(300));
        assert!(b.changed() && !b.changed() && !a.changed());
        assert!(matches!(b.read(), Content::Text(t) if t == "Grüße 👋"));
        let big: Vec<u8> = (0..5_000_000u32).map(|n| (n * 7 / 3) as u8).collect();
        b.set_png(&big);
        std::thread::sleep(Duration::from_millis(300));
        assert!(a.changed() && !b.changed());
        assert!(matches!(a.read(), Content::Picture(d, "png") if d == big));
        a.set("a password", true);
        std::thread::sleep(Duration::from_millis(300));
        assert!(matches!(b.read(), Content::Private));
    }
}
