//! The colours of the title bar. GTK takes them from the theme of the desktop, and draws a light one
//! if that theme has no dark form or is not installed, although the page below it is dark.
use gtk::prelude::*;
use std::cell::Cell;
use tao::window::Theme;

thread_local!(static OWN: Cell<Option<Theme>> = const { Cell::new(None) });

fn css(dark: bool) -> String {
    let (back, text, line) = if dark { ("#232727", "#eceeee", "#353b3b") } else { ("#f3f5f5", "#1a1e1e", "#e1e5e5") }; // as in ui.html
    format!(".titlebar {{ background:{back}; color:{text}; border-color:{line}; box-shadow:none; text-shadow:none; }}
        .titlebar .title {{ color:{text}; }}
        .titlebar button.titlebutton {{ color:{text}; background:none; border-color:transparent; box-shadow:none; text-shadow:none; -gtk-icon-shadow:none; }}
        .titlebar button.titlebutton:hover {{ background:alpha({text}, .12); }}")
}

/// What the user chose in Titip. Nothing means as the desktop does.
pub fn choose(theme: Option<Theme>) {
    OWN.set(theme);
}

/// Once, after GTK has started.
pub fn follow() {
    let (Some(settings), Some(screen)) = (gtk::Settings::default(), gtk::gdk::Screen::default()) else { return };
    let provider = gtk::CssProvider::new();
    gtk::StyleContext::add_provider_for_screen(&screen, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let paint = move |s: &gtk::Settings| {
        let dark = s.is_gtk_application_prefer_dark_theme();
        // The desktop changed, but here the user chose something else. Setting it comes back here.
        if let Some(own) = OWN.get().map(|t| t == Theme::Dark).filter(|&own| own != dark) {
            return s.set_gtk_application_prefer_dark_theme(own);
        }
        if let Err(e) = provider.load_from_data(css(dark).as_bytes()) { eprintln!("the title bar keeps its colours: {e}") }
    };
    paint(&settings);
    settings.connect_gtk_application_prefer_dark_theme_notify(paint);
}
