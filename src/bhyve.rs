use crate::model::{FirmwareMode, NetworkMode, VgaMode, VmConfig, VmState};
use crate::storage::{DEFAULT_UEFI_CODE, DEFAULT_UEFI_SINGLE};
use anyhow::{anyhow, Context, Result};
use chrono::Local;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

const MAX_LOG_LINES: usize = 500;

#[derive(Debug, Clone)]
pub struct HostCapabilities {
    pub is_root: bool,
    pub has_bhyve: bool,
    pub has_bhyvectl: bool,
    pub vmm_loaded: bool,
    pub has_uefi_code_vars: bool,
    pub has_uefi_single: bool,
    pub privilege_helper: Option<String>,
    pub bridges: Vec<String>,
}

impl HostCapabilities {
    pub fn detect() -> Self {
        let is_root = unsafe { libc::geteuid() == 0 };
        let has_bhyve = Path::new("/usr/sbin/bhyve").exists() || which_exists("bhyve");
        let has_bhyvectl = Path::new("/usr/sbin/bhyvectl").exists() || which_exists("bhyvectl");
        let vmm_loaded = Path::new("/dev/vmm").exists()
            || Command::new("kldstat")
                .args(["-q", "-m", "vmm"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        let has_uefi_code_vars = Path::new(DEFAULT_UEFI_CODE).exists();
        let has_uefi_single = Path::new(DEFAULT_UEFI_SINGLE).exists();

        let privilege_helper = if is_root {
            None
        } else if Path::new("/usr/bin/doas").exists() {
            Some("/usr/bin/doas".to_string())
        } else if Path::new("/usr/local/bin/sudo").exists() {
            Some("/usr/local/bin/sudo".to_string())
        } else {
            None
        };

        let bridges = detect_host_bridges();

        Self {
            is_root,
            has_bhyve,
            has_bhyvectl,
            vmm_loaded,
            has_uefi_code_vars,
            has_uefi_single,
            privilege_helper,
            bridges,
        }
    }

    pub fn summary_text(&self) -> String {
        let mut parts = Vec::new();
        if self.has_bhyve && self.has_bhyvectl {
            parts.push("bhyve: ready");
        } else if !self.has_bhyve {
            parts.push("bhyve: NOT FOUND");
        } else {
            parts.push("bhyvectl: NOT FOUND");
        }
        if self.vmm_loaded {
            parts.push("vmm: loaded");
        } else {
            parts.push("vmm: not loaded (kldload vmm)");
        }
        if self.has_uefi_code_vars || self.has_uefi_single {
            parts.push("UEFI: ready");
        } else {
            parts.push("UEFI: missing");
        }
        if !self.is_root {
            parts.push("non-root");
        }
        parts.join("  •  ")
    }
}

fn which_exists(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn detect_host_bridges() -> Vec<String> {
    let Ok(out) = Command::new("/sbin/ifconfig").arg("-l").output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .filter(|iface| iface.starts_with("bridge"))
        .map(|s| s.to_string())
        .collect()
}

pub fn build_command(program: &str, args: &[String], use_priv: Option<&str>) -> Command {
    if let Some(helper) = use_priv {
        let mut cmd = Command::new(helper);
        if helper.ends_with("sudo") {
            cmd.arg("-n");
        }
        cmd.arg(program);
        cmd.args(args);
        cmd
    } else {
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd
    }
}

/// Build the complete bhyve argument list for a VM configuration.
/// `resolved_net_iface` is the actual TAP/vmnet interface name (e.g. `tap0`).
pub fn build_bhyve_args(vm: &VmConfig, resolved_net_iface: Option<&str>) -> Result<Vec<String>> {
    let mut args = Vec::new();

    // Core CPU, ACPI, and platform flags
    args.push("-A".to_string());
    args.push("-H".to_string());
    args.push("-P".to_string());
    args.push("-w".to_string());
    if vm.rtc_utc {
        args.push("-u".to_string());
    }

    // Use 1 socket x N cores topology so Windows desktop editions see all vCPUs
    let cpus = vm.cpus.max(1);
    args.push("-c".to_string());
    args.push(format!("sockets=1,cores={cpus},threads=1"));

    args.push("-m".to_string());
    args.push(format!("{}M", vm.memory_mib.max(256)));

    if !vm.uuid.is_empty() {
        args.push("-U".to_string());
        args.push(vm.uuid.clone());
    }

    // Slot 0: Host bridge
    args.push("-s".to_string());
    args.push("0,hostbridge".to_string());

    // Slot 3: Primary optical drive (ISO)
    if let Some(iso) = &vm.iso_path {
        if !iso.as_os_str().is_empty() {
            args.push("-s".to_string());
            args.push(format!("3,ahci-cd,{}", iso.display()));
        }
    }

    // Slot 4: Primary hard disk
    args.push("-s".to_string());
    args.push(format!(
        "4,{},{}",
        vm.disk_bus.bhyve_driver(),
        vm.disk_path.display()
    ));

    // Slot 5: Secondary optical drive (e.g. virtio-win.iso for Windows)
    if let Some(iso2) = &vm.secondary_iso_path {
        if !iso2.as_os_str().is_empty() {
            args.push("-s".to_string());
            args.push(format!("5,ahci-cd,{}", iso2.display()));
        }
    }

    // Slot 6: Network adapter
    if let Some(iface) = resolved_net_iface {
        args.push("-s".to_string());
        args.push(format!(
            "6,{},{},mac={}",
            vm.nic_model.bhyve_driver(),
            iface,
            vm.mac_address
        ));
    }

    // Slot 7: Audio (Intel HDA)
    if vm.enable_audio {
        args.push("-s".to_string());
        if Path::new("/dev/dsp").exists() {
            args.push("7,hda,play=/dev/dsp,rec=/dev/dsp".to_string());
        } else {
            args.push("7,hda".to_string());
        }
    }

    // Slot 8: VirtIO random number generator
    if vm.enable_virtio_rnd {
        args.push("-s".to_string());
        args.push("8,virtio-rnd".to_string());
    }

    // Slot 29: UEFI GOP Framebuffer + built-in RFB (VNC) server
    let bind = if vm.vnc_bind.trim().is_empty() {
        "127.0.0.1"
    } else {
        vm.vnc_bind.trim()
    };
    let mut fbuf = format!(
        "29,fbuf,tcp={}:{},w={},h={}",
        bind,
        vm.vnc_port,
        vm.display_width.clamp(640, 1920),
        vm.display_height.clamp(480, 1200)
    );
    if vm.vga_mode != VgaMode::Io {
        fbuf.push_str(&format!(",vga={}", vm.vga_mode.bhyve_value()));
    }
    if vm.vnc_wait {
        fbuf.push_str(",wait");
    }
    args.push("-s".to_string());
    args.push(fbuf);

    // Slot 30: USB xHCI tablet for seamless absolute mouse cursor
    if vm.enable_tablet {
        args.push("-s".to_string());
        args.push("30,xhci,tablet".to_string());
    }

    // Slot 31: LPC bridge (must be on slot 31 for Windows compatibility)
    args.push("-s".to_string());
    args.push("31,lpc".to_string());

    // Serial console COM1 -> stdio (captured into the app Console & Logs view)
    args.push("-l".to_string());
    args.push("com1,stdio".to_string());

    // Boot ROM (UEFI)
    let bootrom = resolve_bootrom_arg(vm)?;
    args.push("-l".to_string());
    args.push(bootrom);

    // Optional power-user extra arguments
    if !vm.extra_args.trim().is_empty() {
        for token in split_extra_args(&vm.extra_args) {
            args.push(token);
        }
    }

    // VM name must be last
    args.push(vm.bhyve_name.clone());

    Ok(args)
}

fn resolve_bootrom_arg(vm: &VmConfig) -> Result<String> {
    match &vm.firmware_mode {
        FirmwareMode::UefiVars => {
            if Path::new(DEFAULT_UEFI_CODE).exists() {
                if let Some(vars) = &vm.uefi_vars_path {
                    if vars.exists() {
                        return Ok(format!(
                            "bootrom,{},{}",
                            DEFAULT_UEFI_CODE,
                            vars.display()
                        ));
                    }
                }
            }
            if Path::new(DEFAULT_UEFI_SINGLE).exists() {
                Ok(format!("bootrom,{DEFAULT_UEFI_SINGLE}"))
            } else {
                Err(anyhow!(
                    "UEFI firmware not found in /usr/local/share/uefi-firmware/ (install edk2-bhyve or bhyve-firmware)"
                ))
            }
        }
        FirmwareMode::UefiSingle => {
            if Path::new(DEFAULT_UEFI_SINGLE).exists() {
                Ok(format!("bootrom,{DEFAULT_UEFI_SINGLE}"))
            } else if Path::new(DEFAULT_UEFI_CODE).exists() {
                Ok(format!("bootrom,{DEFAULT_UEFI_CODE}"))
            } else {
                Err(anyhow!(
                    "UEFI firmware not found at {DEFAULT_UEFI_SINGLE}"
                ))
            }
        }
        FirmwareMode::Custom { path } => {
            if path.exists() {
                Ok(format!("bootrom,{}", path.display()))
            } else {
                Err(anyhow!("Custom firmware not found at {}", path.display()))
            }
        }
    }
}

/// Format a human-readable preview of the bhyve command line.
pub fn preview_bhyve_command(vm: &VmConfig) -> String {
    let placeholder_iface = match &vm.network_mode {
        NetworkMode::None => None,
        NetworkMode::TapAuto => Some("tap<auto>"),
        NetworkMode::BridgedTap { .. } => Some("tap<auto>"),
        NetworkMode::TapStatic { interface } => Some(interface.as_str()),
        NetworkMode::Vmnet { interface } => Some(interface.as_str()),
    };
    match build_bhyve_args(vm, placeholder_iface) {
        Ok(args) => {
            let escaped: Vec<String> = args
                .into_iter()
                .map(|a| {
                    if a.contains(' ') {
                        format!("\"{a}\"")
                    } else {
                        a
                    }
                })
                .collect();
            format!("/usr/sbin/bhyve {}", escaped.join(" "))
        }
        Err(err) => format!("# Cannot generate command: {err}"),
    }
}

fn split_extra_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut quote_char = '"';
    for ch in input.chars() {
        if in_quotes {
            if ch == quote_char {
                in_quotes = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            in_quotes = true;
            quote_char = ch;
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[derive(Debug, Clone)]
pub enum VmEvent {
    StateChanged { vm_id: String, state: VmState },
    LogLine { vm_id: String, line: String },
    Rebooted { vm_id: String },
}

struct ActiveVmHandle {
    bhyve_name: String,
    child_pid: Arc<Mutex<Option<u32>>>,
    stop_requested: Arc<AtomicBool>,
}

pub struct VmManager {
    caps: HostCapabilities,
    states: Arc<Mutex<HashMap<String, VmState>>>,
    handles: Arc<Mutex<HashMap<String, ActiveVmHandle>>>,
    logs: Arc<Mutex<HashMap<String, VecDeque<String>>>>,
    event_tx: mpsc::Sender<VmEvent>,
}

impl VmManager {
    pub fn new(event_tx: mpsc::Sender<VmEvent>) -> Self {
        Self {
            caps: HostCapabilities::detect(),
            states: Arc::new(Mutex::new(HashMap::new())),
            handles: Arc::new(Mutex::new(HashMap::new())),
            logs: Arc::new(Mutex::new(HashMap::new())),
            event_tx,
        }
    }

    pub fn capabilities(&self) -> &HostCapabilities {
        &self.caps
    }

    pub fn state(&self, vm_id: &str) -> VmState {
        self.states
            .lock()
            .unwrap()
            .get(vm_id)
            .cloned()
            .unwrap_or(VmState::Stopped)
    }

    pub fn running_count(&self) -> usize {
        self.states
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.is_active())
            .count()
    }

    pub fn get_logs(&self, vm_id: &str) -> Vec<String> {
        self.logs
            .lock()
            .unwrap()
            .get(vm_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear_logs(&self, vm_id: &str) {
        if let Some(q) = self.logs.lock().unwrap().get_mut(vm_id) {
            q.clear();
        }
    }

    /// Check `/dev/vmm` to detect VMs that are already running externally.
    pub fn reconcile_existing(&self, vms: &[VmConfig]) {
        for vm in vms {
            let vmm_path = format!("/dev/vmm/{}", vm.bhyve_name);
            if Path::new(&vmm_path).exists() {
                let mut states = self.states.lock().unwrap();
                states
                    .entry(vm.id.clone())
                    .or_insert(VmState::Running);
            }
        }
    }

    pub fn start_vm(&self, vm: VmConfig) -> Result<()> {
        {
            let cur = self.state(&vm.id);
            if cur.is_active() {
                return Err(anyhow!("VM '{}' is already {}", vm.name, cur.label()));
            }
        }

        if !self.caps.has_bhyve {
            return Err(anyhow!("/usr/sbin/bhyve was not found on this host"));
        }

        if !vm.disk_path.exists() {
            return Err(anyhow!(
                "Disk image not found: {}",
                vm.disk_path.display()
            ));
        }

        if let Some(iso) = &vm.iso_path {
            if !iso.as_os_str().is_empty() && !iso.exists() {
                return Err(anyhow!("Attached ISO not found: {}", iso.display()));
            }
        }

        if let Some(iso2) = &vm.secondary_iso_path {
            if !iso2.as_os_str().is_empty() && !iso2.exists() {
                return Err(anyhow!(
                    "Secondary ISO not found: {}",
                    iso2.display()
                ));
            }
        }

        // Validate firmware early so user sees immediate error before spawning thread
        resolve_bootrom_arg(&vm)?;

        let child_pid = Arc::new(Mutex::new(None));
        let stop_requested = Arc::new(AtomicBool::new(false));
        let auto_tap: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

        {
            let mut handles = self.handles.lock().unwrap();
            handles.insert(
                vm.id.clone(),
                ActiveVmHandle {
                    bhyve_name: vm.bhyve_name.clone(),
                    child_pid: Arc::clone(&child_pid),
                    stop_requested: Arc::clone(&stop_requested),
                },
            );
        }

        let states = Arc::clone(&self.states);
        let handles = Arc::clone(&self.handles);
        let logs = Arc::clone(&self.logs);
        let event_tx = self.event_tx.clone();
        let priv_helper = self.caps.privilege_helper.clone();

        set_state(&states, &event_tx, &vm.id, VmState::Starting);
        append_log(
            &logs,
            &event_tx,
            &vm.id,
            &format!("Starting VM '{}' ({})...", vm.name, vm.os_type.display_name()),
        );

        thread::spawn(move || {
            let priv_ref = priv_helper.as_deref();

            // Attempt to ensure vmm module is loaded if /dev/vmm does not exist yet
            if !Path::new("/dev/vmm").exists() {
                append_log(
                    &logs,
                    &event_tx,
                    &vm.id,
                    "Loading vmm kernel module (kldload vmm)...",
                );
                let _ = build_command("/sbin/kldload", &["vmm".to_string()], priv_ref)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }

            // Prepare network interface
            let resolved_iface = match prepare_network(&vm.network_mode, priv_ref) {
                Ok((iface, created_tap)) => {
                    if let Some(ref tap) = created_tap {
                        append_log(
                            &logs,
                            &event_tx,
                            &vm.id,
                            &format!("Created host network interface {tap}"),
                        );
                        *auto_tap.lock().unwrap() = Some(tap.clone());
                    }
                    iface
                }
                Err(err) => {
                    let msg = format!("Network setup failed: {err}");
                    append_log(&logs, &event_tx, &vm.id, &msg);
                    set_state(&states, &event_tx, &vm.id, VmState::Error(msg));
                    handles.lock().unwrap().remove(&vm.id);
                    return;
                }
            };

            // Destroy any leftover VMM instance before booting
            let _ = run_bhyvectl(&vm.bhyve_name, "--destroy", priv_ref);

            loop {
                if stop_requested.load(Ordering::SeqCst) {
                    break;
                }

                let bhyve_args = match build_bhyve_args(&vm, resolved_iface.as_deref()) {
                    Ok(a) => a,
                    Err(err) => {
                        let msg = format!("Configuration error: {err}");
                        append_log(&logs, &event_tx, &vm.id, &msg);
                        set_state(&states, &event_tx, &vm.id, VmState::Error(msg));
                        break;
                    }
                };

                append_log(
                    &logs,
                    &event_tx,
                    &vm.id,
                    &format!("Exec: /usr/sbin/bhyve {}", bhyve_args.join(" ")),
                );

                let mut cmd = build_command("/usr/sbin/bhyve", &bhyve_args, priv_ref);
                // Keep stdin as an open pipe: bhyve's `-l com1,stdio` registers STDIN_FILENO
                // with kqueue EVFILT_READ (which fails on /dev/null and trips assert(sc->mev != NULL)).
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());

                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(err) => {
                        let msg = format!("Failed to spawn bhyve: {err}");
                        append_log(&logs, &event_tx, &vm.id, &msg);
                        set_state(&states, &event_tx, &vm.id, VmState::Error(msg));
                        break;
                    }
                };

                // Hold the pipe write-end open across child.wait() (Child::wait drops self.stdin
                // before waiting, which would otherwise cause immediate EOF on com1).
                let _child_stdin = child.stdin.take();

                *child_pid.lock().unwrap() = Some(child.id());
                set_state(&states, &event_tx, &vm.id, VmState::Running);

                let last_err = Arc::new(Mutex::new(String::new()));

                let stdout_handle = child.stdout.take().map(|stdout| {
                    let logs_c = Arc::clone(&logs);
                    let tx_c = event_tx.clone();
                    let id_c = vm.id.clone();
                    thread::spawn(move || {
                        let reader = BufReader::new(stdout);
                        for line in reader.lines().map_while(Result::ok) {
                            let clean = strip_ansi_basic(&line);
                            if !clean.is_empty() {
                                append_log(&logs_c, &tx_c, &id_c, &format!("[com1] {clean}"));
                            }
                        }
                    })
                });

                let stderr_handle = child.stderr.take().map(|stderr| {
                    let logs_c = Arc::clone(&logs);
                    let tx_c = event_tx.clone();
                    let id_c = vm.id.clone();
                    let last_err_c = Arc::clone(&last_err);
                    thread::spawn(move || {
                        let reader = BufReader::new(stderr);
                        for line in reader.lines().map_while(Result::ok) {
                            if !line.trim().is_empty() {
                                *last_err_c.lock().unwrap() = line.clone();
                                append_log(&logs_c, &tx_c, &id_c, &format!("[bhyve] {line}"));
                            }
                        }
                    })
                });

                let status = child.wait();
                drop(_child_stdin);
                *child_pid.lock().unwrap() = None;

                if let Some(h) = stdout_handle {
                    let _ = h.join();
                }
                if let Some(h) = stderr_handle {
                    let _ = h.join();
                }

                if stop_requested.load(Ordering::SeqCst) {
                    append_log(&logs, &event_tx, &vm.id, "VM stopped by user.");
                    set_state(&states, &event_tx, &vm.id, VmState::Stopped);
                    break;
                }

                match status {
                    Ok(exit_status) => {
                        let code = exit_status.code();
                        match code {
                            Some(0) => {
                                // bhyve exit code 0 = guest rebooted!
                                append_log(
                                    &logs,
                                    &event_tx,
                                    &vm.id,
                                    "Guest rebooted (exit 0) — restarting bhyve...",
                                );
                                let _ = event_tx.send(VmEvent::Rebooted {
                                    vm_id: vm.id.clone(),
                                });
                                thread::sleep(Duration::from_millis(250));
                                continue;
                            }
                            Some(1) => {
                                append_log(
                                    &logs,
                                    &event_tx,
                                    &vm.id,
                                    "Guest powered off cleanly (exit 1).",
                                );
                                set_state(&states, &event_tx, &vm.id, VmState::Stopped);
                                break;
                            }
                            Some(2) => {
                                append_log(
                                    &logs,
                                    &event_tx,
                                    &vm.id,
                                    "Guest halted (exit 2).",
                                );
                                set_state(&states, &event_tx, &vm.id, VmState::Stopped);
                                break;
                            }
                            Some(3) => {
                                let msg = "Guest triple faulted (exit 3)".to_string();
                                append_log(&logs, &event_tx, &vm.id, &msg);
                                set_state(&states, &event_tx, &vm.id, VmState::Error(msg));
                                break;
                            }
                            other => {
                                let detail = last_err.lock().unwrap().clone();
                                let msg = if detail.is_empty() {
                                    format!("bhyve exited unexpectedly ({other:?})")
                                } else {
                                    format!("bhyve exited ({other:?}): {detail}")
                                };
                                append_log(&logs, &event_tx, &vm.id, &msg);
                                set_state(&states, &event_tx, &vm.id, VmState::Error(msg));
                                break;
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Error waiting for bhyve process: {err}");
                        append_log(&logs, &event_tx, &vm.id, &msg);
                        set_state(&states, &event_tx, &vm.id, VmState::Error(msg));
                        break;
                    }
                }
            }

            // Cleanup bhyve VMM instance and auto-created TAP device
            let _ = run_bhyvectl(&vm.bhyve_name, "--destroy", priv_ref);
            if let Some(tap) = auto_tap.lock().unwrap().take() {
                append_log(
                    &logs,
                    &event_tx,
                    &vm.id,
                    &format!("Destroying temporary interface {tap}"),
                );
                let _ = build_command(
                    "/sbin/ifconfig",
                    &[tap, "destroy".to_string()],
                    priv_ref,
                )
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            }
            handles.lock().unwrap().remove(&vm.id);
        });

        Ok(())
    }

    /// Request a graceful ACPI shutdown by sending SIGTERM to bhyve.
    pub fn shutdown_vm(&self, vm: &VmConfig) -> Result<()> {
        let pid_opt = {
            let handles = self.handles.lock().unwrap();
            handles
                .get(&vm.id)
                .and_then(|h| *h.child_pid.lock().unwrap())
        };

        set_state(&self.states, &self.event_tx, &vm.id, VmState::Stopping);
        append_log(
            &self.logs,
            &self.event_tx,
            &vm.id,
            "Sending ACPI power button signal (SIGTERM)...",
        );

        if let Some(pid) = pid_opt {
            let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            if rc != 0 {
                // Fallback if spawned via doas/sudo
                let _ = build_command(
                    "/bin/kill",
                    &["-TERM".to_string(), pid.to_string()],
                    self.caps.privilege_helper.as_deref(),
                )
                .status();
            }
            Ok(())
        } else {
            // Externally started VM — fall back to force poweroff
            self.force_stop_vm(vm)
        }
    }

    /// Force power off and destroy the VM immediately.
    pub fn force_stop_vm(&self, vm: &VmConfig) -> Result<()> {
        let (pid_opt, bhyve_name) = {
            let handles = self.handles.lock().unwrap();
            if let Some(h) = handles.get(&vm.id) {
                h.stop_requested.store(true, Ordering::SeqCst);
                (*h.child_pid.lock().unwrap(), h.bhyve_name.clone())
            } else {
                (None, vm.bhyve_name.clone())
            }
        };

        append_log(
            &self.logs,
            &self.event_tx,
            &vm.id,
            "Forcing VM power off (bhyvectl --force-poweroff --destroy)...",
        );

        let priv_ref = self.caps.privilege_helper.as_deref();
        let _ = run_bhyvectl(&bhyve_name, "--force-poweroff", priv_ref);
        if let Some(pid) = pid_opt {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = run_bhyvectl(&bhyve_name, "--destroy", priv_ref);

        set_state(&self.states, &self.event_tx, &vm.id, VmState::Stopped);
        Ok(())
    }

    /// Trigger a hard guest reset via bhyvectl.
    pub fn reset_vm(&self, vm: &VmConfig) -> Result<()> {
        append_log(
            &self.logs,
            &self.event_tx,
            &vm.id,
            "Triggering hard guest reset (bhyvectl --force-reset)...",
        );
        run_bhyvectl(
            &vm.bhyve_name,
            "--force-reset",
            self.caps.privilege_helper.as_deref(),
        )
    }
}

fn run_bhyvectl(bhyve_name: &str, action: &str, priv_helper: Option<&str>) -> Result<()> {
    let args = vec![format!("--vm={bhyve_name}"), action.to_string()];
    let out = build_command("/usr/sbin/bhyvectl", &args, priv_helper)
        .output()
        .with_context(|| format!("Failed to execute bhyvectl {action}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(anyhow!("bhyvectl {action} failed: {stderr}"))
    }
}

/// Returns `(interface_to_pass_to_bhyve, auto_created_tap_to_destroy_later)`.
fn prepare_network(
    mode: &NetworkMode,
    priv_helper: Option<&str>,
) -> Result<(Option<String>, Option<String>)> {
    match mode {
        NetworkMode::None => Ok((None, None)),
        NetworkMode::TapStatic { interface } => {
            if interface.trim().is_empty() {
                Ok((None, None))
            } else {
                Ok((Some(interface.trim().to_string()), None))
            }
        }
        NetworkMode::Vmnet { interface } => {
            if interface.trim().is_empty() {
                Ok((None, None))
            } else {
                Ok((Some(interface.trim().to_string()), None))
            }
        }
        NetworkMode::TapAuto => {
            let tap = create_tap_interface(priv_helper)?;
            Ok((Some(tap.clone()), Some(tap)))
        }
        NetworkMode::BridgedTap { bridge } => {
            let tap = create_tap_interface(priv_helper)?;
            if !bridge.trim().is_empty() {
                let out = build_command(
                    "/sbin/ifconfig",
                    &[bridge.trim().to_string(), "addm".to_string(), tap.clone()],
                    priv_helper,
                )
                .output()
                .with_context(|| format!("Failed to add {tap} to bridge {bridge}"))?;
                if !out.status.success() {
                    let _ = build_command(
                        "/sbin/ifconfig",
                        &[tap.clone(), "destroy".to_string()],
                        priv_helper,
                    )
                    .status();
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    return Err(anyhow!(
                        "Failed to attach {tap} to bridge {bridge}: {}",
                        stderr.trim()
                    ));
                }
            }
            Ok((Some(tap.clone()), Some(tap)))
        }
    }
}

fn create_tap_interface(priv_helper: Option<&str>) -> Result<String> {
    let out = build_command(
        "/sbin/ifconfig",
        &["tap".to_string(), "create".to_string(), "up".to_string()],
        priv_helper,
    )
    .output()
    .context("Failed to execute ifconfig tap create up")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("ifconfig tap create failed: {}", stderr.trim()));
    }
    let iface = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if iface.is_empty() {
        return Err(anyhow!("ifconfig tap create returned empty interface name"));
    }
    Ok(iface)
}

fn set_state(
    states: &Arc<Mutex<HashMap<String, VmState>>>,
    tx: &mpsc::Sender<VmEvent>,
    vm_id: &str,
    state: VmState,
) {
    states
        .lock()
        .unwrap()
        .insert(vm_id.to_string(), state.clone());
    let _ = tx.send(VmEvent::StateChanged {
        vm_id: vm_id.to_string(),
        state,
    });
}

fn append_log(
    logs: &Arc<Mutex<HashMap<String, VecDeque<String>>>>,
    tx: &mpsc::Sender<VmEvent>,
    vm_id: &str,
    msg: &str,
) {
    let ts = Local::now().format("%H:%M:%S");
    let line = format!("[{ts}] {msg}");
    {
        let mut map = logs.lock().unwrap();
        let queue = map.entry(vm_id.to_string()).or_default();
        if queue.len() >= MAX_LOG_LINES {
            queue.pop_front();
        }
        queue.push_back(line.clone());
    }
    let _ = tx.send(VmEvent::LogLine {
        vm_id: vm_id.to_string(),
        line,
    });
}

fn strip_ansi_basic(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(nc) = chars.next() {
                    if nc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else if !c.is_control() || c == '\t' {
            out.push(c);
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DiskBus, NicModel, OsType};
    use chrono::Utc;
    use std::path::PathBuf;

    #[test]
    fn test_build_bhyve_args_windows() {
        let vm = VmConfig {
            id: "bh-win11-123456".into(),
            bhyve_name: "bh-win11-123456".into(),
            name: "Windows 11".into(),
            os_type: OsType::Windows,
            uuid: "00000000-0000-4000-8000-000000000001".into(),
            cpus: 4,
            memory_mib: 4096,
            disk_size_gib: 64,
            disk_bus: DiskBus::AhciHd,
            disk_path: PathBuf::from("/tmp/disk0.img"),
            iso_path: Some(PathBuf::from("/tmp/win11.iso")),
            secondary_iso_path: Some(PathBuf::from("/tmp/virtio-win.iso")),
            network_mode: NetworkMode::TapAuto,
            nic_model: NicModel::E1000,
            mac_address: "58:9c:fc:11:22:33".into(),
            display_width: 1280,
            display_height: 800,
            vga_mode: VgaMode::Io,
            vnc_bind: "127.0.0.1".into(),
            vnc_port: 5900,
            vnc_wait: false,
            firmware_mode: FirmwareMode::UefiSingle,
            uefi_vars_path: None,
            rtc_utc: false,
            enable_audio: true,
            enable_tablet: true,
            enable_virtio_rnd: false,
            extra_args: String::new(),
            notes: String::new(),
            created_at: Utc::now(),
        };

        let args = build_bhyve_args(&vm, Some("tap0")).unwrap();
        assert!(!args.contains(&"-u".to_string())); // Windows uses local RTC
        assert!(args.contains(&"sockets=1,cores=4,threads=1".to_string()));
        assert!(args.contains(&"3,ahci-cd,/tmp/win11.iso".to_string()));
        assert!(args.contains(&"4,ahci-hd,/tmp/disk0.img".to_string()));
        assert!(args.contains(&"5,ahci-cd,/tmp/virtio-win.iso".to_string()));
        assert!(args.contains(&"6,e1000,tap0,mac=58:9c:fc:11:22:33".to_string()));
        assert!(args.contains(&"29,fbuf,tcp=127.0.0.1:5900,w=1280,h=800".to_string()));
        assert!(args.contains(&"30,xhci,tablet".to_string()));
        assert!(args.contains(&"31,lpc".to_string()));
        assert_eq!(args.last().unwrap(), "bh-win11-123456");
    }

    #[test]
    fn test_build_bhyve_args_bsd_and_linux() {
        for os in [
            OsType::Linux,
            OsType::MidnightBsd,
            OsType::FreeBsd,
            OsType::DragonFlyBsd,
            OsType::OpenBsd,
            OsType::NetBsd,
            OsType::OpenIndiana,
        ] {
            let prof = crate::profiles::OsProfile::for_os(os);
            let vm = VmConfig {
                id: format!("bh-{}-123456", os.short_label().to_lowercase()),
                bhyve_name: format!("bh-{}-123456", os.short_label().to_lowercase()),
                name: prof.default_name.to_string(),
                os_type: os,
                uuid: "00000000-0000-4000-8000-000000000002".into(),
                cpus: prof.cpus,
                memory_mib: prof.memory_mib,
                disk_size_gib: prof.disk_size_gib,
                disk_bus: prof.disk_bus,
                disk_path: PathBuf::from("/tmp/disk0.img"),
                iso_path: Some(PathBuf::from("/tmp/install.iso")),
                secondary_iso_path: None,
                network_mode: NetworkMode::BridgedTap {
                    bridge: "bridge0".into(),
                },
                nic_model: prof.nic_model,
                mac_address: "58:9c:fc:aa:bb:cc".into(),
                display_width: prof.display_width,
                display_height: prof.display_height,
                vga_mode: prof.vga_mode,
                vnc_bind: "127.0.0.1".into(),
                vnc_port: 5901,
                vnc_wait: false,
                firmware_mode: FirmwareMode::UefiSingle,
                uefi_vars_path: None,
                rtc_utc: prof.rtc_utc,
                enable_audio: prof.enable_audio,
                enable_tablet: prof.enable_tablet,
                enable_virtio_rnd: prof.enable_virtio_rnd,
                extra_args: String::new(),
                notes: String::new(),
                created_at: Utc::now(),
            };

            let args = build_bhyve_args(&vm, Some("tap1")).unwrap();
            assert!(args.contains(&"-u".to_string()));
            let expected_disk = format!("4,{},/tmp/disk0.img", prof.disk_bus.bhyve_driver());
            assert!(args.contains(&expected_disk));
            assert!(args.contains(&"6,virtio-net,tap1,mac=58:9c:fc:aa:bb:cc".to_string()));
            if prof.vga_mode == VgaMode::Off {
                assert!(args.iter().any(|a| a.starts_with("29,fbuf,") && a.contains(",vga=off")));
            }
            if os == OsType::OpenIndiana {
                assert!(prof.memory_mib >= 4096);
                assert!(prof.min_memory_mib >= 4096);
            }
            if prof.enable_virtio_rnd {
                assert!(args.contains(&"8,virtio-rnd".to_string()));
            } else {
                assert!(!args.contains(&"8,virtio-rnd".to_string()));
            }
            assert!(args.contains(&"com1,stdio".to_string()));
        }
    }

    #[test]
    fn test_build_bhyve_args_arcaos() {
        let prof = crate::profiles::OsProfile::for_os(OsType::ArcaOs);
        let vm = VmConfig {
            id: "bh-arcaos-123456".into(),
            bhyve_name: "bh-arcaos-123456".into(),
            name: prof.default_name.to_string(),
            os_type: OsType::ArcaOs,
            uuid: "00000000-0000-4000-8000-000000000003".into(),
            cpus: prof.cpus,
            memory_mib: prof.memory_mib,
            disk_size_gib: prof.disk_size_gib,
            disk_bus: prof.disk_bus,
            disk_path: PathBuf::from("/tmp/disk0.img"),
            iso_path: Some(PathBuf::from("/tmp/arcaos-5.1.iso")),
            secondary_iso_path: None,
            network_mode: NetworkMode::TapAuto,
            nic_model: prof.nic_model,
            mac_address: "58:9c:fc:44:55:66".into(),
            display_width: prof.display_width,
            display_height: prof.display_height,
            vga_mode: prof.vga_mode,
            vnc_bind: "127.0.0.1".into(),
            vnc_port: 5902,
            vnc_wait: false,
            firmware_mode: FirmwareMode::UefiSingle,
            uefi_vars_path: None,
            rtc_utc: prof.rtc_utc,
            enable_audio: prof.enable_audio,
            enable_tablet: prof.enable_tablet,
            enable_virtio_rnd: prof.enable_virtio_rnd,
            extra_args: String::new(),
            notes: String::new(),
            created_at: Utc::now(),
        };

        let args = build_bhyve_args(&vm, Some("tap2")).unwrap();
        assert!(!args.contains(&"-u".to_string())); // ArcaOS uses local RTC
        assert!(args.contains(&"4,ahci-hd,/tmp/disk0.img".to_string()));
        assert!(args.contains(&"6,e1000,tap2,mac=58:9c:fc:44:55:66".to_string()));
        assert!(args.contains(&"29,fbuf,tcp=127.0.0.1:5902,w=1024,h=768,vga=off".to_string()));
        assert!(!args.contains(&"8,virtio-rnd".to_string()));
    }
}
