use crate::model::VmConfig;
use crate::vnc::widget::keysyms;
use crate::vnc::{VncDisplayWidget, VncSession};
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, FileDialog, HeaderBar, Label, MenuButton, Orientation, Popover,
    ScrolledWindow, ToggleButton, Window,
};
use std::sync::Arc;

pub struct PopoutCallbacks {
    pub on_shutdown: Box<dyn Fn()>,
    pub on_force_stop: Box<dyn Fn()>,
    pub on_reset: Box<dyn Fn()>,
    pub on_closed: Box<dyn Fn()>,
}

/// Opens a detachable VirtualBox-style standalone window displaying the live VM screen.
pub fn open_popout_window(
    vm: &VmConfig,
    session: Arc<VncSession>,
    callbacks: PopoutCallbacks,
) -> Window {
    let win = Window::builder()
        .title(format!("{} — {} (bhyve)", vm.name, vm.os_type.display_name()))
        .icon_name("org.midnightbsd.bh")
        .default_width((vm.display_width as i32).clamp(800, 1366))
        .default_height((vm.display_height as i32 + 52).clamp(600, 860))
        .build();

    let header = HeaderBar::new();

    let power_box = GtkBox::new(Orientation::Horizontal, 4);
    let btn_acpi = Button::with_label("Shutdown");
    btn_acpi.set_tooltip_text(Some("Send ACPI power button shutdown"));
    let btn_force = Button::with_label("Force Off");
    btn_force.add_css_class("destructive-action");
    let btn_reset = Button::with_label("Reset");
    power_box.append(&btn_acpi);
    power_box.append(&btn_force);
    power_box.append(&btn_reset);
    header.pack_start(&power_box);

    let display = VncDisplayWidget::new();
    display.attach_session(Some(session));

    let right_box = GtkBox::new(Orientation::Horizontal, 4);
    let res_label = Label::new(Some("Connecting..."));
    res_label.add_css_class("dim-key");
    res_label.set_margin_end(6);

    let btn_cad = Button::with_label("Ctrl+Alt+Del");
    let keys_btn = build_send_keys_button(&display);
    let btn_scale = ToggleButton::with_label("Scale");
    btn_scale.set_active(true);
    let btn_shot = Button::with_label("Screenshot");
    let btn_fs = ToggleButton::with_label("Fullscreen");

    right_box.append(&res_label);
    right_box.append(&btn_cad);
    right_box.append(&keys_btn);
    right_box.append(&btn_scale);
    right_box.append(&btn_shot);
    right_box.append(&btn_fs);
    header.pack_end(&right_box);

    win.set_titlebar(Some(&header));

    let scroller = ScrolledWindow::new();
    scroller.set_hexpand(true);
    scroller.set_vexpand(true);
    scroller.set_child(Some(display.widget()));
    win.set_child(Some(&scroller));

    {
        let res_c = res_label.clone();
        display.on_status_changed(move |status, w, h| {
            if w > 0 && h > 0 {
                res_c.set_text(&format!("{} ({w}×{h})", status.label()));
            } else {
                res_c.set_text(&status.label());
            }
        });
    }

    {
        let d = display.clone();
        btn_cad.connect_clicked(move |_| {
            d.send_key_combo(vec![keysyms::CTRL_L, keysyms::ALT_L, keysyms::DELETE]);
        });
    }
    {
        let d = display.clone();
        btn_scale.connect_toggled(move |b| d.set_scale_to_fit(b.is_active()));
    }
    {
        let w_c = win.clone();
        btn_fs.connect_toggled(move |b| {
            if b.is_active() {
                w_c.fullscreen();
            } else {
                w_c.unfullscreen();
            }
        });
    }
    {
        let d = display.clone();
        let w_c = win.clone();
        let vm_name = vm.bhyve_name.clone();
        btn_shot.connect_clicked(move |_| {
            save_screenshot_dialog(&w_c, &d, &vm_name);
        });
    }

    btn_acpi.connect_clicked(move |_| (callbacks.on_shutdown)());
    btn_force.connect_clicked(move |_| (callbacks.on_force_stop)());
    btn_reset.connect_clicked(move |_| (callbacks.on_reset)());

    win.connect_close_request(move |_| {
        (callbacks.on_closed)();
        gtk4::glib::Propagation::Proceed
    });

    win.present();
    display.widget().grab_focus();
    win
}

pub fn build_send_keys_button(display: &VncDisplayWidget) -> MenuButton {
    let menu_btn = MenuButton::builder().label("Keys").build();
    let popover = Popover::new();
    let vbox = GtkBox::new(Orientation::Vertical, 4);
    vbox.set_margin_top(6);
    vbox.set_margin_bottom(6);
    vbox.set_margin_start(6);
    vbox.set_margin_end(6);

    let combos: [(&str, Vec<u32>); 6] = [
        ("Ctrl + Alt + Del", vec![keysyms::CTRL_L, keysyms::ALT_L, keysyms::DELETE]),
        ("Ctrl + Alt + F1", vec![keysyms::CTRL_L, keysyms::ALT_L, keysyms::F1]),
        ("Ctrl + Alt + F2", vec![keysyms::CTRL_L, keysyms::ALT_L, keysyms::F2]),
        ("Ctrl + Alt + F3", vec![keysyms::CTRL_L, keysyms::ALT_L, keysyms::F3]),
        ("Alt + F4", vec![keysyms::ALT_L, keysyms::F4]),
        ("Super / Windows Key", vec![keysyms::SUPER_L]),
    ];

    for (label, keys) in combos {
        let btn = Button::with_label(label);
        btn.add_css_class("flat");
        let d = display.clone();
        let pop = popover.clone();
        btn.connect_clicked(move |_| {
            d.send_key_combo(keys.clone());
            pop.popdown();
        });
        vbox.append(&btn);
    }

    popover.set_child(Some(&vbox));
    menu_btn.set_popover(Some(&popover));
    menu_btn
}

pub fn save_screenshot_dialog(parent: &Window, display: &VncDisplayWidget, vm_slug: &str) {
    let dialog = FileDialog::builder()
        .title("Save VM Screenshot")
        .initial_name(format!("{vm_slug}-screenshot.png"))
        .modal(true)
        .build();

    let d = display.clone();
    let p = parent.clone();
    dialog.save(Some(parent), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                if let Err(err) = d.save_screenshot(&path) {
                    let alert = gtk4::AlertDialog::builder()
                        .message("Screenshot Failed")
                        .detail(format!("{err}"))
                        .build();
                    alert.show(Some(&p));
                }
            }
        }
    });
}
