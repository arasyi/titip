//! macOS clipboard access. Only touch this from the main thread.
use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF};
use objc2_foundation::{NSData, NSString};

/// Markers that password managers and clipboard tools put on content that must not be kept.
/// See https://nspasteboard.org
const PRIVATE: [&str; 3] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
    "com.agilebits.onepassword",
];

pub enum Content {
    Nothing,
    /// Marked as something that must not be kept.
    Private,
    Text(String),
    /// The data, and "png" or "tiff".
    Picture(Vec<u8>, &'static str),
}

pub struct Clipboard {
    pb: Retained<NSPasteboard>,
    count: isize,
}

impl Clipboard {
    pub fn new() -> Self {
        // A named pasteboard lets tests run without touching the user's clipboard.
        let pb = match std::env::var("TITIP_PASTEBOARD") {
            Ok(n) => NSPasteboard::pasteboardWithName(&NSString::from_str(&n)),
            Err(_) => NSPasteboard::generalPasteboard(),
        };
        let count = pb.changeCount();
        Clipboard { pb, count }
    }

    /// True once after each change made by another program.
    pub fn changed(&mut self) -> bool {
        let c = self.pb.changeCount();
        std::mem::replace(&mut self.count, c) != c
    }

    /// What is there now.
    pub fn read(&self) -> Content {
        let types: Vec<String> = self.pb.types().map(|t| t.iter().map(|t| t.to_string()).collect()).unwrap_or_default();
        if types.iter().any(|t| PRIVATE.contains(&t.as_str())) {
            return Content::Private;
        }
        // A copied file also has a picture: its icon.
        if types.contains(&unsafe { NSPasteboardTypeFileURL }.to_string()) {
            return Content::Nothing;
        }
        let text = self.pb.stringForType(unsafe { NSPasteboardTypeString }).map(|s| s.to_string()).filter(|s| !s.is_empty());
        let picture = [(unsafe { NSPasteboardTypePNG }, "png"), (unsafe { NSPasteboardTypeTIFF }, "tiff")].into_iter()
            .find(|(t, _)| types.contains(&t.to_string()));
        match (text, picture) {
            // Office programs add a picture of the copied text. Browsers add the address of a copied picture.
            (Some(t), p) if p.is_none() || !is_address(&t) => Content::Text(t),
            (_, Some((t, ext))) => match self.pb.dataForType(t) {
                Some(d) if !d.is_empty() => Content::Picture(d.to_vec(), ext),
                _ => Content::Nothing,
            },
            _ => Content::Nothing,
        }
    }

    /// `secret` tells clipboard tools not to keep it.
    pub fn set(&mut self, text: &str, secret: bool) {
        self.pb.clearContents();
        self.pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
        if secret {
            self.pb.setString_forType(&NSString::from_str(""), &NSString::from_str(PRIVATE[0]));
        }
        self.count = self.pb.changeCount();
    }

    pub fn set_png(&mut self, png: &[u8]) {
        self.pb.clearContents();
        self.pb.setData_forType(Some(&NSData::with_bytes(png)), unsafe { NSPasteboardTypePNG });
        self.count = self.pb.changeCount();
    }
}

fn is_address(text: &str) -> bool {
    let t = text.trim();
    !t.contains(char::is_whitespace) && ["http://", "https://", "data:", "file:"].iter().any(|p| t.starts_with(p))
}
