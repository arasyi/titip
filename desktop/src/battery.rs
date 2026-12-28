//! The battery of this computer, for the other devices of the same person.
use std::process::Command;

/// How full it is in percent, and whether the computer is plugged in. Nothing on a computer without one.
pub fn read() -> Option<(u8, bool)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = Command::new("/usr/bin/pmset").args(["-g", "batt"]).output().ok()?;
    parse(&String::from_utf8_lossy(&out.stdout))
}

fn parse(s: &str) -> Option<(u8, bool)> {
    let line = s.lines().find(|l| l.contains("InternalBattery"))?;
    let level = line.split('%').next()?.rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    Some((level, s.lines().next()?.contains("AC Power")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_pmset_says() {
        let s = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=21954659)\t82%; discharging; 3:10 remaining present: true\n";
        assert_eq!(parse(s), Some((82, false)));
        assert_eq!(parse(&s.replace("Battery Power", "AC Power").replace("82%; discharging", "100%; charged")), Some((100, true)));
        assert_eq!(parse("Now drawing from 'AC Power'\n"), None);
    }
}
