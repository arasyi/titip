//! The number of each key in the USB standard, on a Mac, and on Windows (0xE0.. for the extended ones).
//! Keys travel as the first one, so the layout of the computer that gets them counts.
#![cfg_attr(target_os = "linux", allow(dead_code))]

pub const ESCAPE: u16 = 0x29;
pub const CAPS: u16 = 0x39;
const NONE: u16 = 0xFFFF;

const KEYS: [(u16, u16, u16); 108] = [
    (0x04, 0, 0x1E), (0x05, 11, 0x30), (0x06, 8, 0x2E), (0x07, 2, 0x20), (0x08, 14, 0x12), (0x09, 3, 0x21), (0x0A, 5, 0x22), (0x0B, 4, 0x23),
    (0x0C, 34, 0x17), (0x0D, 38, 0x24), (0x0E, 40, 0x25), (0x0F, 37, 0x26), (0x10, 46, 0x32), (0x11, 45, 0x31), (0x12, 31, 0x18), (0x13, 35, 0x19),
    (0x14, 12, 0x10), (0x15, 15, 0x13), (0x16, 1, 0x1F), (0x17, 17, 0x14), (0x18, 32, 0x16), (0x19, 9, 0x2F), (0x1A, 13, 0x11), (0x1B, 7, 0x2D),
    (0x1C, 16, 0x15), (0x1D, 6, 0x2C), // the letters
    (0x1E, 18, 0x02), (0x1F, 19, 0x03), (0x20, 20, 0x04), (0x21, 21, 0x05), (0x22, 23, 0x06), (0x23, 22, 0x07), (0x24, 26, 0x08), (0x25, 28, 0x09),
    (0x26, 25, 0x0A), (0x27, 29, 0x0B), // 1 to 0
    (0x28, 36, 0x1C), (ESCAPE, 53, 0x01), (0x2A, 51, 0x0E), (0x2B, 48, 0x0F), (0x2C, 49, 0x39), (0x2D, 27, 0x0C), (0x2E, 24, 0x0D), (0x2F, 33, 0x1A),
    (0x30, 30, 0x1B), (0x31, 42, 0x2B), (0x33, 41, 0x27), (0x34, 39, 0x28), (0x35, 50, 0x29), (0x36, 43, 0x33), (0x37, 47, 0x34), (0x38, 44, 0x35),
    (CAPS, 57, 0x3A),
    (0x3A, 122, 0x3B), (0x3B, 120, 0x3C), (0x3C, 99, 0x3D), (0x3D, 118, 0x3E), (0x3E, 96, 0x3F), (0x3F, 97, 0x40), (0x40, 98, 0x41), (0x41, 100, 0x42),
    (0x42, 101, 0x43), (0x43, 109, 0x44), (0x44, 103, 0x57), (0x45, 111, 0x58), // F1 to F12
    (0x46, NONE, 0xE037), (0x47, NONE, 0x46), (0x48, NONE, 0x45), (0x49, 114, 0xE052), (0x4A, 115, 0xE047), (0x4B, 116, 0xE049), (0x4C, 117, 0xE053),
    (0x4D, 119, 0xE04F), (0x4E, 121, 0xE051), (0x4F, 124, 0xE04D), (0x50, 123, 0xE04B), (0x51, 125, 0xE050), (0x52, 126, 0xE048),
    (0x53, 71, 0xE045), (0x54, 75, 0xE035), (0x55, 67, 0x37), (0x56, 78, 0x4A), (0x57, 69, 0x4E), (0x58, 76, 0xE01C), (0x59, 83, 0x4F), (0x5A, 84, 0x50),
    (0x5B, 85, 0x51), (0x5C, 86, 0x4B), (0x5D, 87, 0x4C), (0x5E, 88, 0x4D), (0x5F, 89, 0x47), (0x60, 91, 0x48), (0x61, 92, 0x49), (0x62, 82, 0x52),
    (0x63, 65, 0x53), (0x64, 10, 0x56), (0x65, 110, 0xE05D), (0x68, 105, 0x64), (0x69, 107, 0x65), (0x6A, 113, 0x66),
    // Control, shift, alt and command, on the left and on the right
    (0xE0, 59, 0x1D), (0xE1, 56, 0x2A), (0xE2, 58, 0x38), (0xE3, 55, 0xE05B), (0xE4, 62, 0xE01D), (0xE5, 60, 0x36), (0xE6, 61, 0xE038), (0xE7, 54, 0xE05C),
];

#[cfg(any(target_os = "macos", test))]
pub fn from_mac(code: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.1 == code && code != NONE).map(|k| k.0)
}

#[cfg(any(target_os = "macos", test))]
pub fn to_mac(hid: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.0 == hid && k.1 != NONE).map(|k| k.1)
}

#[cfg(any(windows, target_os = "linux", test))]
pub fn from_windows(scan: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.2 == scan).map(|k| k.0)
}

#[cfg(any(windows, test))]
pub fn to_windows(hid: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.0 == hid).map(|k| k.2)
}

#[cfg(any(target_os = "macos", windows, test))]
pub fn all() -> impl Iterator<Item = u16> {
    KEYS.iter().map(|k| k.0)
}

/// Linux has the numbers of Windows for the keys of the first keyboards, and its own for the later ones.
#[cfg(any(target_os = "linux", test))]
pub fn from_linux(code: u32) -> Option<u16> {
    from_windows(match code {
        69 => 0xE045,
        1..=88 => code as u16,
        96 => 0xE01C, 97 => 0xE01D, 98 => 0xE035, 99 => 0xE037, 100 => 0xE038,
        102 => 0xE047, 103 => 0xE048, 104 => 0xE049, 105 => 0xE04B, 106 => 0xE04D, 107 => 0xE04F, 108 => 0xE050, 109 => 0xE051, 110 => 0xE052, 111 => 0xE053,
        119 => 0x45, 125 => 0xE05B, 126 => 0xE05C, 127 => 0xE05D,
        183..=185 => code as u16 - 183 + 0x64,
        _ => return None,
    })
}

#[cfg(any(target_os = "linux", test))]
pub fn to_linux(hid: u16) -> Option<u32> {
    (1..200).find(|c| from_linux(*c) == Some(hid))
}

/// Command and control trade places between a Mac and another system, so that copying is the same movement of the hand.
pub fn swapped(hid: u16) -> u16 {
    match hid { 0xE0 => 0xE3, 0xE3 => 0xE0, 0xE4 => 0xE7, 0xE7 => 0xE4, h => h }
}

pub fn is_control(hid: u16) -> bool { hid == 0xE0 || hid == 0xE4 }
pub fn is_alt(hid: u16) -> bool { hid == 0xE2 || hid == 0xE6 }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_there_once() {
        for h in all() {
            assert_eq!(from_windows(to_windows(h).unwrap()), Some(h));
            if let Some(m) = to_mac(h) { assert_eq!(from_mac(m), Some(h)) }
            assert_eq!(swapped(swapped(h)), h);
        }
        let linux: std::collections::HashSet<_> = (0..300).filter_map(from_linux).collect();
        assert!(all().all(|h| linux.contains(&h) && to_linux(h).is_some()));
        assert_eq!((from_linux(46), from_linux(29), from_linux(119), from_linux(69)), (Some(0x06), Some(0xE0), Some(0x48), Some(0x53)));
        assert_eq!(all().filter(|h| to_mac(*h).is_none()).count(), 3);
        assert_eq!((from_mac(8), from_mac(NONE)), (Some(0x06), None)); // C
    }
}
