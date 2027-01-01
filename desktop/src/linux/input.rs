//! Sharing the mouse is not there yet on Linux.
use crate::share::Screen;

pub fn ready() -> bool { false }
pub fn start() {}
pub fn stop() {}
pub fn grab(_: bool, _: (f64, f64)) {}
pub fn held() -> Vec<u16> { vec![] }
pub fn screens() -> Vec<Screen> { vec![] }
pub fn position() -> (f64, f64) { (0.0, 0.0) }
pub fn go(_: (f64, f64), _: Option<u8>) {}
pub fn button(_: u8, _: bool) {}
pub fn scroll(_: f64, _: f64) {}
pub fn key(_: u16, _: bool) -> bool { false }
pub fn scale(_: (f64, f64)) -> f64 { 1.0 }
