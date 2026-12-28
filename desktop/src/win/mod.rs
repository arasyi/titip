//! What only Windows needs. The modules with the same names next to this folder are for the Mac.
pub mod battery;
pub mod clipboard;
pub mod keys;
pub mod pictures;
pub mod setup;

/// Text for a Windows function.
pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}
