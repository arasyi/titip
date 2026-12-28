//! The clipboard of Windows. Reading waits for the program that owns it, so that belongs on a thread of its own.
use super::wide;
use crate::pictures;
use std::{ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::GlobalFree,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
    },
};

const TEXT: u32 = 13; // CF_UNICODETEXT
const DIB: u32 = 8;
const DIBV5: u32 = 17;
const FILES: u32 = 15; // CF_HDROP
const MAX: usize = 400_000_000;

pub enum Content {
    Nothing,
    /// Marked as something that must not be kept.
    Private,
    Text(String),
    /// The data, and "png" or "bmp".
    Picture(Vec<u8>, &'static str),
}

#[derive(Clone)]
pub struct Clipboard {
    count: u32,
    png: u32,
    /// Programs such as password managers use these to keep something out of histories: the first two just by being there.
    exclude: u32,
    ignore: u32,
    /// And these two if they hold a zero.
    history: u32,
    cloud: u32,
}

/// Open while this exists. Other programs cannot use the clipboard meanwhile.
struct Open;

impl Open {
    fn new() -> Option<Open> {
        // Another program may just be using it.
        (0..10).find_map(|i| {
            if i > 0 { std::thread::sleep(Duration::from_millis(10)) }
            // SAFETY: closed again when this is dropped.
            (unsafe { OpenClipboard(null_mut()) } != 0).then_some(Open)
        })
    }

    fn get(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the memory belongs to the clipboard, which is open, and is copied while it is locked.
        unsafe {
            let h = GetClipboardData(format);
            if h.is_null() { return None }
            let (p, size) = (GlobalLock(h).cast::<u8>(), GlobalSize(h));
            if p.is_null() { return None }
            let data = (size <= MAX).then(|| std::slice::from_raw_parts(p, size).to_vec());
            GlobalUnlock(h);
            data
        }
    }

    fn put(&self, format: u32, data: &[u8]) {
        // SAFETY: the memory is as large as the data, and belongs to the clipboard afterwards.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1));
            if h.is_null() { return }
            let p = GlobalLock(h).cast::<u8>();
            if !p.is_null() {
                p.copy_from_nonoverlapping(data.as_ptr(), data.len());
                GlobalUnlock(h);
                if !SetClipboardData(format, h).is_null() { return }
            }
            GlobalFree(h);
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it was opened by this thread.
        unsafe { CloseClipboard() };
    }
}

fn has(format: u32) -> bool {
    // SAFETY: takes a number.
    unsafe { IsClipboardFormatAvailable(format) != 0 }
}

fn count() -> u32 {
    // SAFETY: takes nothing.
    unsafe { GetClipboardSequenceNumber() }
}

impl Clipboard {
    pub fn new() -> Self {
        // SAFETY: the names end with a zero.
        let format = |name: &str| unsafe { RegisterClipboardFormatW(wide(name).as_ptr()) };
        Clipboard { count: count(), png: format("PNG"), exclude: format("ExcludeClipboardContentFromMonitorProcessing"),
            ignore: format("Clipboard Viewer Ignore"), history: format("CanIncludeInClipboardHistory"), cloud: format("CanUploadToCloudClipboard") }
    }

    /// True once after each change made by another program.
    pub fn changed(&mut self) -> bool {
        let c = count();
        std::mem::replace(&mut self.count, c) != c
    }

    /// What is there now.
    pub fn read(&self) -> Content {
        let Some(open) = Open::new() else { return Content::Nothing };
        let forbidden = |f: u32| has(f) && open.get(f).is_some_and(|d| d.iter().take(4).all(|b| *b == 0));
        if has(self.exclude) || has(self.ignore) || forbidden(self.history) || forbidden(self.cloud) {
            return Content::Private;
        }
        if has(FILES) { return Content::Nothing }
        let text = has(TEXT).then(|| open.get(TEXT)).flatten().map(|d| {
            let all: Vec<u16> = d.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|c| *c != 0).collect();
            // Other systems have only one sign at the end of a line.
            String::from_utf16_lossy(&all).replace("\r\n", "\n")
        }).filter(|t| !t.is_empty());
        let picture = has(self.png) || has(DIB);
        match text {
            // Office programs add a picture of the copied text. Browsers add the address of a copied picture.
            Some(t) if !picture || !crate::history::is_address(&t) => Content::Text(t),
            _ => {
                if let Some(d) = has(self.png).then(|| open.get(self.png)).flatten().filter(|d| d.starts_with(b"\x89PNG")) {
                    return Content::Picture(d, "png");
                }
                match has(DIB).then(|| open.get(DIB)).flatten().and_then(|d| pictures::bmp(&d)) {
                    Some(d) => Content::Picture(d, "bmp"),
                    None => Content::Nothing,
                }
            }
        }
    }

    /// `secret` keeps it out of the history of Windows, and tells other tools the same.
    pub fn set(&mut self, text: &str, secret: bool) {
        if let Some(open) = Open::new() {
            // SAFETY: it is open.
            unsafe { EmptyClipboard() };
            let lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
            let data: Vec<u8> = lines.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            open.put(TEXT, &data);
            if secret {
                open.put(self.exclude, &[1, 0, 0, 0]);
                open.put(self.history, &[0; 4]);
                open.put(self.cloud, &[0; 4]);
            }
        }
        self.count = count();
    }

    pub fn set_png(&mut self, png: &[u8]) {
        let dib = pictures::dib(png);
        if let Some(open) = Open::new() {
            // SAFETY: it is open.
            unsafe { EmptyClipboard() };
            open.put(self.png, png);
            // Many programs do not know PNG here. Windows makes the older formats from this one.
            if let Some(d) = dib { open.put(DIBV5, &d) }
        }
        self.count = count();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test, because there is only one clipboard.
    #[test]
    fn what_is_put_there_can_be_read() {
        let mut c = Clipboard::new();
        c.set("Grüße 👋\nsecond line", false);
        assert!(!c.changed());
        assert!(matches!(c.read(), Content::Text(t) if t == "Grüße 👋\nsecond line"));
        c.set("password", true);
        assert!(matches!(c.read(), Content::Private));
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_fn(5, 3, |x, y| image::Rgba([x as u8 * 50, y as u8 * 80, 9, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        c.set_png(png.get_ref());
        assert!(matches!(c.read(), Content::Picture(d, "png") if d == *png.get_ref()));
        // Windows makes the older format, too, and it is the same picture.
        let old = pictures::bmp(&Open::new().unwrap().get(DIB).unwrap()).unwrap();
        assert_eq!(image::load_from_memory(&old).unwrap().to_rgb8(), image::load_from_memory(png.get_ref()).unwrap().to_rgb8());
        let mut other = Clipboard::new();
        c.set("again", false);
        assert!(other.changed() && !other.changed());
    }
}
