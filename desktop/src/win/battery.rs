use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// How full it is in percent, and whether the computer is plugged in. Nothing on a computer without one.
pub fn read() -> Option<(u8, bool)> {
    let mut s = SYSTEM_POWER_STATUS::default();
    // SAFETY: fills in the structure.
    let ok = unsafe { GetSystemPowerStatus(&mut s) } != 0;
    // 128 means no battery, 255 that nothing is known.
    (ok && s.BatteryFlag & 128 == 0 && s.BatteryLifePercent <= 100).then_some((s.BatteryLifePercent, s.ACLineStatus == 1))
}
