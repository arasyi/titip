//! macOS clipboard access. Only touch this from the main thread.
use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypeString};
use objc2_foundation::NSString;

/// Markers that password managers and clipboard tools put on content that must not be kept.
/// See https://nspasteboard.org
const PRIVATE: [&str; 3] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
    "com.agilebits.onepassword",
];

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

    /// Plain text, unless the content is marked private or is a copied file.
    pub fn text(&self) -> Option<String> {
        let file = unsafe { NSPasteboardTypeFileURL }.to_string();
        for t in self.pb.types()? {
            let t = t.to_string();
            if PRIVATE.contains(&t.as_str()) || t == file {
                return None;
            }
        }
        let s = self.pb.stringForType(unsafe { NSPasteboardTypeString })?.to_string();
        (!s.is_empty()).then_some(s)
    }

    pub fn set(&mut self, text: &str) {
        self.pb.clearContents();
        self.pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
        self.count = self.pb.changeCount();
    }
}
