use crate::model::{
    DiskBus, FirmwareMode, NetworkMode, NicModel, OsType, VgaMode, STANDARD_RESOLUTIONS,
};
use crate::profiles::OsProfile;
use crate::storage::NewVmParams;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::{
    Adjustment, Align, Box as GtkBox, Button, CheckButton, DropDown, Entry, FileDialog, FileFilter,
    Grid, HeaderBar, Label, Orientation, ScrolledWindow, SpinButton, StringList, ToggleButton,
    Window,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

pub fn show_create_vm_dialog<F>(
    parent: &Window,
    initial_os: OsType,
    host_bridges: &[String],
    on_create: F,
) where
    F: Fn(NewVmParams, bool) + 'static,
{
    let dialog = Window::builder()
        .title("New Virtual Machine")
        .transient_for(parent)
        .modal(true)
        .default_width(680)
        .default_height(660)
        .build();

    let header = HeaderBar::new();
    let cancel_btn = Button::with_label("Cancel");
    let create_btn = Button::with_label("Create VM");
    create_btn.add_css_class("suggested-action");
    header.pack_start(&cancel_btn);
    header.pack_end(&create_btn);
    dialog.set_titlebar(Some(&header));

    let root = GtkBox::new(Orientation::Vertical, 12);
    root.set_margin_top(14);
    root.set_margin_bottom(14);
    root.set_margin_start(16);
    root.set_margin_end(16);

    // 1. OS selector row
    let os_heading = Label::new(Some("Operating System"));
    os_heading.set_halign(Align::Start);
    os_heading.add_css_class("card-heading");
    root.append(&os_heading);

    let os_grid = Grid::new();
    os_grid.set_row_spacing(8);
    os_grid.set_column_spacing(8);
    os_grid.set_column_homogeneous(true);

    let selected_os = Rc::new(Cell::new(initial_os));
    let mut os_buttons: Vec<(OsType, ToggleButton)> = Vec::new();
    let mut first_btn: Option<ToggleButton> = None;

    for (idx, os) in OsType::ALL.iter().copied().enumerate() {
        let btn = ToggleButton::new();
        btn.add_css_class("os-choice-btn");
        let inner = GtkBox::new(Orientation::Vertical, 4);
        inner.set_halign(Align::Center);
        let badge = Label::new(Some(os.short_label()));
        badge.add_css_class("os-badge");
        badge.add_css_class(os.badge_class());
        let title = Label::new(Some(os.display_name()));
        title.add_css_class("vm-row-title");
        inner.append(&badge);
        inner.append(&title);
        btn.set_child(Some(&inner));

        if let Some(ref group_leader) = first_btn {
            btn.set_group(Some(group_leader));
        } else {
            first_btn = Some(btn.clone());
        }
        if os == initial_os {
            btn.set_active(true);
        }
        let col = (idx % 4) as i32;
        let row = (idx / 4) as i32;
        os_grid.attach(&btn, col, row, 1, 1);
        os_buttons.push((os, btn));
    }
    root.append(&os_grid);

    let initial_profile = OsProfile::for_os(initial_os);

    let hint_label = Label::new(Some(initial_profile.install_hint));
    hint_label.set_halign(Align::Start);
    hint_label.set_wrap(true);
    hint_label.add_css_class("dim-key");
    root.append(&hint_label);

    // 2. Configuration Grid
    let grid = Grid::new();
    grid.set_row_spacing(10);
    grid.set_column_spacing(12);

    let mut row = 0;

    // VM Name
    grid.attach(&field_label("VM Name"), 0, row, 1, 1);
    let name_entry = Entry::new();
    name_entry.set_hexpand(true);
    name_entry.set_text(initial_profile.default_name);
    grid.attach(&name_entry, 1, row, 2, 1);
    row += 1;

    // Install ISO
    grid.attach(&field_label("Install ISO"), 0, row, 1, 1);
    let iso_entry = Entry::new();
    iso_entry.set_hexpand(true);
    iso_entry.set_placeholder_text(Some("Optional: path to installer .iso image"));
    let iso_btns = GtkBox::new(Orientation::Horizontal, 4);
    let iso_browse = Button::with_label("Browse...");
    let iso_clear = Button::with_label("Clear");
    iso_btns.append(&iso_browse);
    iso_btns.append(&iso_clear);
    grid.attach(&iso_entry, 1, row, 1, 1);
    grid.attach(&iso_btns, 2, row, 1, 1);
    row += 1;

    // Secondary ISO (VirtIO drivers / extra disc)
    grid.attach(&field_label("Secondary ISO"), 0, row, 1, 1);
    let iso2_entry = Entry::new();
    iso2_entry.set_hexpand(true);
    iso2_entry.set_placeholder_text(Some("Optional: e.g. virtio-win.iso for Windows"));
    let iso2_btns = GtkBox::new(Orientation::Horizontal, 4);
    let iso2_browse = Button::with_label("Browse...");
    let iso2_clear = Button::with_label("Clear");
    iso2_btns.append(&iso2_browse);
    iso2_btns.append(&iso2_clear);
    grid.attach(&iso2_entry, 1, row, 1, 1);
    grid.attach(&iso2_btns, 2, row, 1, 1);
    row += 1;

    // vCPUs
    grid.attach(&field_label("vCPUs"), 0, row, 1, 1);
    let cpu_spin = SpinButton::new(
        Some(&Adjustment::new(
            initial_profile.cpus as f64,
            1.0,
            64.0,
            1.0,
            2.0,
            0.0,
        )),
        1.0,
        0,
    );
    grid.attach(&cpu_spin, 1, row, 2, 1);
    row += 1;

    // Memory MiB + quick preset buttons
    grid.attach(&field_label("Memory (MiB)"), 0, row, 1, 1);
    let mem_box = GtkBox::new(Orientation::Horizontal, 6);
    let mem_spin = SpinButton::new(
        Some(&Adjustment::new(
            initial_profile.memory_mib as f64,
            initial_profile.min_memory_mib as f64,
            131072.0,
            256.0,
            1024.0,
            0.0,
        )),
        256.0,
        0,
    );
    mem_spin.set_hexpand(true);
    mem_box.append(&mem_spin);
    for (label, mib) in [("2G", 2048.0_f64), ("4G", 4096.0), ("8G", 8192.0), ("16G", 16384.0)] {
        let pbtn = Button::with_label(label);
        let spin_c = mem_spin.clone();
        pbtn.connect_clicked(move |_| {
            let min_v = spin_c.adjustment().lower();
            spin_c.set_value(mib.max(min_v));
        });
        mem_box.append(&pbtn);
    }
    grid.attach(&mem_box, 1, row, 2, 1);
    row += 1;

    // Disk Size & Controller
    grid.attach(&field_label("Disk Size (GiB)"), 0, row, 1, 1);
    let disk_box = GtkBox::new(Orientation::Horizontal, 8);
    let disk_spin = SpinButton::new(
        Some(&Adjustment::new(
            initial_profile.disk_size_gib as f64,
            2.0,
            4096.0,
            4.0,
            16.0,
            0.0,
        )),
        4.0,
        0,
    );
    let disk_bus_dropdown = DropDown::new(
        Some(StringList::new(&[
            DiskBus::VirtioBlk.display_name(),
            DiskBus::AhciHd.display_name(),
            DiskBus::Nvme.display_name(),
        ])),
        None::<gtk4::Expression>,
    );
    disk_bus_dropdown.set_selected(initial_profile.disk_bus.to_index());
    disk_bus_dropdown.set_hexpand(true);
    disk_box.append(&disk_spin);
    disk_box.append(&disk_bus_dropdown);
    grid.attach(&disk_box, 1, row, 2, 1);
    row += 1;

    // Network Mode & Interface
    grid.attach(&field_label("Network"), 0, row, 1, 1);
    let net_box = GtkBox::new(Orientation::Horizontal, 8);
    let net_mode_dd = DropDown::new(
        Some(StringList::new(&[
            "Disconnected (None)",
            "Auto TAP Interface",
            "Bridged TAP",
            "Static TAP",
            "vmnet",
        ])),
        None::<gtk4::Expression>,
    );
    net_mode_dd.set_selected(initial_profile.network_mode.mode_index());
    let net_param_entry = Entry::new();
    net_param_entry.set_hexpand(true);
    net_param_entry.set_placeholder_text(Some(
        host_bridges
            .first()
            .map(|s| s.as_str())
            .unwrap_or("bridge0 / tap0 / vmnet0"),
    ));
    if let Some(first_bridge) = host_bridges.first() {
        net_param_entry.set_text(first_bridge);
    }
    net_param_entry.set_sensitive(false);
    net_box.append(&net_mode_dd);
    net_box.append(&net_param_entry);
    grid.attach(&net_box, 1, row, 2, 1);
    row += 1;

    // NIC Model
    grid.attach(&field_label("NIC Model"), 0, row, 1, 1);
    let nic_dd = DropDown::new(
        Some(StringList::new(&[
            NicModel::VirtioNet.display_name(),
            NicModel::E1000.display_name(),
        ])),
        None::<gtk4::Expression>,
    );
    nic_dd.set_selected(initial_profile.nic_model.to_index());
    grid.attach(&nic_dd, 1, row, 2, 1);
    row += 1;

    // Display Resolution & VGA Mode
    grid.attach(&field_label("Display & VGA"), 0, row, 1, 1);
    let disp_box = GtkBox::new(Orientation::Horizontal, 8);
    let res_labels: Vec<String> = STANDARD_RESOLUTIONS
        .iter()
        .map(|(w, h)| format!("{w} × {h}"))
        .collect();
    let res_refs: Vec<&str> = res_labels.iter().map(|s| s.as_str()).collect();
    let res_dd = DropDown::new(Some(StringList::new(&res_refs)), None::<gtk4::Expression>);
    res_dd.set_selected(resolution_index(
        initial_profile.display_width,
        initial_profile.display_height,
    ));
    let vga_dd = DropDown::new(
        Some(StringList::new(&[
            VgaMode::Io.display_name(),
            VgaMode::Off.display_name(),
            VgaMode::On.display_name(),
        ])),
        None::<gtk4::Expression>,
    );
    vga_dd.set_selected(initial_profile.vga_mode.to_index());
    vga_dd.set_hexpand(true);
    disp_box.append(&res_dd);
    disp_box.append(&vga_dd);
    grid.attach(&disp_box, 1, row, 2, 1);
    row += 1;

    // Firmware
    grid.attach(&field_label("UEFI Firmware"), 0, row, 1, 1);
    let fw_dd = DropDown::new(
        Some(StringList::new(&[
            "UEFI (CODE + per-VM VARS — persistent boot)",
            "UEFI (Single BHYVE_UEFI.fd)",
        ])),
        None::<gtk4::Expression>,
    );
    fw_dd.set_selected(0);
    grid.attach(&fw_dd, 1, row, 2, 1);
    row += 1;

    // Feature checkboxes
    grid.attach(&field_label("Devices & Clock"), 0, row, 1, 1);
    let flags_grid = Grid::new();
    flags_grid.set_row_spacing(6);
    flags_grid.set_column_spacing(16);

    let chk_utc = CheckButton::with_label("Hardware RTC in UTC");
    chk_utc.set_active(initial_profile.rtc_utc);
    let chk_tablet = CheckButton::with_label("USB Tablet (seamless mouse)");
    chk_tablet.set_active(initial_profile.enable_tablet);
    let chk_audio = CheckButton::with_label("Intel HDA Audio");
    chk_audio.set_active(initial_profile.enable_audio);
    let chk_rnd = CheckButton::with_label("VirtIO RNG Entropy");
    chk_rnd.set_active(initial_profile.enable_virtio_rnd);
    let chk_vnc_wait = CheckButton::with_label("Wait for VNC before boot");
    chk_vnc_wait.set_active(false);

    flags_grid.attach(&chk_utc, 0, 0, 1, 1);
    flags_grid.attach(&chk_tablet, 1, 0, 1, 1);
    flags_grid.attach(&chk_audio, 0, 1, 1, 1);
    flags_grid.attach(&chk_rnd, 1, 1, 1, 1);
    flags_grid.attach(&chk_vnc_wait, 0, 2, 2, 1);
    grid.attach(&flags_grid, 1, row, 2, 1);
    row += 1;

    // Notes
    grid.attach(&field_label("Notes"), 0, row, 1, 1);
    let notes_entry = Entry::new();
    notes_entry.set_hexpand(true);
    notes_entry.set_placeholder_text(Some("Optional description or notes"));
    grid.attach(&notes_entry, 1, row, 2, 1);

    root.append(&grid);

    let chk_start_now = CheckButton::with_label("Start virtual machine immediately after creating");
    chk_start_now.set_margin_top(6);
    root.append(&chk_start_now);

    let scroller = ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_child(Some(&root));
    dialog.set_child(Some(&scroller));

    // Toggle net_param_entry sensitivity based on network mode
    {
        let net_param_c = net_param_entry.clone();
        net_mode_dd.connect_selected_notify(move |dd| {
            let idx = dd.selected();
            net_param_c.set_sensitive(idx >= 2);
            match idx {
                2 => net_param_c.set_placeholder_text(Some("Bridge name (e.g. bridge0)")),
                3 => net_param_c.set_placeholder_text(Some("TAP interface (e.g. tap0)")),
                4 => net_param_c.set_placeholder_text(Some("vmnet interface (e.g. vmnet0)")),
                _ => {}
            }
        });
    }

    // Wire OS selector buttons to update OS profile defaults
    for (os, btn) in os_buttons {
        let sel_os = Rc::clone(&selected_os);
        let name_c = name_entry.clone();
        let cpu_c = cpu_spin.clone();
        let mem_c = mem_spin.clone();
        let disk_c = disk_spin.clone();
        let bus_c = disk_bus_dropdown.clone();
        let nic_c = nic_dd.clone();
        let res_c = res_dd.clone();
        let vga_c = vga_dd.clone();
        let utc_c = chk_utc.clone();
        let audio_c = chk_audio.clone();
        let tablet_c = chk_tablet.clone();
        let rnd_c = chk_rnd.clone();
        let hint_c = hint_label.clone();

        btn.connect_toggled(move |b| {
            if !b.is_active() {
                return;
            }
            sel_os.set(os);
            let prof = OsProfile::for_os(os);
            // Update VM name only if it's still one of the default OS names or empty
            let cur_name = name_c.text().to_string();
            let is_default_name = cur_name.trim().is_empty()
                || OsType::ALL
                    .iter()
                    .any(|o| OsProfile::for_os(*o).default_name == cur_name);
            if is_default_name {
                name_c.set_text(prof.default_name);
            }
            cpu_c.set_value(prof.cpus as f64);
            mem_c.adjustment().set_lower(prof.min_memory_mib as f64);
            mem_c.set_value(prof.memory_mib as f64);
            disk_c.set_value(prof.disk_size_gib as f64);
            bus_c.set_selected(prof.disk_bus.to_index());
            nic_c.set_selected(prof.nic_model.to_index());
            res_c.set_selected(resolution_index(prof.display_width, prof.display_height));
            vga_c.set_selected(prof.vga_mode.to_index());
            utc_c.set_active(prof.rtc_utc);
            audio_c.set_active(prof.enable_audio);
            tablet_c.set_active(prof.enable_tablet);
            rnd_c.set_active(prof.enable_virtio_rnd);
            hint_c.set_text(prof.install_hint);
        });
    }

    // ISO browse buttons
    wire_iso_picker(&dialog, &iso_browse, &iso_clear, &iso_entry);
    wire_iso_picker(&dialog, &iso2_browse, &iso2_clear, &iso2_entry);

    // Cancel & Create
    {
        let dlg = dialog.clone();
        cancel_btn.connect_clicked(move |_| dlg.close());
    }
    {
        let dlg = dialog.clone();
        create_btn.connect_clicked(move |_| {
            let name = name_entry.text().trim().to_string();
            if name.is_empty() {
                name_entry.grab_focus();
                return;
            }

            let net_param = net_param_entry.text().trim().to_string();
            let network_mode = match net_mode_dd.selected() {
                0 => NetworkMode::None,
                1 => NetworkMode::TapAuto,
                2 => NetworkMode::BridgedTap {
                    bridge: if net_param.is_empty() {
                        "bridge0".to_string()
                    } else {
                        net_param
                    },
                },
                3 => NetworkMode::TapStatic {
                    interface: if net_param.is_empty() {
                        "tap0".to_string()
                    } else {
                        net_param
                    },
                },
                _ => NetworkMode::Vmnet {
                    interface: if net_param.is_empty() {
                        "vmnet0".to_string()
                    } else {
                        net_param
                    },
                },
            };

            let (display_width, display_height) = STANDARD_RESOLUTIONS
                .get(res_dd.selected() as usize)
                .copied()
                .unwrap_or((1024, 768));

            let firmware_mode = if fw_dd.selected() == 0 {
                FirmwareMode::UefiVars
            } else {
                FirmwareMode::UefiSingle
            };

            let iso_path = entry_to_opt_path(&iso_entry);
            let secondary_iso_path = entry_to_opt_path(&iso2_entry);

            let params = NewVmParams {
                name,
                os_type: selected_os.get(),
                cpus: cpu_spin.value() as u16,
                memory_mib: mem_spin.value() as u32,
                disk_size_gib: disk_spin.value() as u64,
                disk_bus: DiskBus::from_index(disk_bus_dropdown.selected()),
                iso_path,
                secondary_iso_path,
                network_mode,
                nic_model: NicModel::from_index(nic_dd.selected()),
                display_width,
                display_height,
                vga_mode: VgaMode::from_index(vga_dd.selected()),
                firmware_mode,
                rtc_utc: chk_utc.is_active(),
                enable_audio: chk_audio.is_active(),
                enable_tablet: chk_tablet.is_active(),
                enable_virtio_rnd: chk_rnd.is_active(),
                vnc_wait: chk_vnc_wait.is_active(),
                notes: notes_entry.text().trim().to_string(),
            };

            let start_now = chk_start_now.is_active();
            dlg.close();
            on_create(params, start_now);
        });
    }

    dialog.present();
}

pub fn field_label(text: &str) -> Label {
    let lbl = Label::new(Some(text));
    lbl.set_halign(Align::End);
    lbl.add_css_class("dim-key");
    lbl
}

pub fn entry_to_opt_path(entry: &Entry) -> Option<PathBuf> {
    let t = entry.text().trim().to_string();
    if t.is_empty() {
        None
    } else {
        Some(PathBuf::from(t))
    }
}

pub fn resolution_index(w: u16, h: u16) -> u32 {
    STANDARD_RESOLUTIONS
        .iter()
        .position(|&(rw, rh)| rw == w && rh == h)
        .unwrap_or(1) as u32
}

pub fn wire_iso_picker(parent: &Window, browse: &Button, clear: &Button, entry: &Entry) {
    let parent_c = parent.clone();
    let entry_c = entry.clone();
    browse.connect_clicked(move |_| {
        pick_iso_file(&parent_c, {
            let entry_inner = entry_c.clone();
            move |path| {
                entry_inner.set_text(&path.display().to_string());
            }
        });
    });

    let entry_clear = entry.clone();
    clear.connect_clicked(move |_| {
        entry_clear.set_text("");
    });
}

pub fn pick_iso_file<F: Fn(PathBuf) + 'static>(parent: &Window, on_selected: F) {
    let dialog = FileDialog::builder()
        .title("Select ISO / Disk Image")
        .modal(true)
        .build();

    let filters = gio::ListStore::new::<FileFilter>();
    let iso_filter = FileFilter::new();
    iso_filter.set_name(Some("ISO & Disk Images (*.iso, *.img)"));
    iso_filter.add_pattern("*.iso");
    iso_filter.add_pattern("*.ISO");
    iso_filter.add_pattern("*.img");
    filters.append(&iso_filter);

    let all_filter = FileFilter::new();
    all_filter.set_name(Some("All Files"));
    all_filter.add_pattern("*");
    filters.append(&all_filter);

    dialog.set_filters(Some(&filters));

    dialog.open(Some(parent), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res {
            if let Some(path) = file.path() {
                on_selected(path);
            }
        }
    });
}
