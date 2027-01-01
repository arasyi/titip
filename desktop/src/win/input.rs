//! The real mouse and keyboard of this computer, for `share`: watches them, takes them away, and moves them for another computer.
//! The mouse is watched only while another computer is connected, and the keys only while that one has the mouse.
use crate::{hid, share::{self, Did, Screen}};
use std::{cell::Cell, ptr::{null, null_mut}, sync::{Mutex, mpsc}, time::Duration};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI}, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

/// The hooks belong to one thread, and everything about them happens there.
static THREAD: Mutex<Option<u32>> = Mutex::new(None);
const GRAB: u32 = WM_APP + 1;
const GIVE: u32 = WM_APP + 2;
/// The pointer waits under a small window that hides it.
const COVER: i32 = 40;

thread_local! {
    static PARKED: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static KEYS: Cell<HHOOK> = const { Cell::new(null_mut()) };
}

pub fn ready() -> bool { true }

/// Pixels in a point, on the screen that has this place.
pub fn scale(at: (f64, f64)) -> f64 {
    let (mut x, mut y) = (96, 96);
    // SAFETY: fills in the numbers. They stay as they are if this fails.
    unsafe { GetDpiForMonitor(MonitorFromPoint(POINT { x: at.0 as i32, y: at.1 as i32 }, MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    f64::from(x.max(96)) / 96.0
}

fn is_down(vk: u16) -> bool {
    // SAFETY: takes a number.
    unsafe { GetAsyncKeyState(vk.into()) < 0 }
}

/// Whether an event comes from a program. The checks on GitHub have no other hand.
fn is_made(flag: u32) -> bool {
    flag != 0 && !(cfg!(debug_assertions) && std::env::var_os("TITIP_INJECTED").is_some())
}

unsafe extern "system" fn on_mouse(code: i32, what: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows gives a valid event while this runs.
    unsafe {
        let next = || CallNextHookEx(null_mut(), code, what, l);
        if code < 0 { return next() }
        let e = &*(l as *const MSLLHOOKSTRUCT);
        if is_made(e.flags & LLMHF_INJECTED) { return next() } // made by Titip or another program
        let high = (e.mouseData >> 16) as u16;
        let wheel = f64::from(high as i16) * 100.0 / 120.0;
        let side = if high == 1 { 3 } else { 4 };
        let mut now = POINT::default();
        GetCursorPos(&mut now);
        let did = match what as u32 {
            WM_MOUSEMOVE => {
                let from = PARKED.get().unwrap_or((now.x, now.y));
                let (x, y) = (e.pt.x - from.0, e.pt.y - from.1);
                let k = scale((from.0.into(), from.1.into()));
                let held = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].into_iter().any(is_down);
                Did::Move(f64::from(x) / k, f64::from(y) / k, held)
            }
            WM_LBUTTONDOWN => Did::Button(0, true),
            WM_LBUTTONUP => Did::Button(0, false),
            WM_RBUTTONDOWN => Did::Button(1, true),
            WM_RBUTTONUP => Did::Button(1, false),
            WM_MBUTTONDOWN => Did::Button(2, true),
            WM_MBUTTONUP => Did::Button(2, false),
            WM_XBUTTONDOWN => Did::Button(side, true),
            WM_XBUTTONUP => Did::Button(side, false),
            WM_MOUSEWHEEL => Did::Scroll(0.0, wheel),
            WM_MOUSEHWHEEL => Did::Scroll(-wheel, 0.0),
            _ => return next(),
        };
        let at = (now.x.into(), now.y.into());
        let at = if matches!(did, Did::Move(..)) && PARKED.get().is_none() { share::lands(at, (e.pt.x.into(), e.pt.y.into())) } else { at };
        if share::did(did, at) { 1 } else { next() }
    }
}

unsafe extern "system" fn on_key(code: i32, what: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows gives a valid event while this runs.
    unsafe {
        let next = || CallNextHookEx(null_mut(), code, what, l);
        if code < 0 { return next() }
        let e = &*(l as *const KBDLLHOOKSTRUCT);
        // The right Alt key of some layouts also says that Control is pressed, with a number that no key has.
        if is_made(e.flags & LLKHF_INJECTED) { return next() }
        if e.scanCode == 0x21D { return 1 }
        let scan = e.scanCode as u16 | if e.flags & LLKHF_EXTENDED != 0 && e.scanCode != 0x36 { 0xE000 } else { 0 };
        let Some(k) = hid::from_windows(scan) else { return next() };
        if share::did(Did::Key(k, e.flags & LLKHF_UP == 0), (0.0, 0.0)) { 1 } else { next() }
    }
}

unsafe extern "system" fn on_cover(w: HWND, what: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    // SAFETY: as Windows asks for.
    unsafe {
        if what == WM_SETCURSOR { SetCursor(null_mut()); return 1 }
        DefWindowProcW(w, what, a, b)
    }
}

fn watch(tell: &mpsc::Sender<Option<u32>>) {
    // SAFETY: everything is made, used and ended on this thread, and the names outlive their use.
    unsafe {
        let (me, name) = (GetModuleHandleW(null()), super::wide("TitipPointer"));
        let class = WNDCLASSW { lpfnWndProc: Some(on_cover), hInstance: me, lpszClassName: name.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&class); // fails if it is there already, which is fine
        let cover = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED, name.as_ptr(), name.as_ptr(), WS_POPUP,
            0, 0, COVER, COVER, null_mut(), null_mut(), me, null());
        SetLayeredWindowAttributes(cover, 0, 1, LWA_ALPHA);
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), me, 0);
        if hook.is_null() { let _ = tell.send(None); DestroyWindow(cover); return }
        let mut m = std::mem::zeroed::<MSG>();
        PeekMessageW(&mut m, null_mut(), 0, 0, PM_NOREMOVE); // now it can get messages
        let _ = tell.send(Some(GetCurrentThreadId()));
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            match m.message {
                GRAB if m.hwnd.is_null() => {
                    let (x, y) = (GetSystemMetrics(SM_CXSCREEN) / 2, GetSystemMetrics(SM_CYSCREEN) / 2);
                    SetWindowPos(cover, HWND_TOPMOST, x - COVER / 2, y - COVER / 2, COVER, COVER, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    SetCursorPos(x, y);
                    PARKED.set(Some((x, y)));
                    if KEYS.get().is_null() { KEYS.set(SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), me, 0)) }
                }
                GIVE if m.hwnd.is_null() => {
                    PARKED.set(None);
                    if !KEYS.get().is_null() { UnhookWindowsHookEx(KEYS.replace(null_mut())); }
                    ShowWindow(cover, SW_HIDE);
                    SetCursorPos(m.wParam as i32, m.lParam as i32);
                }
                _ => { TranslateMessage(&m); DispatchMessageW(&m); }
            }
        }
        if !KEYS.get().is_null() { UnhookWindowsHookEx(KEYS.replace(null_mut())); }
        PARKED.set(None);
        UnhookWindowsHookEx(hook);
        DestroyWindow(cover);
    }
}

pub fn start() {
    let mut now = THREAD.lock().unwrap();
    if now.is_some() { return }
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("mouse-hook".into()).spawn(move || watch(&tx)).expect("a new thread");
    *now = rx.recv_timeout(Duration::from_secs(5)).ok().flatten();
    if now.is_none() { eprintln!("Windows does not let Titip watch the mouse") }
}

fn post(what: u32, a: i32, b: i32) {
    // SAFETY: takes numbers.
    if let Some(t) = *THREAD.lock().unwrap() { unsafe { PostThreadMessageW(t, what, a as WPARAM, b as LPARAM) }; }
}

pub fn stop() {
    post(WM_QUIT, 0, 0);
    *THREAD.lock().unwrap() = None;
}

pub fn grab(on: bool, to: (f64, f64)) {
    if on { post(GRAB, 0, 0) } else { post(GIVE, to.0.round() as i32, to.1.round() as i32) }
}

pub fn held() -> Vec<u16> {
    hid::all().filter(|h| hid::to_windows(*h).is_some_and(|scan| {
        // SAFETY: takes numbers.
        let vk = unsafe { MapVirtualKeyW(scan.into(), MAPVK_VSC_TO_VK_EX) } as u16;
        vk != 0 && is_down(vk)
    })).collect()
}

unsafe extern "system" fn on_screen(_: HMONITOR, _: HDC, r: *mut RECT, all: LPARAM) -> i32 {
    // SAFETY: `screens` gives its own list, and Windows a valid rectangle.
    unsafe {
        let r = &*r;
        (*(all as *mut Vec<Screen>)).push(Screen { x: r.left.into(), y: r.top.into(), w: (r.right - r.left).into(), h: (r.bottom - r.top).into() });
    }
    1
}

/// The main screen is the first one.
pub fn screens() -> Vec<Screen> {
    let mut all: Vec<Screen> = vec![];
    // SAFETY: the list lives until this returns.
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(on_screen), &raw mut all as LPARAM) };
    all.sort_by_key(|s| (s.x, s.y) != (0.0, 0.0)); // it begins at 0, 0
    all
}

pub fn position() -> (f64, f64) {
    let mut p = POINT::default();
    // SAFETY: fills in the point.
    unsafe { GetCursorPos(&mut p) };
    (p.x.into(), p.y.into())
}

fn send(e: INPUT) {
    // SAFETY: one event of the right size.
    unsafe { SendInput(1, &e, size_of::<INPUT>() as i32) };
}

fn mouse(flags: u32, data: i32) {
    send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } });
}

pub fn go(to: (f64, f64), _: Option<u8>) {
    // SAFETY: takes numbers.
    unsafe { SetCursorPos(to.0.round() as i32, to.1.round() as i32) };
    mouse(MOUSEEVENTF_MOVE, 0); // no movement, but it keeps the screen on
}

pub fn button(n: u8, down: bool) {
    let (d, u, data) = match n {
        0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        n => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, i32::from(n) - 2),
    };
    mouse(if down { d } else { u }, data);
}

/// One step of a wheel is 120, and moves about 100 points.
pub fn scroll(x: f64, y: f64) {
    static REST: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));
    let mut r = REST.lock().unwrap();
    *r = (r.0 - x * 1.2, r.1 + y * 1.2);
    let (a, b) = (r.0.trunc(), r.1.trunc());
    *r = (r.0 - a, r.1 - b);
    if b != 0.0 { mouse(MOUSEEVENTF_WHEEL, b as i32) }
    if a != 0.0 { mouse(MOUSEEVENTF_HWHEEL, a as i32) }
}

pub fn key(hid: u16, down: bool) -> bool {
    let Some(scan) = hid::to_windows(hid) else { return false };
    let up = if down { 0 } else { KEYEVENTF_KEYUP };
    let (vk, code, flags) = match hid {
        0x48 => (VK_PAUSE, 0, 0), // these two share a number
        0x53 => (VK_NUMLOCK, 0x45, KEYEVENTF_EXTENDEDKEY),
        _ => (0, scan & 0xFF, KEYEVENTF_SCANCODE | if scan > 0xFF { KEYEVENTF_EXTENDEDKEY } else { 0 }),
    };
    send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: code, dwFlags: flags | up, time: 0, dwExtraInfo: 0 } } });
    true
}
