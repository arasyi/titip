//! What only Windows needs. The modules with the same names next to this folder are for the Mac.
pub mod battery;
pub mod clipboard;
pub mod input;
pub mod keys;
pub mod notes;
pub mod setup;

/// Ends this program at once. Everything is saved when it changes, so nothing is lost.
pub fn end() -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: always allowed for the own process.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    std::process::exit(0)
}

/// Text for a Windows function.
pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_ref().encode_wide().chain([0]).collect()
}

pub fn computer_name() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};
    let mut buffer = [0u16; 256];
    let mut n = buffer.len() as u32;
    // SAFETY: the buffer is as long as it says.
    let ok = unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, buffer.as_mut_ptr(), &mut n) } != 0;
    ok.then(|| String::from_utf16_lossy(&buffer[..n as usize]))
}
