pub mod clone_dialog;
pub mod create_dialog;
pub mod display_window;
pub mod settings_dialog;
pub mod window;

use gtk4::gdk::Display;
use gtk4::{CssProvider, IconTheme, STYLE_PROVIDER_PRIORITY_APPLICATION};
use std::path::Path;

pub fn load_css() {
    let provider = CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        // Add local repo icons dir so running from the build tree finds org.midnightbsd.bh
        let local_icons = Path::new("data/icons");
        if local_icons.is_dir() {
            IconTheme::for_display(&display).add_search_path(local_icons);
        }
    }
}
