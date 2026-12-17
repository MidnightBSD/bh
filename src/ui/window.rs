use crate::bhyve::{preview_bhyve_command, VmEvent, VmManager};
use crate::model::{OsType, VmConfig, VmState};
use crate::storage::{disk_usage_bytes, format_bytes, NewVmParams, VmStore};
use crate::ui::clone_dialog::show_clone_vm_dialog;
use crate::ui::create_dialog::{pick_iso_file, show_create_vm_dialog};
use crate::ui::display_window::{
    build_send_keys_button, open_popout_window, save_screenshot_dialog, PopoutCallbacks,
};
use crate::ui::settings_dialog::show_settings_dialog;
use crate::vnc::widget::keysyms;
use crate::vnc::{VncDisplayWidget, VncSession};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    AlertDialog, Align, Application, ApplicationWindow, Box as GtkBox, Button, CheckButton,
    Grid, HeaderBar, Label, ListBox, ListBoxRow, Orientation, Paned, ProgressBar, ScrolledWindow,
    SearchEntry, SelectionMode, Separator, Stack, StackSwitcher, TextBuffer, TextView,
    ToggleButton, Window, WrapMode,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

enum BgTaskEvent {
    CloneProgress { name: String, progress: f64 },
    CloneFinished(anyhow::Result<VmConfig>),
}

struct AppState {
    store: VmStore,
    manager: VmManager,
    vms: Vec<VmConfig>,
    selected_id: Option<String>,
    filter_text: String,
    vnc_sessions: HashMap<String, Arc<VncSession>>,
    popout_windows: HashMap<String, Window>,
    bg_tx: mpsc::Sender<BgTaskEvent>,
}

impl AppState {
    fn selected_vm(&self) -> Option<&VmConfig> {
        let id = self.selected_id.as_deref()?;
        self.vms.iter().find(|v| v.id == id)
    }

    fn find_vm(&self, id: &str) -> Option<&VmConfig> {
        self.vms.iter().find(|v| v.id == id)
    }

    fn find_vm_mut(&mut self, id: &str) -> Option<&mut VmConfig> {
        self.vms.iter_mut().find(|v| v.id == id)
    }

    fn ensure_vnc_session(&mut self, vm: &VmConfig) -> Arc<VncSession> {
        if let Some(sess) = self.vnc_sessions.get(&vm.id) {
            return Arc::clone(sess);
        }
        let sess = VncSession::connect(vm.vnc_endpoint());
        self.vnc_sessions.insert(vm.id.clone(), Arc::clone(&sess));
        sess
    }

    fn drop_vnc_session(&mut self, vm_id: &str) {
        if let Some(sess) = self.vnc_sessions.remove(vm_id) {
            sess.disconnect();
        }
        if let Some(win) = self.popout_windows.remove(vm_id) {
            win.close();
        }
    }
}

#[derive(Clone)]
struct UiHandles {
    window: ApplicationWindow,
    // Header toolbar buttons
    btn_clone: Button,
    btn_settings: Button,
    btn_delete: Button,
    btn_start: Button,
    btn_shutdown: Button,
    btn_force_off: Button,
    btn_reset: Button,
    btn_popout: Button,
    // Sidebar
    vm_list: ListBox,
    sidebar_empty: Label,
    // Right pane
    main_stack: Stack,
    // VM banner
    banner_badge: Label,
    banner_name: Label,
    banner_state: Label,
    // Display tab
    display_stack: Stack,
    off_badge: Label,
    off_title: Label,
    off_specs: Label,
    off_iso_lbl: Label,
    off_error_lbl: Label,
    vnc_widget: VncDisplayWidget,
    // Overview tab
    overview_container: GtkBox,
    // Console tab
    console_buffer: TextBuffer,
    console_view: TextView,
    // Status bar
    status_left: Label,
    status_progress: ProgressBar,
}

pub fn build_main_window(app: &Application) {
    let store = match VmStore::new_default() {
        Ok(s) => s,
        Err(err) => {
            eprintln!("Fatal: failed to initialize VM storage: {err:#}");
            return;
        }
    };

    let mut vms = store.load_all().unwrap_or_default();
    let (vm_event_tx, vm_event_rx) = mpsc::channel::<VmEvent>();
    let (bg_tx, bg_rx) = mpsc::channel::<BgTaskEvent>();
    let manager = VmManager::new(vm_event_tx);
    manager.reconcile_existing(&vms);

    let initial_selected = vms.first().map(|v| v.id.clone());

    let mut initial_vnc = HashMap::new();
    for vm in &mut vms {
        if manager.state(&vm.id).is_active() {
            let sess = VncSession::connect(vm.vnc_endpoint());
            initial_vnc.insert(vm.id.clone(), sess);
        }
    }

    let host_summary = manager.capabilities().summary_text();
    let storage_dir_str = store.root_dir().display().to_string();

    let state = Rc::new(RefCell::new(AppState {
        store,
        manager,
        vms,
        selected_id: initial_selected,
        filter_text: String::new(),
        vnc_sessions: initial_vnc,
        popout_windows: HashMap::new(),
        bg_tx,
    }));

    let window = ApplicationWindow::builder()
        .application(app)
        .title("BH — bhyve Virtual Machine Manager")
        .icon_name("org.midnightbsd.bh")
        .default_width(1260)
        .default_height(800)
        .build();

    // ---------------- HeaderBar ----------------
    let header = HeaderBar::new();

    let left_actions = GtkBox::new(Orientation::Horizontal, 6);
    let btn_new = Button::with_label("+ New VM");
    btn_new.add_css_class("suggested-action");
    btn_new.set_tooltip_text(Some(
        "Create a new Windows, Linux, BSD, OpenIndiana, or ArcaOS virtual machine",
    ));
    let btn_clone = Button::with_label("Copy");
    btn_clone.set_tooltip_text(Some("Clone selected virtual machine"));
    let btn_settings = Button::with_label("Settings");
    btn_settings.set_tooltip_text(Some("Edit hardware, ISO, and network settings"));
    let btn_delete = Button::with_label("Delete");
    btn_delete.add_css_class("destructive-action");
    btn_delete.set_tooltip_text(Some("Delete selected virtual machine"));

    left_actions.append(&btn_new);
    left_actions.append(&btn_clone);
    left_actions.append(&btn_settings);
    left_actions.append(&btn_delete);
    header.pack_start(&left_actions);

    let right_actions = GtkBox::new(Orientation::Horizontal, 6);
    let btn_start = Button::with_label("▶ Start");
    btn_start.add_css_class("suggested-action");
    let btn_shutdown = Button::with_label("Shutdown");
    btn_shutdown.set_tooltip_text(Some("Send graceful ACPI shutdown signal"));
    let btn_force_off = Button::with_label("Force Off");
    btn_force_off.add_css_class("destructive-action");
    let btn_reset = Button::with_label("Reset");
    let btn_popout = Button::with_label("Pop Out");
    btn_popout.set_tooltip_text(Some("Open VM screen in a separate window"));

    right_actions.append(&btn_start);
    right_actions.append(&btn_shutdown);
    right_actions.append(&btn_force_off);
    right_actions.append(&btn_reset);
    right_actions.append(&Separator::new(Orientation::Vertical));
    right_actions.append(&btn_popout);
    header.pack_end(&right_actions);

    window.set_titlebar(Some(&header));

    // ---------------- Main Split Layout ----------------
    let outer_vbox = GtkBox::new(Orientation::Vertical, 0);

    let paned = Paned::new(Orientation::Horizontal);
    paned.set_vexpand(true);
    paned.set_position(280);
    paned.set_shrink_start_child(false);
    paned.set_shrink_end_child(false);

    // Left Sidebar
    let sidebar = GtkBox::new(Orientation::Vertical, 6);
    sidebar.set_width_request(240);
    sidebar.add_css_class("sidebar-pane");

    let search_entry = SearchEntry::new();
    search_entry.set_placeholder_text(Some("Filter virtual machines..."));
    search_entry.set_margin_top(10);
    search_entry.set_margin_start(8);
    search_entry.set_margin_end(8);
    sidebar.append(&search_entry);

    let vm_list = ListBox::new();
    vm_list.set_selection_mode(SelectionMode::Single);
    vm_list.set_vexpand(true);

    let sidebar_empty = Label::new(Some(
        "No virtual machines yet.\nClick '+ New VM' to create one.",
    ));
    sidebar_empty.set_justify(gtk4::Justification::Center);
    sidebar_empty.set_margin_top(36);
    sidebar_empty.set_margin_start(12);
    sidebar_empty.set_margin_end(12);
    sidebar_empty.add_css_class("dim-key");

    let list_scroller = ScrolledWindow::new();
    list_scroller.set_vexpand(true);
    let list_wrapper = GtkBox::new(Orientation::Vertical, 0);
    list_wrapper.append(&vm_list);
    list_wrapper.append(&sidebar_empty);
    list_scroller.set_child(Some(&list_wrapper));
    sidebar.append(&list_scroller);

    paned.set_start_child(Some(&sidebar));

    // Right Main Pane Stack ("welcome" vs "vm")
    let main_stack = Stack::new();
    main_stack.set_hexpand(true);
    main_stack.set_vexpand(true);

    // 1. Welcome Page (Quick-create buttons for Windows, Linux, MidnightBSD, FreeBSD)
    let welcome_page = GtkBox::new(Orientation::Vertical, 18);
    welcome_page.set_valign(Align::Center);
    welcome_page.set_halign(Align::Center);
    welcome_page.set_margin_start(32);
    welcome_page.set_margin_end(32);

    let w_title = Label::new(Some("bhyve Virtual Machine Manager"));
    w_title.set_markup("<span size='xx-large' weight='bold'>bhyve Virtual Machine Manager</span>");
    let w_sub = Label::new(Some(
        "Create and run graphical virtual machines with native UEFI GOP display, sparse disks, and instant cloning.",
    ));
    w_sub.set_wrap(true);
    w_sub.add_css_class("dim-key");
    welcome_page.append(&w_title);
    welcome_page.append(&w_sub);

    let quick_grid = Grid::new();
    quick_grid.set_row_spacing(12);
    quick_grid.set_column_spacing(12);
    quick_grid.set_halign(Align::Center);

    let mut quick_create_buttons: Vec<(OsType, Button)> = Vec::new();
    for (idx, os) in OsType::ALL.iter().enumerate() {
        let card_btn = Button::new();
        card_btn.add_css_class("welcome-card");
        card_btn.set_width_request(240);
        let vbox = GtkBox::new(Orientation::Vertical, 6);
        let top_row = GtkBox::new(Orientation::Horizontal, 8);
        let badge = Label::new(Some(os.short_label()));
        badge.add_css_class("os-badge");
        badge.add_css_class(os.badge_class());
        let name = Label::new(Some(&format!("New {} VM", os.display_name())));
        name.add_css_class("vm-row-title");
        top_row.append(&badge);
        top_row.append(&name);

        let desc = Label::new(Some(os.description()));
        desc.set_wrap(true);
        desc.set_xalign(0.0);
        desc.add_css_class("vm-row-subtitle");

        vbox.append(&top_row);
        vbox.append(&desc);
        card_btn.set_child(Some(&vbox));

        let col = (idx % 3) as i32;
        let row = (idx / 3) as i32;
        quick_grid.attach(&card_btn, col, row, 1, 1);
        quick_create_buttons.push((*os, card_btn));
    }
    welcome_page.append(&quick_grid);
    let welcome_scroller = ScrolledWindow::new();
    welcome_scroller.set_vexpand(true);
    welcome_scroller.set_hexpand(true);
    welcome_scroller.set_child(Some(&welcome_page));
    main_stack.add_named(&welcome_scroller, Some("welcome"));

    // 2. Selected VM Workspace
    let vm_workspace = GtkBox::new(Orientation::Vertical, 0);

    // VM Banner with Tabs
    let banner = GtkBox::new(Orientation::Horizontal, 10);
    banner.add_css_class("vm-banner");

    let banner_badge = Label::new(Some("OS"));
    banner_badge.add_css_class("os-badge");
    let banner_name = Label::new(Some("VM Name"));
    banner_name.add_css_class("vm-row-title");
    let banner_state = Label::new(Some("Stopped"));
    banner_state.add_css_class("state-pill");
    banner_state.add_css_class("state-stopped");

    let tab_stack = Stack::new();
    tab_stack.set_hexpand(true);
    tab_stack.set_vexpand(true);
    let tab_switcher = StackSwitcher::new();
    tab_switcher.set_stack(Some(&tab_stack));
    tab_switcher.set_halign(Align::End);
    tab_switcher.set_hexpand(true);

    banner.append(&banner_badge);
    banner.append(&banner_name);
    banner.append(&banner_state);
    banner.append(&tab_switcher);
    vm_workspace.append(&banner);

    // --- Tab 1: Display (Embedded VirtualBox/VMware-style VM Window) ---
    let display_stack = Stack::new();
    display_stack.set_hexpand(true);
    display_stack.set_vexpand(true);

    // 1a. Powered-off Display Screen
    let off_screen = GtkBox::new(Orientation::Vertical, 0);
    off_screen.add_css_class("vm-powered-off");
    off_screen.set_hexpand(true);
    off_screen.set_vexpand(true);
    off_screen.set_valign(Align::Fill);
    off_screen.set_halign(Align::Fill);

    let off_center = GtkBox::new(Orientation::Vertical, 12);
    off_center.add_css_class("vm-powered-off-card");
    off_center.set_halign(Align::Center);
    off_center.set_valign(Align::Center);
    off_center.set_vexpand(true);
    off_center.set_width_request(440);

    let off_hdr = GtkBox::new(Orientation::Horizontal, 10);
    off_hdr.set_halign(Align::Center);
    let off_badge = Label::new(Some("OS"));
    off_badge.add_css_class("os-badge");
    let off_title = Label::new(Some("Virtual Machine"));
    off_title.set_markup("<span size='large' weight='bold'>Virtual Machine</span>");
    off_hdr.append(&off_badge);
    off_hdr.append(&off_title);

    let off_specs = Label::new(Some("2 vCPUs • 2 GiB RAM • 32 GiB Disk"));
    off_specs.set_halign(Align::Center);
    off_specs.add_css_class("dim-key");

    let off_iso_lbl = Label::new(Some("No install ISO attached"));
    off_iso_lbl.set_halign(Align::Center);
    off_iso_lbl.set_wrap(true);
    off_iso_lbl.add_css_class("dim-key");

    let off_error_lbl = Label::new(None);
    off_error_lbl.set_wrap(true);
    off_error_lbl.add_css_class("vm-error-banner");
    off_error_lbl.set_visible(false);

    let off_btn_row = GtkBox::new(Orientation::Horizontal, 10);
    off_btn_row.set_halign(Align::Center);
    off_btn_row.set_margin_top(6);
    let off_start_btn = Button::with_label("▶ Power On Virtual Machine");
    off_start_btn.add_css_class("suggested-action");
    let off_iso_btn = Button::with_label("Attach ISO...");
    off_btn_row.append(&off_start_btn);
    off_btn_row.append(&off_iso_btn);

    off_center.append(&off_hdr);
    off_center.append(&off_specs);
    off_center.append(&off_iso_lbl);
    off_center.append(&off_error_lbl);
    off_center.append(&off_btn_row);
    off_screen.append(&off_center);

    display_stack.add_named(&off_screen, Some("stopped"));

    // 1b. Live Active VM Screen
    let active_screen = GtkBox::new(Orientation::Vertical, 0);
    let vnc_widget = VncDisplayWidget::new();

    let vnc_toolbar = GtkBox::new(Orientation::Horizontal, 6);
    vnc_toolbar.add_css_class("vm-display-toolbar");

    let vnc_status_lbl = Label::new(Some("Connecting to VM display..."));
    vnc_status_lbl.set_halign(Align::Start);
    vnc_status_lbl.set_hexpand(true);

    let btn_cad = Button::with_label("Ctrl+Alt+Del");
    btn_cad.add_css_class("flat");
    let btn_keys = build_send_keys_button(&vnc_widget);
    let btn_scale = ToggleButton::with_label("Scale to Fit");
    btn_scale.set_active(true);
    let btn_refresh = Button::with_label("Refresh");
    btn_refresh.add_css_class("flat");
    let btn_shot = Button::with_label("Screenshot");
    btn_shot.add_css_class("flat");
    let btn_detach = Button::with_label("Pop Out");
    btn_detach.add_css_class("flat");
    let btn_fs = ToggleButton::with_label("Fullscreen");

    vnc_toolbar.append(&vnc_status_lbl);
    vnc_toolbar.append(&btn_cad);
    vnc_toolbar.append(&btn_keys);
    vnc_toolbar.append(&btn_scale);
    vnc_toolbar.append(&btn_refresh);
    vnc_toolbar.append(&btn_shot);
    vnc_toolbar.append(&btn_detach);
    vnc_toolbar.append(&btn_fs);

    let vnc_scroller = ScrolledWindow::new();
    vnc_scroller.set_hexpand(true);
    vnc_scroller.set_vexpand(true);
    vnc_scroller.set_child(Some(vnc_widget.widget()));

    active_screen.append(&vnc_toolbar);
    active_screen.append(&vnc_scroller);
    display_stack.add_named(&active_screen, Some("active"));

    tab_stack.add_titled(&display_stack, Some("display"), "Display");

    // --- Tab 2: Overview (Hardware Summary & Media) ---
    let overview_container = GtkBox::new(Orientation::Vertical, 14);
    overview_container.set_margin_top(16);
    overview_container.set_margin_bottom(16);
    overview_container.set_margin_start(18);
    overview_container.set_margin_end(18);
    let overview_scroller = ScrolledWindow::new();
    overview_scroller.set_vexpand(true);
    overview_scroller.set_child(Some(&overview_container));
    tab_stack.add_titled(&overview_scroller, Some("overview"), "Overview");

    // --- Tab 3: Console & Logs ---
    let console_box = GtkBox::new(Orientation::Vertical, 0);
    let console_bar = GtkBox::new(Orientation::Horizontal, 8);
    console_bar.set_margin_top(6);
    console_bar.set_margin_bottom(6);
    console_bar.set_margin_start(10);
    console_bar.set_margin_end(10);
    let console_title = Label::new(Some("Serial Console (COM1) & bhyve Hypervisor Logs"));
    console_title.set_halign(Align::Start);
    console_title.set_hexpand(true);
    console_title.add_css_class("dim-key");
    let btn_copy_logs = Button::with_label("Copy Logs");
    let btn_clear_logs = Button::with_label("Clear");
    console_bar.append(&console_title);
    console_bar.append(&btn_copy_logs);
    console_bar.append(&btn_clear_logs);

    let console_buffer = TextBuffer::new(None);
    let console_view = TextView::with_buffer(&console_buffer);
    console_view.set_editable(false);
    console_view.set_cursor_visible(false);
    console_view.set_wrap_mode(WrapMode::WordChar);
    console_view.add_css_class("console-view");
    let console_scroller = ScrolledWindow::new();
    console_scroller.set_vexpand(true);
    console_scroller.set_child(Some(&console_view));

    console_box.append(&console_bar);
    console_box.append(&console_scroller);
    tab_stack.add_titled(&console_box, Some("console"), "Console & Logs");

    vm_workspace.append(&tab_stack);
    main_stack.add_named(&vm_workspace, Some("vm"));

    paned.set_end_child(Some(&main_stack));
    outer_vbox.append(&paned);

    // ---------------- Bottom Status Bar ----------------
    let status_bar = GtkBox::new(Orientation::Horizontal, 12);
    status_bar.add_css_class("status-bar");
    let status_left = Label::new(Some("0 VMs"));
    status_left.set_halign(Align::Start);
    let status_progress = ProgressBar::new();
    status_progress.set_show_text(true);
    status_progress.set_width_request(240);
    status_progress.set_visible(false);
    let status_right = Label::new(Some(&host_summary));
    status_right.set_halign(Align::End);
    status_right.set_hexpand(true);
    status_right.set_tooltip_text(Some(&format!("VM Storage: {storage_dir_str}")));

    status_bar.append(&status_left);
    status_bar.append(&status_progress);
    status_bar.append(&status_right);
    outer_vbox.append(&status_bar);

    window.set_child(Some(&outer_vbox));

    let ui = UiHandles {
        window: window.clone(),
        btn_clone: btn_clone.clone(),
        btn_settings: btn_settings.clone(),
        btn_delete: btn_delete.clone(),
        btn_start: btn_start.clone(),
        btn_shutdown: btn_shutdown.clone(),
        btn_force_off: btn_force_off.clone(),
        btn_reset: btn_reset.clone(),
        btn_popout: btn_popout.clone(),
        vm_list: vm_list.clone(),
        sidebar_empty: sidebar_empty.clone(),
        main_stack: main_stack.clone(),
        banner_badge: banner_badge.clone(),
        banner_name: banner_name.clone(),
        banner_state: banner_state.clone(),
        display_stack: display_stack.clone(),
        off_badge: off_badge.clone(),
        off_title: off_title.clone(),
        off_specs: off_specs.clone(),
        off_iso_lbl: off_iso_lbl.clone(),
        off_error_lbl: off_error_lbl.clone(),
        vnc_widget: vnc_widget.clone(),
        overview_container: overview_container.clone(),
        console_buffer: console_buffer.clone(),
        console_view: console_view.clone(),
        status_left: status_left.clone(),
        status_progress: status_progress.clone(),
    };

    // Initial UI render
    rebuild_sidebar(&state, &ui);
    refresh_selected_view(&state, &ui);

    // ---------------- Wire Signals ----------------

    // Search filter
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        search_entry.connect_search_changed(move |entry| {
            st.borrow_mut().filter_text = entry.text().to_lowercase();
            rebuild_sidebar(&st, &ui_c);
        });
    }

    // Sidebar selection
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        vm_list.connect_row_selected(move |_lb, row_opt| {
            let new_id = row_opt.map(|r| r.widget_name().to_string());
            if st.borrow().selected_id != new_id {
                st.borrow_mut().selected_id = new_id;
                refresh_selected_view(&st, &ui_c);
            }
        });
    }

    // Helper closure to open New VM dialog for a chosen initial OS
    let trigger_create = {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        Rc::new(move |initial_os: OsType| {
            let bridges = st.borrow().manager.capabilities().bridges.clone();
            let st_cb = Rc::clone(&st);
            let ui_cb = ui_c.clone();
            show_create_vm_dialog(ui_c.window.upcast_ref(), initial_os, &bridges, move |params, start_now| {
                handle_create_vm(&st_cb, &ui_cb, params, start_now);
            });
        })
    };

    // Header "+ New VM" button
    {
        let tc = Rc::clone(&trigger_create);
        btn_new.connect_clicked(move |_| tc(OsType::MidnightBsd));
    }

    // Welcome quick-create cards (Windows, Linux, MidnightBSD, FreeBSD)
    for (os, card_btn) in quick_create_buttons {
        let tc = Rc::clone(&trigger_create);
        card_btn.connect_clicked(move |_| tc(os));
    }

    // Start VM (header button + powered-off card button)
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_start.connect_clicked(move |_| start_selected_vm(&st, &ui_c));
    }
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        off_start_btn.connect_clicked(move |_| start_selected_vm(&st, &ui_c));
    }

    // Quick Attach ISO on powered-off card
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        off_iso_btn.connect_clicked(move |_| {
            let st_cb = Rc::clone(&st);
            let ui_cb = ui_c.clone();
            pick_iso_file(ui_c.window.upcast_ref(), move |path| {
                set_selected_iso(&st_cb, &ui_cb, false, Some(path));
            });
        });
    }

    // Shutdown (ACPI)
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_shutdown.connect_clicked(move |_| {
            let vm_opt = st.borrow().selected_vm().cloned();
            if let Some(vm) = vm_opt {
                if let Err(err) = st.borrow().manager.shutdown_vm(&vm) {
                    show_error(&ui_c.window, "Shutdown Failed", &err.to_string());
                }
            }
        });
    }

    // Force Off
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_force_off.connect_clicked(move |_| {
            let vm_opt = st.borrow().selected_vm().cloned();
            if let Some(vm) = vm_opt {
                if let Err(err) = st.borrow().manager.force_stop_vm(&vm) {
                    show_error(&ui_c.window, "Force Power Off Failed", &err.to_string());
                }
                st.borrow_mut().drop_vnc_session(&vm.id);
                refresh_selected_view(&st, &ui_c);
            }
        });
    }

    // Hard Reset
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_reset.connect_clicked(move |_| {
            let vm_opt = st.borrow().selected_vm().cloned();
            if let Some(vm) = vm_opt {
                if let Err(err) = st.borrow().manager.reset_vm(&vm) {
                    show_error(&ui_c.window, "Reset Failed", &err.to_string());
                }
            }
        });
    }

    // Pop Out VM Display Window (header button + display toolbar button)
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_popout.connect_clicked(move |_| popout_selected_vm(&st, &ui_c));
    }
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_detach.connect_clicked(move |_| popout_selected_vm(&st, &ui_c));
    }

    // Settings button
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_settings.connect_clicked(move |_| {
            let (vm_opt, is_running) = {
                let s = st.borrow();
                let vm = s.selected_vm().cloned();
                let running = vm
                    .as_ref()
                    .map(|v| s.manager.state(&v.id).is_active())
                    .unwrap_or(false);
                (vm, running)
            };
            if let Some(vm) = vm_opt {
                let st_cb = Rc::clone(&st);
                let ui_cb = ui_c.clone();
                show_settings_dialog(ui_c.window.upcast_ref(), &vm, is_running, move |mut updated| {
                    {
                        let mut s = st_cb.borrow_mut();
                        let _ = s.store.ensure_uefi_vars(&mut updated);
                        if let Err(err) = s.store.save(&updated) {
                            drop(s);
                            show_error(&ui_cb.window, "Save Failed", &err.to_string());
                            return;
                        }
                        if let Some(slot) = s.find_vm_mut(&updated.id) {
                            *slot = updated;
                        }
                        s.vms.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    }
                    rebuild_sidebar(&st_cb, &ui_cb);
                    refresh_selected_view(&st_cb, &ui_cb);
                });
            }
        });
    }

    // Clone / Copy button
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_clone.connect_clicked(move |_| {
            let (vm_opt, is_running) = {
                let s = st.borrow();
                let vm = s.selected_vm().cloned();
                let running = vm
                    .as_ref()
                    .map(|v| s.manager.state(&v.id).is_active())
                    .unwrap_or(false);
                (vm, running)
            };
            let Some(vm) = vm_opt else {
                return;
            };
            if is_running {
                show_error(
                    &ui_c.window,
                    "Stop VM Before Copying",
                    "Please shut down the virtual machine before copying it so the disk image is in a clean, consistent state.",
                );
                return;
            }
            let st_cb = Rc::clone(&st);
            let ui_cb = ui_c.clone();
            let vm_for_clone = vm.clone();
            show_clone_vm_dialog(ui_c.window.upcast_ref(), &vm, move |new_name| {
                let (store_c, existing_c, bg_tx) = {
                    let s = st_cb.borrow();
                    (s.store.clone(), s.vms.clone(), s.bg_tx.clone())
                };
                let src = vm_for_clone.clone();
                ui_cb.status_progress.set_visible(true);
                ui_cb.status_progress.set_fraction(0.0);
                ui_cb
                    .status_progress
                    .set_text(Some(&format!("Cloning {}...", new_name)));

                thread::spawn(move || {
                    let name_for_prog = new_name.clone();
                    let tx_prog = bg_tx.clone();
                    let result = store_c.clone_vm(&src, &new_name, &existing_c, |p| {
                        let _ = tx_prog.send(BgTaskEvent::CloneProgress {
                            name: name_for_prog.clone(),
                            progress: p,
                        });
                    });
                    let _ = bg_tx.send(BgTaskEvent::CloneFinished(result));
                });
            });
        });
    }

    // Delete button
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        btn_delete.connect_clicked(move |_| show_delete_vm_dialog(&st, &ui_c));
    }

    // Display toolbar actions
    {
        let d = vnc_widget.clone();
        btn_cad.connect_clicked(move |_| {
            d.send_key_combo(vec![keysyms::CTRL_L, keysyms::ALT_L, keysyms::DELETE]);
        });
    }
    {
        let d = vnc_widget.clone();
        btn_scale.connect_toggled(move |b| d.set_scale_to_fit(b.is_active()));
    }
    {
        let d = vnc_widget.clone();
        btn_refresh.connect_clicked(move |_| d.force_refresh());
    }
    {
        let d = vnc_widget.clone();
        let w = window.clone();
        let st = Rc::clone(&state);
        btn_shot.connect_clicked(move |_| {
            let slug = st
                .borrow()
                .selected_vm()
                .map(|v| v.bhyve_name.clone())
                .unwrap_or_else(|| "vm".to_string());
            save_screenshot_dialog(w.upcast_ref(), &d, &slug);
        });
    }
    {
        let w = window.clone();
        btn_fs.connect_toggled(move |b| {
            if b.is_active() {
                w.fullscreen();
            } else {
                w.unfullscreen();
            }
        });
    }
    {
        let lbl = vnc_status_lbl.clone();
        vnc_widget.on_status_changed(move |status, w, h| {
            if w > 0 && h > 0 {
                lbl.set_text(&format!("{}  •  {w} × {h}", status.label()));
            } else {
                lbl.set_text(&status.label());
            }
        });
    }

    // Console toolbar actions
    {
        let st = Rc::clone(&state);
        let buf = console_buffer.clone();
        btn_clear_logs.connect_clicked(move |_| {
            if let Some(id) = st.borrow().selected_id.clone() {
                st.borrow().manager.clear_logs(&id);
                buf.set_text("");
            }
        });
    }
    {
        let buf = console_buffer.clone();
        let win_c = window.clone();
        btn_copy_logs.connect_clicked(move |_| {
            let text = buf.text(&buf.start_iter(), &buf.end_iter(), false);
            win_c.clipboard().set_text(&text);
        });
    }

    // ---------------- Background Event Polling (50ms) ----------------
    {
        let st = Rc::clone(&state);
        let ui_c = ui.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            let mut need_sidebar = false;
            let mut need_selected_refresh = false;

            while let Ok(ev) = vm_event_rx.try_recv() {
                match ev {
                    VmEvent::StateChanged { vm_id, state: new_state } => {
                        need_sidebar = true;
                        {
                            let mut s = st.borrow_mut();
                            match &new_state {
                                VmState::Starting | VmState::Running => {
                                    if let Some(vm) = s.find_vm(&vm_id).cloned() {
                                        s.ensure_vnc_session(&vm);
                                    }
                                }
                                VmState::Stopped | VmState::Error(_) => {
                                    s.drop_vnc_session(&vm_id);
                                }
                                VmState::Stopping => {}
                            }
                            if s.selected_id.as_deref() == Some(vm_id.as_str()) {
                                need_selected_refresh = true;
                            }
                        }
                    }
                    VmEvent::Rebooted { vm_id } => {
                        let s = st.borrow();
                        if let Some(sess) = s.vnc_sessions.get(&vm_id) {
                            sess.send_input(crate::vnc::VncInput::ForceRefresh);
                        }
                    }
                    VmEvent::LogLine { vm_id, line } => {
                        let is_sel = st.borrow().selected_id.as_deref() == Some(vm_id.as_str());
                        if is_sel {
                            append_console_line(&ui_c, &line);
                        }
                    }
                }
            }

            while let Ok(bg_ev) = bg_rx.try_recv() {
                match bg_ev {
                    BgTaskEvent::CloneProgress { name, progress } => {
                        ui_c.status_progress.set_visible(true);
                        ui_c.status_progress.set_fraction(progress);
                        ui_c.status_progress.set_text(Some(&format!(
                            "Cloning {name}: {:.0}%",
                            progress * 100.0
                        )));
                    }
                    BgTaskEvent::CloneFinished(res) => {
                        ui_c.status_progress.set_visible(false);
                        match res {
                            Ok(cloned_vm) => {
                                let new_id = cloned_vm.id.clone();
                                {
                                    let mut s = st.borrow_mut();
                                    s.vms.push(cloned_vm);
                                    s.vms.sort_by(|a, b| {
                                        a.name.to_lowercase().cmp(&b.name.to_lowercase())
                                    });
                                    s.selected_id = Some(new_id);
                                }
                                need_sidebar = true;
                                need_selected_refresh = true;
                            }
                            Err(err) => {
                                show_error(&ui_c.window, "Clone Failed", &format!("{err:#}"));
                            }
                        }
                    }
                }
            }

            if need_sidebar {
                rebuild_sidebar(&st, &ui_c);
            }
            if need_selected_refresh {
                refresh_selected_view(&st, &ui_c);
            }

            glib::ControlFlow::Continue
        });
    }

    window.present();
}

fn handle_create_vm(
    state: &Rc<RefCell<AppState>>,
    ui: &UiHandles,
    params: NewVmParams,
    start_now: bool,
) {
    let created = {
        let s = state.borrow();
        s.store.create_vm(params, &s.vms)
    };
    match created {
        Ok(vm) => {
            let new_id = vm.id.clone();
            {
                let mut s = state.borrow_mut();
                s.vms.push(vm);
                s.vms
                    .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                s.selected_id = Some(new_id);
            }
            rebuild_sidebar(state, ui);
            refresh_selected_view(state, ui);
            if start_now {
                start_selected_vm(state, ui);
            }
        }
        Err(err) => {
            show_error(&ui.window, "Failed to Create VM", &format!("{err:#}"));
        }
    }
}

fn start_selected_vm(state: &Rc<RefCell<AppState>>, ui: &UiHandles) {
    let vm_opt = state.borrow().selected_vm().cloned();
    let Some(mut vm) = vm_opt else {
        return;
    };
    {
        let mut s = state.borrow_mut();
        let _ = s.store.ensure_uefi_vars(&mut vm);
        if let Some(slot) = s.find_vm_mut(&vm.id) {
            *slot = vm.clone();
        }
        if let Err(err) = s.manager.start_vm(vm.clone()) {
            drop(s);
            show_error(&ui.window, "Unable to Start VM", &format!("{err:#}"));
            return;
        }
        let sess = s.ensure_vnc_session(&vm);
        ui.vnc_widget.attach_session(Some(sess));
    }
    rebuild_sidebar(state, ui);
    refresh_selected_view(state, ui);
    ui.vnc_widget.widget().grab_focus();
}

fn popout_selected_vm(state: &Rc<RefCell<AppState>>, _ui: &UiHandles) {
    let (vm, session) = {
        let mut s = state.borrow_mut();
        let Some(vm) = s.selected_vm().cloned() else {
            return;
        };
        if !s.manager.state(&vm.id).is_active() {
            return;
        }
        if let Some(existing_win) = s.popout_windows.get(&vm.id) {
            existing_win.present();
            return;
        }
        let sess = s.ensure_vnc_session(&vm);
        (vm, sess)
    };

    let vm_id = vm.id.clone();
    let st_shut = Rc::clone(state);
    let vm_shut = vm.clone();
    let st_force = Rc::clone(state);
    let vm_force = vm.clone();
    let st_reset = Rc::clone(state);
    let vm_reset = vm.clone();
    let st_close = Rc::clone(state);
    let id_close = vm_id.clone();

    let win = open_popout_window(
        &vm,
        session,
        PopoutCallbacks {
            on_shutdown: Box::new(move || {
                let _ = st_shut.borrow().manager.shutdown_vm(&vm_shut);
            }),
            on_force_stop: Box::new(move || {
                let _ = st_force.borrow().manager.force_stop_vm(&vm_force);
            }),
            on_reset: Box::new(move || {
                let _ = st_reset.borrow().manager.reset_vm(&vm_reset);
            }),
            on_closed: Box::new(move || {
                st_close.borrow_mut().popout_windows.remove(&id_close);
            }),
        },
    );

    state.borrow_mut().popout_windows.insert(vm_id, win);
}

fn show_delete_vm_dialog(state: &Rc<RefCell<AppState>>, ui: &UiHandles) {
    let vm_opt = state.borrow().selected_vm().cloned();
    let Some(vm) = vm_opt else {
        return;
    };

    let dlg = Window::builder()
        .title("Delete Virtual Machine")
        .transient_for(&ui.window)
        .modal(true)
        .default_width(420)
        .resizable(false)
        .build();

    let header = HeaderBar::new();
    let cancel = Button::with_label("Cancel");
    let confirm = Button::with_label("Delete VM");
    confirm.add_css_class("destructive-action");
    header.pack_start(&cancel);
    header.pack_end(&confirm);
    dlg.set_titlebar(Some(&header));

    let body = GtkBox::new(Orientation::Vertical, 12);
    body.set_margin_top(16);
    body.set_margin_bottom(16);
    body.set_margin_start(18);
    body.set_margin_end(18);

    let msg = Label::new(Some(&format!(
        "Are you sure you want to delete '{}' ({})?",
        vm.name,
        vm.os_type.display_name()
    )));
    msg.set_wrap(true);
    msg.set_halign(Align::Start);
    body.append(&msg);

    let chk_disk = CheckButton::with_label("Also delete virtual disk image and UEFI NVRAM files");
    chk_disk.set_active(true);
    body.append(&chk_disk);

    let path_lbl = Label::new(Some(&format!("Disk: {}", vm.disk_path.display())));
    path_lbl.set_wrap(true);
    path_lbl.set_halign(Align::Start);
    path_lbl.add_css_class("dim-key");
    body.append(&path_lbl);

    dlg.set_child(Some(&body));

    {
        let d = dlg.clone();
        cancel.connect_clicked(move |_| d.close());
    }
    {
        let d = dlg.clone();
        let st = Rc::clone(state);
        let ui_c = ui.clone();
        confirm.connect_clicked(move |_| {
            let delete_files = chk_disk.is_active();
            d.close();

            {
                let mut s = st.borrow_mut();
                if s.manager.state(&vm.id).is_active() {
                    let _ = s.manager.force_stop_vm(&vm);
                }
                s.drop_vnc_session(&vm.id);
                if let Err(err) = s.store.delete_vm(&vm, delete_files) {
                    drop(s);
                    show_error(&ui_c.window, "Delete Failed", &format!("{err:#}"));
                    return;
                }
                s.vms.retain(|v| v.id != vm.id);
                s.selected_id = s.vms.first().map(|v| v.id.clone());
            }

            rebuild_sidebar(&st, &ui_c);
            refresh_selected_view(&st, &ui_c);
        });
    }

    dlg.present();
}

fn set_selected_iso(
    state: &Rc<RefCell<AppState>>,
    ui: &UiHandles,
    secondary: bool,
    path: Option<PathBuf>,
) {
    {
        let mut s = state.borrow_mut();
        let Some(id) = s.selected_id.clone() else {
            return;
        };
        let Some(vm) = s.find_vm_mut(&id) else {
            return;
        };
        if secondary {
            vm.secondary_iso_path = path;
        } else {
            vm.iso_path = path;
        }
        let cloned = vm.clone();
        if let Err(err) = s.store.save(&cloned) {
            drop(s);
            show_error(&ui.window, "Failed to Update ISO", &err.to_string());
            return;
        }
    }
    refresh_selected_view(state, ui);
}

fn rebuild_sidebar(state: &Rc<RefCell<AppState>>, ui: &UiHandles) {
    while let Some(child) = ui.vm_list.first_child() {
        ui.vm_list.remove(&child);
    }

    let s = state.borrow();
    let total = s.vms.len();
    let running = s.manager.running_count();
    ui.status_left.set_text(&format!(
        "{total} {}  •  {running} running",
        if total == 1 { "VM" } else { "VMs" }
    ));

    let filter = s.filter_text.trim();
    let mut visible_count = 0usize;
    let mut row_to_select: Option<ListBoxRow> = None;

    for vm in &s.vms {
        if !filter.is_empty()
            && !vm.name.to_lowercase().contains(filter)
            && !vm.os_type.display_name().to_lowercase().contains(filter)
        {
            continue;
        }
        visible_count += 1;
        let vm_state = s.manager.state(&vm.id);

        let row = ListBoxRow::new();
        row.set_widget_name(&vm.id);

        let hbox = GtkBox::new(Orientation::Horizontal, 10);
        hbox.add_css_class("vm-row");

        let badge = Label::new(Some(vm.os_type.short_label()));
        badge.add_css_class("os-badge");
        badge.add_css_class(vm.os_type.badge_class());
        badge.set_valign(Align::Center);

        let text_col = GtkBox::new(Orientation::Vertical, 2);
        text_col.set_hexpand(true);
        let title = Label::new(Some(&vm.name));
        title.set_halign(Align::Start);
        title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title.add_css_class("vm-row-title");

        let sub = Label::new(Some(&format!(
            "{} vCPU • {} • {}",
            vm.cpus,
            vm.memory_display(),
            vm.os_type.display_name()
        )));
        sub.set_halign(Align::Start);
        sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        sub.add_css_class("vm-row-subtitle");

        text_col.append(&title);
        text_col.append(&sub);

        let pill = Label::new(Some(vm_state.label()));
        pill.add_css_class("state-pill");
        pill.add_css_class(vm_state.css_class());
        pill.set_valign(Align::Center);

        hbox.append(&badge);
        hbox.append(&text_col);
        hbox.append(&pill);
        row.set_child(Some(&hbox));
        ui.vm_list.append(&row);

        if s.selected_id.as_deref() == Some(vm.id.as_str()) {
            row_to_select = Some(row);
        }
    }

    ui.sidebar_empty.set_visible(visible_count == 0);
    if total > 0 && visible_count == 0 {
        ui.sidebar_empty.set_text("No VMs match your filter.");
    } else if total == 0 {
        ui.sidebar_empty
            .set_text("No virtual machines yet.\nClick '+ New VM' to create one.");
    }

    drop(s);

    if let Some(row) = row_to_select {
        ui.vm_list.select_row(Some(&row));
    }
}

fn refresh_selected_view(state: &Rc<RefCell<AppState>>, ui: &UiHandles) {
    let (vm_opt, vm_state, logs, vnc_session) = {
        let s = state.borrow();
        let vm = s.selected_vm().cloned();
        match vm {
            Some(v) => {
                let st = s.manager.state(&v.id);
                let l = s.manager.get_logs(&v.id);
                let sess = s.vnc_sessions.get(&v.id).cloned();
                (Some(v), st, l, sess)
            }
            None => (None, VmState::Stopped, Vec::new(), None),
        }
    };

    let Some(vm) = vm_opt else {
        ui.main_stack.set_visible_child_name("welcome");
        ui.btn_clone.set_sensitive(false);
        ui.btn_settings.set_sensitive(false);
        ui.btn_delete.set_sensitive(false);
        ui.btn_start.set_sensitive(false);
        ui.btn_shutdown.set_sensitive(false);
        ui.btn_force_off.set_sensitive(false);
        ui.btn_reset.set_sensitive(false);
        ui.btn_popout.set_sensitive(false);
        ui.vnc_widget.attach_session(None);
        return;
    };

    ui.main_stack.set_visible_child_name("vm");

    let active = vm_state.is_active();
    ui.btn_clone.set_sensitive(!active);
    ui.btn_settings.set_sensitive(true);
    ui.btn_delete.set_sensitive(true);
    ui.btn_start.set_sensitive(!active);
    ui.btn_shutdown.set_sensitive(active);
    ui.btn_force_off.set_sensitive(active);
    ui.btn_reset.set_sensitive(matches!(vm_state, VmState::Running));
    ui.btn_popout.set_sensitive(active);

    // Banner
    apply_os_badge(&ui.banner_badge, vm.os_type);
    ui.banner_name.set_text(&vm.name);
    apply_state_pill(&ui.banner_state, &vm_state);

    // Display stack
    if active {
        ui.display_stack.set_visible_child_name("active");
        let cur_same = match (ui.vnc_widget.current_session(), &vnc_session) {
            (Some(a), Some(b)) => Arc::ptr_eq(&a, b),
            (None, None) => true,
            _ => false,
        };
        if !cur_same {
            ui.vnc_widget.attach_session(vnc_session);
        }
    } else {
        ui.display_stack.set_visible_child_name("stopped");
        ui.vnc_widget.attach_session(None);

        apply_os_badge(&ui.off_badge, vm.os_type);
        ui.off_title.set_markup(&format!(
            "<span size='large' weight='bold'>{}</span>",
            glib::markup_escape_text(&vm.name)
        ));
        ui.off_specs.set_text(&format!(
            "{}  •  {} vCPU  •  {}  •  {} GiB ({})",
            vm.os_type.display_name(),
            vm.cpus,
            vm.memory_display(),
            vm.disk_size_gib,
            vm.disk_bus.bhyve_driver()
        ));
        if let Some(iso) = &vm.iso_path {
            let fname = iso
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| iso.display().to_string());
            ui.off_iso_lbl
                .set_text(&format!("Install ISO attached: {fname}"));
        } else {
            ui.off_iso_lbl
                .set_text("No install ISO attached (boots from virtual hard disk)");
        }

        if let VmState::Error(ref err_msg) = vm_state {
            ui.off_error_lbl
                .set_text(&format!("Last Error: {err_msg}\nCheck the Console & Logs tab for details."));
            ui.off_error_lbl.set_visible(true);
        } else {
            ui.off_error_lbl.set_visible(false);
        }
    }

    // Overview Tab
    rebuild_overview_tab(state, ui, &vm);

    // Console Logs
    let full_log = logs.join("\n");
    ui.console_buffer.set_text(&full_log);
    scroll_console_to_end(ui);
}

fn rebuild_overview_tab(state: &Rc<RefCell<AppState>>, ui: &UiHandles, vm: &VmConfig) {
    while let Some(child) = ui.overview_container.first_child() {
        ui.overview_container.remove(&child);
    }

    // Card 1: System & Compute
    let sys_card = make_card("System & Firmware");
    let sys_grid = make_kv_grid(&[
        ("Operating System", vm.os_type.display_name().to_string()),
        ("vCPUs", format!("{} (1 socket × {} cores)", vm.cpus, vm.cpus)),
        ("Memory", vm.memory_display()),
        ("Firmware", vm.firmware_mode.display_summary()),
        (
            "Hardware Clock",
            if vm.rtc_utc {
                "UTC (-u)".to_string()
            } else {
                "Local Time (Windows default)".to_string()
            },
        ),
        ("bhyve Name", vm.bhyve_name.clone()),
        ("UUID", vm.uuid.clone()),
    ]);
    sys_card.append(&sys_grid);
    ui.overview_container.append(&sys_card);

    // Card 2: Storage & Optical Media
    let storage_card = make_card("Storage & Optical Media");
    let disk_usage = if let Some((alloc, virt)) = disk_usage_bytes(&vm.disk_path) {
        format!("{} used / {} virtual", format_bytes(alloc), format_bytes(virt))
    } else {
        format!("{} GiB (not created)", vm.disk_size_gib)
    };
    let st_grid = make_kv_grid(&[
        ("Disk Controller", vm.disk_bus.display_name().to_string()),
        ("Disk Image", vm.disk_path.display().to_string()),
        ("Disk Usage", disk_usage),
    ]);
    storage_card.append(&st_grid);

    // Inline Primary ISO controls
    let iso1_row = build_inline_iso_row(
        state,
        ui,
        "Primary ISO",
        vm.iso_path.as_ref(),
        false,
    );
    let iso2_row = build_inline_iso_row(
        state,
        ui,
        "Secondary ISO",
        vm.secondary_iso_path.as_ref(),
        true,
    );
    storage_card.append(&iso1_row);
    storage_card.append(&iso2_row);
    ui.overview_container.append(&storage_card);

    // Card 3: Network & Display
    let net_card = make_card("Network, Display & Devices");
    let devices = [
        vm.enable_tablet.then_some("xHCI USB Tablet"),
        vm.enable_audio.then_some("Intel HDA Audio"),
        vm.enable_virtio_rnd.then_some("VirtIO RNG"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");

    let net_grid = make_kv_grid(&[
        ("Network Mode", vm.network_mode.display_summary()),
        ("NIC Adapter", vm.nic_model.display_name().to_string()),
        ("MAC Address", vm.mac_address.clone()),
        (
            "Display Resolution",
            format!(
                "{} × {}  ({})",
                vm.display_width,
                vm.display_height,
                vm.vga_mode.display_name()
            ),
        ),
        ("VNC Endpoint", format!("{}:{}", vm.vnc_bind, vm.vnc_port)),
        (
            "Peripherals",
            if devices.is_empty() {
                "None".to_string()
            } else {
                devices
            },
        ),
    ]);
    net_card.append(&net_grid);
    if vm.os_type == OsType::OpenIndiana {
        let oi_note = Label::new(Some(
            "OpenIndiana Guest Notes: Requires >= 4 GiB RAM. Uses fbuf vga=off for UEFI GOP; if Xorg/MATE needs a video driver override inside OpenIndiana, bind vgapci (update_drv -a -i '\"pcifb5d,40fb\"' vgapci) or configure the vmware/scfb Xorg driver.",
        ));
        oi_note.set_wrap(true);
        oi_note.set_xalign(0.0);
        oi_note.set_margin_top(6);
        oi_note.add_css_class("dim-key");
        net_card.append(&oi_note);
    } else if vm.os_type == OsType::ArcaOs {
        let arca_note = Label::new(Some(
            "ArcaOS Guest Notes: Requires ArcaOS 5.0.6+ to work with fbuf vga=off (disables legacy VGA register probing). Configured with AHCI SATA (OS2AHCI), Intel e1000, Intel HDA (UNIAUD), and local-time RTC.",
        ));
        arca_note.set_wrap(true);
        arca_note.set_xalign(0.0);
        arca_note.set_margin_top(6);
        arca_note.add_css_class("dim-key");
        net_card.append(&arca_note);
    }
    ui.overview_container.append(&net_card);

    // Card 4: bhyve Command Preview
    let cmd_card = make_card("Generated bhyve Command");
    let preview = preview_bhyve_command(vm);
    let cmd_lbl = Label::new(Some(&preview));
    cmd_lbl.set_selectable(true);
    cmd_lbl.set_wrap(true);
    cmd_lbl.set_wrap_mode(gtk4::pango::WrapMode::Char);
    cmd_lbl.set_xalign(0.0);
    cmd_lbl.add_css_class("mono-box");

    let copy_btn = Button::with_label("Copy Command");
    copy_btn.set_halign(Align::End);
    let win_c = ui.window.clone();
    let prev_c = preview.clone();
    copy_btn.connect_clicked(move |_| {
        win_c.clipboard().set_text(&prev_c);
    });

    cmd_card.append(&cmd_lbl);
    cmd_card.append(&copy_btn);
    ui.overview_container.append(&cmd_card);
}

fn build_inline_iso_row(
    state: &Rc<RefCell<AppState>>,
    ui: &UiHandles,
    title: &str,
    path: Option<&PathBuf>,
    secondary: bool,
) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.set_margin_top(6);

    let key = Label::new(Some(title));
    key.add_css_class("dim-key");
    key.set_width_chars(14);
    key.set_xalign(0.0);

    let val_text = path
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "Empty (no disc mounted)".to_string());
    let val = Label::new(Some(&val_text));
    val.set_hexpand(true);
    val.set_xalign(0.0);
    val.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);

    let btn_mount = Button::with_label("Mount ISO...");
    let btn_eject = Button::with_label("Eject");
    btn_eject.set_sensitive(path.is_some());

    {
        let st = Rc::clone(state);
        let ui_c = ui.clone();
        btn_mount.connect_clicked(move |_| {
            let st_cb = Rc::clone(&st);
            let ui_cb = ui_c.clone();
            pick_iso_file(ui_c.window.upcast_ref(), move |chosen| {
                set_selected_iso(&st_cb, &ui_cb, secondary, Some(chosen));
            });
        });
    }
    {
        let st = Rc::clone(state);
        let ui_c = ui.clone();
        btn_eject.connect_clicked(move |_| {
            set_selected_iso(&st, &ui_c, secondary, None);
        });
    }

    row.append(&key);
    row.append(&val);
    row.append(&btn_mount);
    row.append(&btn_eject);
    row
}

fn make_card(heading: &str) -> GtkBox {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.add_css_class("info-card");
    let title = Label::new(Some(heading));
    title.set_halign(Align::Start);
    title.add_css_class("card-heading");
    card.append(&title);
    card
}

fn make_kv_grid(rows: &[(&str, String)]) -> Grid {
    let grid = Grid::new();
    grid.set_row_spacing(6);
    grid.set_column_spacing(16);
    for (i, (k, v)) in rows.iter().enumerate() {
        let kl = Label::new(Some(k));
        kl.set_halign(Align::Start);
        kl.set_width_chars(16);
        kl.add_css_class("dim-key");

        let vl = Label::new(Some(v));
        vl.set_halign(Align::Start);
        vl.set_selectable(true);
        vl.set_wrap(true);
        vl.set_hexpand(true);

        grid.attach(&kl, 0, i as i32, 1, 1);
        grid.attach(&vl, 1, i as i32, 1, 1);
    }
    grid
}

fn apply_os_badge(lbl: &Label, os: OsType) {
    for o in OsType::ALL {
        lbl.remove_css_class(o.badge_class());
    }
    lbl.set_text(os.short_label());
    lbl.add_css_class(os.badge_class());
}

fn apply_state_pill(lbl: &Label, st: &VmState) {
    for cls in [
        "state-stopped",
        "state-starting",
        "state-running",
        "state-stopping",
        "state-error",
    ] {
        lbl.remove_css_class(cls);
    }
    lbl.set_text(st.label());
    lbl.add_css_class(st.css_class());
}

fn append_console_line(ui: &UiHandles, line: &str) {
    let mut end = ui.console_buffer.end_iter();
    if ui.console_buffer.char_count() > 0 {
        ui.console_buffer.insert(&mut end, "\n");
    }
    ui.console_buffer.insert(&mut end, line);
    scroll_console_to_end(ui);
}

fn scroll_console_to_end(ui: &UiHandles) {
    let mut end = ui.console_buffer.end_iter();
    ui.console_view
        .scroll_to_iter(&mut end, 0.0, false, 0.0, 1.0);
}

fn show_error(parent: &ApplicationWindow, title: &str, detail: &str) {
    let alert = AlertDialog::builder()
        .message(title)
        .detail(detail)
        .build();
    alert.show(Some(parent));
}
