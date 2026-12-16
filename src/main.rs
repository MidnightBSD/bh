mod bhyve;
mod model;
mod profiles;
mod storage;
mod ui;
mod vnc;

use gtk4::prelude::*;
use gtk4::Application;

const APP_ID: &str = "org.midnightbsd.bh";

fn main() {
    let app = Application::builder().application_id(APP_ID).build();

    app.connect_startup(|_| {
        ui::load_css();
    });

    app.connect_activate(|app| {
        ui::window::build_main_window(app);
    });

    app.run();
}
