use std::{fs, path::Path};

/// How full it is in percent, and whether the computer is plugged in. Nothing on a computer without one.
pub fn read() -> Option<(u8, bool)> { look(Path::new("/sys/class/power_supply")) }

fn look(dir: &Path) -> Option<(u8, bool)> {
    let (mut level, mut plugged) = (None, false);
    for d in fs::read_dir(dir).ok()?.flatten() {
        let get = |n: &str| fs::read_to_string(d.path().join(n)).map(|s| s.trim().to_owned()).unwrap_or_default();
        match get("type").as_str() {
            // A mouse or a headset has one, too.
            "Battery" if get("scope") != "Device" => {
                level = level.or(get("capacity").parse().ok().filter(|n| *n <= 100));
                plugged |= ["Charging", "Full", "Not charging"].contains(&get("status").as_str());
            }
            "Mains" | "USB" => plugged |= get("online") == "1",
            _ => {}
        }
    }
    level.map(|l| (l, plugged))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_battery_of_the_computer_counts() {
        let dir = std::env::temp_dir().join(format!("titip-{}", crate::config::random_hex::<8>()));
        let put = |d: &str, files: &[(&str, &str)]| {
            fs::create_dir_all(dir.join(d)).unwrap();
            for (n, v) in files { fs::write(dir.join(d).join(n), format!("{v}\n")).unwrap() }
        };
        put("mouse", &[("type", "Battery"), ("scope", "Device"), ("capacity", "7"), ("status", "Discharging")]);
        assert_eq!(look(&dir), None);
        put("BAT0", &[("type", "Battery"), ("capacity", "64"), ("status", "Discharging")]);
        put("AC", &[("type", "Mains"), ("online", "0")]);
        assert_eq!(look(&dir), Some((64, false)));
        put("AC", &[("online", "1")]);
        assert_eq!(look(&dir), Some((64, true)));
        fs::remove_dir_all(dir).unwrap();
    }
}
