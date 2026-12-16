use crate::model::VmConfig;
use crate::storage::{disk_usage_bytes, format_bytes};
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Entry, HeaderBar, Label, Orientation, Window};

pub fn show_clone_vm_dialog<F>(parent: &Window, source: &VmConfig, on_confirm: F)
where
    F: Fn(String) + 'static,
{
    let dialog = Window::builder()
        .title(format!("Clone VM — {}", source.name))
        .transient_for(parent)
        .modal(true)
        .default_width(440)
        .resizable(false)
        .build();

    let header = HeaderBar::new();
    let cancel_btn = Button::with_label("Cancel");
    let clone_btn = Button::with_label("Clone VM");
    clone_btn.add_css_class("suggested-action");
    header.pack_start(&cancel_btn);
    header.pack_end(&clone_btn);
    dialog.set_titlebar(Some(&header));

    let body = GtkBox::new(Orientation::Vertical, 12);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    body.set_margin_start(18);
    body.set_margin_end(18);

    let disk_info = if let Some((alloc, virt)) = disk_usage_bytes(&source.disk_path) {
        format!(
            "Source disk: {} used / {} virtual",
            format_bytes(alloc),
            format_bytes(virt)
        )
    } else {
        format!("Source disk: {} GiB", source.disk_size_gib)
    };

    let intro = Label::new(Some(&format!(
        "Create an independent copy of '{}' ({}).\nThe clone receives a new UUID, MAC address, VNC port, and sparse copy of its virtual disk and UEFI NVRAM.",
        source.name,
        source.os_type.display_name()
    )));
    intro.set_wrap(true);
    intro.set_halign(Align::Start);
    body.append(&intro);

    let disk_lbl = Label::new(Some(&disk_info));
    disk_lbl.set_halign(Align::Start);
    disk_lbl.add_css_class("dim-key");
    body.append(&disk_lbl);

    let name_lbl = Label::new(Some("New VM Name"));
    name_lbl.set_halign(Align::Start);
    name_lbl.add_css_class("card-heading");
    body.append(&name_lbl);

    let name_entry = Entry::new();
    name_entry.set_text(&format!("{} Copy", source.name));
    name_entry.set_activates_default(true);
    body.append(&name_entry);

    dialog.set_child(Some(&body));

    {
        let dlg = dialog.clone();
        cancel_btn.connect_clicked(move |_| dlg.close());
    }

    let submit = {
        let dlg = dialog.clone();
        let entry = name_entry.clone();
        move || {
            let name = entry.text().trim().to_string();
            if name.is_empty() {
                entry.grab_focus();
                return;
            }
            dlg.close();
            on_confirm(name);
        }
    };

    let submit_rc = std::rc::Rc::new(submit);
    {
        let s = std::rc::Rc::clone(&submit_rc);
        clone_btn.connect_clicked(move |_| s());
    }
    {
        let s = std::rc::Rc::clone(&submit_rc);
        name_entry.connect_activate(move |_| s());
    }

    dialog.present();
    name_entry.grab_focus();
}
