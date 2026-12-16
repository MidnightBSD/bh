use crate::model::{
    generate_mac_address, DiskBus, FirmwareMode, NetworkMode, NicModel, OsType, VgaMode, VmConfig,
    STANDARD_RESOLUTIONS,
};
use crate::profiles::OsProfile;
use crate::ui::create_dialog::{entry_to_opt_path, field_label, resolution_index, wire_iso_picker};
use gtk4::prelude::*;
use gtk4::{
    Adjustment, Align, Box as GtkBox, Button, CheckButton, DropDown, Entry, Grid, HeaderBar, Label,
    Orientation, ScrolledWindow, SpinButton, StringList, Window,
};

pub fn show_settings_dialog<F>(
    parent: &Window,
    vm: &VmConfig,
    is_running: bool,
    on_save: F,
) where
    F: Fn(VmConfig) + 'static,
{
    let dialog = Window::builder()
        .title(format!("Settings — {}", vm.name))
        .transient_for(parent)
        .modal(true)
        .default_width(640)
        .default_height(640)
        .build();

    let header = HeaderBar::new();
    let cancel_btn = Button::with_label("Cancel");
    let save_btn = Button::with_label("Save Changes");
    save_btn.add_css_class("suggested-action");
    header.pack_start(&cancel_btn);
    header.pack_end(&save_btn);
    dialog.set_titlebar(Some(&header));

    let root = GtkBox::new(Orientation::Vertical, 12);
    root.set_margin_top(14);
    root.set_margin_bottom(14);
    root.set_margin_start(16);
    root.set_margin_end(16);

    if is_running {
        let banner = Label::new(Some(
            "This VM is currently running. Saved hardware changes will apply the next time the VM is started.",
        ));
        banner.set_wrap(true);
        banner.set_halign(Align::Start);
        banner.add_css_class("vm-error-banner");
        root.append(&banner);
    }

    let grid = Grid::new();
    grid.set_row_spacing(10);
    grid.set_column_spacing(12);
    let mut row = 0;

    // Name
    grid.attach(&field_label("VM Name"), 0, row, 1, 1);
    let name_entry = Entry::new();
    name_entry.set_hexpand(true);
    name_entry.set_text(&vm.name);
    grid.attach(&name_entry, 1, row, 2, 1);
    row += 1;

    // OS Type
    grid.attach(&field_label("Operating System"), 0, row, 1, 1);
    let os_names: Vec<&str> = OsType::ALL.iter().map(|o| o.display_name()).collect();
    let os_dd = DropDown::new(Some(StringList::new(&os_names)), None::<gtk4::Expression>);
    os_dd.set_selected(vm.os_type.to_index());
    grid.attach(&os_dd, 1, row, 2, 1);
    row += 1;

    // Primary ISO
    grid.attach(&field_label("Install ISO"), 0, row, 1, 1);
    let iso_entry = Entry::new();
    iso_entry.set_hexpand(true);
    if let Some(p) = &vm.iso_path {
        iso_entry.set_text(&p.display().to_string());
    }
    let iso_btns = GtkBox::new(Orientation::Horizontal, 4);
    let iso_browse = Button::with_label("Browse...");
    let iso_clear = Button::with_label("Eject");
    iso_btns.append(&iso_browse);
    iso_btns.append(&iso_clear);
    grid.attach(&iso_entry, 1, row, 1, 1);
    grid.attach(&iso_btns, 2, row, 1, 1);
    row += 1;

    // Secondary ISO
    grid.attach(&field_label("Secondary ISO"), 0, row, 1, 1);
    let iso2_entry = Entry::new();
    iso2_entry.set_hexpand(true);
    if let Some(p) = &vm.secondary_iso_path {
        iso2_entry.set_text(&p.display().to_string());
    }
    let iso2_btns = GtkBox::new(Orientation::Horizontal, 4);
    let iso2_browse = Button::with_label("Browse...");
    let iso2_clear = Button::with_label("Eject");
    iso2_btns.append(&iso2_browse);
    iso2_btns.append(&iso2_clear);
    grid.attach(&iso2_entry, 1, row, 1, 1);
    grid.attach(&iso2_btns, 2, row, 1, 1);
    row += 1;

    // CPUs
    grid.attach(&field_label("vCPUs"), 0, row, 1, 1);
    let cpu_spin = SpinButton::new(
        Some(&Adjustment::new(vm.cpus as f64, 1.0, 64.0, 1.0, 2.0, 0.0)),
        1.0,
        0,
    );
    grid.attach(&cpu_spin, 1, row, 2, 1);
    row += 1;

    // Memory
    grid.attach(&field_label("Memory (MiB)"), 0, row, 1, 1);
    let min_mem = OsProfile::for_os(vm.os_type).min_memory_mib;
    let mem_spin = SpinButton::new(
        Some(&Adjustment::new(
            (vm.memory_mib.max(min_mem)) as f64,
            min_mem as f64,
            131072.0,
            256.0,
            1024.0,
            0.0,
        )),
        256.0,
        0,
    );
    grid.attach(&mem_spin, 1, row, 2, 1);
    row += 1;

    // Disk Bus
    grid.attach(&field_label("Disk Controller"), 0, row, 1, 1);
    let bus_dd = DropDown::new(
        Some(StringList::new(&[
            DiskBus::VirtioBlk.display_name(),
            DiskBus::AhciHd.display_name(),
            DiskBus::Nvme.display_name(),
        ])),
        None::<gtk4::Expression>,
    );
    bus_dd.set_selected(vm.disk_bus.to_index());
    grid.attach(&bus_dd, 1, row, 2, 1);
    row += 1;

    // Network Mode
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
    net_mode_dd.set_selected(vm.network_mode.mode_index());
    let net_param_entry = Entry::new();
    net_param_entry.set_hexpand(true);
    match &vm.network_mode {
        NetworkMode::BridgedTap { bridge } => {
            net_param_entry.set_text(bridge);
            net_param_entry.set_sensitive(true);
        }
        NetworkMode::TapStatic { interface } | NetworkMode::Vmnet { interface } => {
            net_param_entry.set_text(interface);
            net_param_entry.set_sensitive(true);
        }
        _ => {
            net_param_entry.set_sensitive(false);
        }
    }
    net_box.append(&net_mode_dd);
    net_box.append(&net_param_entry);
    grid.attach(&net_box, 1, row, 2, 1);
    row += 1;

    // NIC Model & MAC
    grid.attach(&field_label("NIC & MAC"), 0, row, 1, 1);
    let nic_box = GtkBox::new(Orientation::Horizontal, 6);
    let nic_dd = DropDown::new(
        Some(StringList::new(&[
            NicModel::VirtioNet.display_name(),
            NicModel::E1000.display_name(),
        ])),
        None::<gtk4::Expression>,
    );
    nic_dd.set_selected(vm.nic_model.to_index());
    let mac_entry = Entry::new();
    mac_entry.set_text(&vm.mac_address);
    mac_entry.set_width_chars(18);
    let regen_mac = Button::with_label("Random");
    {
        let mac_c = mac_entry.clone();
        regen_mac.connect_clicked(move |_| mac_c.set_text(&generate_mac_address()));
    }
    nic_box.append(&nic_dd);
    nic_box.append(&mac_entry);
    nic_box.append(&regen_mac);
    grid.attach(&nic_box, 1, row, 2, 1);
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
    res_dd.set_selected(resolution_index(vm.display_width, vm.display_height));
    let vga_dd = DropDown::new(
        Some(StringList::new(&[
            VgaMode::Io.display_name(),
            VgaMode::Off.display_name(),
            VgaMode::On.display_name(),
        ])),
        None::<gtk4::Expression>,
    );
    vga_dd.set_selected(vm.vga_mode.to_index());
    vga_dd.set_hexpand(true);
    disp_box.append(&res_dd);
    disp_box.append(&vga_dd);
    grid.attach(&disp_box, 1, row, 2, 1);
    row += 1;

    // VNC Bind & Port
    grid.attach(&field_label("VNC Endpoint"), 0, row, 1, 1);
    let vnc_box = GtkBox::new(Orientation::Horizontal, 8);
    let vnc_bind_entry = Entry::new();
    vnc_bind_entry.set_text(&vm.vnc_bind);
    vnc_bind_entry.set_hexpand(true);
    let vnc_port_spin = SpinButton::new(
        Some(&Adjustment::new(
            vm.vnc_port as f64,
            5900.0,
            65535.0,
            1.0,
            10.0,
            0.0,
        )),
        1.0,
        0,
    );
    vnc_box.append(&vnc_bind_entry);
    vnc_box.append(&vnc_port_spin);
    grid.attach(&vnc_box, 1, row, 2, 1);
    row += 1;

    // Firmware
    grid.attach(&field_label("UEFI Firmware"), 0, row, 1, 1);
    let fw_dd = DropDown::new(
        Some(StringList::new(&[
            "UEFI (CODE + per-VM VARS)",
            "UEFI (Single BHYVE_UEFI.fd)",
        ])),
        None::<gtk4::Expression>,
    );
    fw_dd.set_selected(match vm.firmware_mode {
        FirmwareMode::UefiVars => 0,
        _ => 1,
    });
    grid.attach(&fw_dd, 1, row, 2, 1);
    row += 1;

    // Flags
    grid.attach(&field_label("Devices & Clock"), 0, row, 1, 1);
    let flags_grid = Grid::new();
    flags_grid.set_row_spacing(6);
    flags_grid.set_column_spacing(16);
    let chk_utc = CheckButton::with_label("Hardware RTC in UTC");
    chk_utc.set_active(vm.rtc_utc);
    let chk_tablet = CheckButton::with_label("USB Tablet (seamless mouse)");
    chk_tablet.set_active(vm.enable_tablet);
    let chk_audio = CheckButton::with_label("Intel HDA Audio");
    chk_audio.set_active(vm.enable_audio);
    let chk_rnd = CheckButton::with_label("VirtIO RNG Entropy");
    chk_rnd.set_active(vm.enable_virtio_rnd);
    let chk_vnc_wait = CheckButton::with_label("Wait for VNC before boot");
    chk_vnc_wait.set_active(vm.vnc_wait);

    flags_grid.attach(&chk_utc, 0, 0, 1, 1);
    flags_grid.attach(&chk_tablet, 1, 0, 1, 1);
    flags_grid.attach(&chk_audio, 0, 1, 1, 1);
    flags_grid.attach(&chk_rnd, 1, 1, 1, 1);
    flags_grid.attach(&chk_vnc_wait, 0, 2, 2, 1);
    grid.attach(&flags_grid, 1, row, 2, 1);
    row += 1;

    // Extra bhyve args
    grid.attach(&field_label("Extra bhyve Args"), 0, row, 1, 1);
    let extra_entry = Entry::new();
    extra_entry.set_hexpand(true);
    extra_entry.set_text(&vm.extra_args);
    extra_entry.set_placeholder_text(Some("Optional advanced flags, e.g. -S"));
    grid.attach(&extra_entry, 1, row, 2, 1);
    row += 1;

    // Notes
    grid.attach(&field_label("Notes"), 0, row, 1, 1);
    let notes_entry = Entry::new();
    notes_entry.set_hexpand(true);
    notes_entry.set_text(&vm.notes);
    grid.attach(&notes_entry, 1, row, 2, 1);

    root.append(&grid);

    let scroller = ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_child(Some(&root));
    dialog.set_child(Some(&scroller));

    {
        let mem_c = mem_spin.clone();
        os_dd.connect_selected_notify(move |dd| {
            let prof = OsProfile::for_os(OsType::from_index(dd.selected()));
            mem_c.adjustment().set_lower(prof.min_memory_mib as f64);
            if (mem_c.value() as u32) < prof.min_memory_mib {
                mem_c.set_value(prof.min_memory_mib as f64);
            }
        });
    }

    {
        let net_param_c = net_param_entry.clone();
        net_mode_dd.connect_selected_notify(move |dd| {
            net_param_c.set_sensitive(dd.selected() >= 2);
        });
    }

    wire_iso_picker(&dialog, &iso_browse, &iso_clear, &iso_entry);
    wire_iso_picker(&dialog, &iso2_browse, &iso2_clear, &iso2_entry);

    {
        let dlg = dialog.clone();
        cancel_btn.connect_clicked(move |_| dlg.close());
    }

    let original = vm.clone();
    {
        let dlg = dialog.clone();
        save_btn.connect_clicked(move |_| {
            let name = name_entry.text().trim().to_string();
            if name.is_empty() {
                name_entry.grab_focus();
                return;
            }
            let mut updated = original.clone();
            updated.name = name;
            updated.os_type = OsType::from_index(os_dd.selected());
            updated.iso_path = entry_to_opt_path(&iso_entry);
            updated.secondary_iso_path = entry_to_opt_path(&iso2_entry);
            updated.cpus = cpu_spin.value() as u16;
            updated.memory_mib = mem_spin.value() as u32;
            updated.disk_bus = DiskBus::from_index(bus_dd.selected());

            let net_param = net_param_entry.text().trim().to_string();
            updated.network_mode = match net_mode_dd.selected() {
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

            updated.nic_model = NicModel::from_index(nic_dd.selected());
            let mac = mac_entry.text().trim().to_string();
            if !mac.is_empty() {
                updated.mac_address = mac;
            }
            let (dw, dh) = STANDARD_RESOLUTIONS
                .get(res_dd.selected() as usize)
                .copied()
                .unwrap_or((1024, 768));
            updated.display_width = dw;
            updated.display_height = dh;
            updated.vga_mode = VgaMode::from_index(vga_dd.selected());

            let bind = vnc_bind_entry.text().trim().to_string();
            updated.vnc_bind = if bind.is_empty() {
                "127.0.0.1".to_string()
            } else {
                bind
            };
            updated.vnc_port = vnc_port_spin.value() as u16;
            updated.firmware_mode = if fw_dd.selected() == 0 {
                FirmwareMode::UefiVars
            } else {
                FirmwareMode::UefiSingle
            };
            updated.rtc_utc = chk_utc.is_active();
            updated.enable_tablet = chk_tablet.is_active();
            updated.enable_audio = chk_audio.is_active();
            updated.enable_virtio_rnd = chk_rnd.is_active();
            updated.vnc_wait = chk_vnc_wait.is_active();
            updated.extra_args = extra_entry.text().trim().to_string();
            updated.notes = notes_entry.text().trim().to_string();

            dlg.close();
            on_save(updated);
        });
    }

    dialog.present();
}
