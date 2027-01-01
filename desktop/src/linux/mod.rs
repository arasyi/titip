//! What only Linux needs. The modules with the same names next to this folder are for the Mac.
pub mod battery;
pub mod clipboard;
pub mod input;
pub mod keys;
pub mod look;
pub mod notes;
pub mod setup;

/// The name from the settings, or the one on the network.
pub fn computer_name() -> Option<String> {
    let pretty = std::fs::read_to_string("/etc/machine-info").ok().and_then(|s| s.lines()
        .find_map(|l| Some(l.strip_prefix("PRETTY_HOSTNAME=")?.trim_matches(['"', '\'']).to_owned())).filter(|n| !n.is_empty()));
    pretty.or_else(|| Some(std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?.trim().split('.').next()?.to_owned()))
}
