use crate::model::{
    generate_mac_address, generate_uuid_v4, make_bhyve_name, DiskBus, FirmwareMode, NetworkMode,
    NicModel, OsType, VgaMode, VmConfig,
};
use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const DEFAULT_UEFI_CODE: &str = "/usr/local/share/uefi-firmware/BHYVE_UEFI_CODE.fd";
pub const DEFAULT_UEFI_VARS: &str = "/usr/local/share/uefi-firmware/BHYVE_UEFI_VARS.fd";
pub const DEFAULT_UEFI_SINGLE: &str = "/usr/local/share/uefi-firmware/BHYVE_UEFI.fd";

#[derive(Debug, Clone)]
pub struct NewVmParams {
    pub name: String,
    pub os_type: OsType,
    pub cpus: u16,
    pub memory_mib: u32,
    pub disk_size_gib: u64,
    pub disk_bus: DiskBus,
    pub iso_path: Option<PathBuf>,
    pub secondary_iso_path: Option<PathBuf>,
    pub network_mode: NetworkMode,
    pub nic_model: NicModel,
    pub display_width: u16,
    pub display_height: u16,
    pub vga_mode: VgaMode,
    pub firmware_mode: FirmwareMode,
    pub rtc_utc: bool,
    pub enable_audio: bool,
    pub enable_tablet: bool,
    pub enable_virtio_rnd: bool,
    pub vnc_wait: bool,
    pub notes: String,
}

#[derive(Debug, Clone)]
pub struct VmStore {
    root_dir: PathBuf,
}

impl VmStore {
    pub fn new_default() -> Result<Self> {
        let root_dir = if let Ok(env_dir) = std::env::var("BH_VM_DIR") {
            PathBuf::from(env_dir)
        } else if let Some(data_dir) = dirs::data_local_dir() {
            data_dir.join("bh").join("vms")
        } else {
            PathBuf::from("/var/db/bh/vms")
        };
        Self::new(root_dir)
    }

    pub fn new(root_dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&root_dir)
            .with_context(|| format!("Failed to create VM storage dir {}", root_dir.display()))?;
        Ok(Self { root_dir })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn vm_dir(&self, id: &str) -> PathBuf {
        self.root_dir.join(id)
    }

    pub fn load_all(&self) -> Result<Vec<VmConfig>> {
        let mut vms = Vec::new();
        if !self.root_dir.exists() {
            return Ok(vms);
        }
        for entry in fs::read_dir(&self.root_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let cfg_path = path.join("config.json");
            if !cfg_path.exists() {
                continue;
            }
            match fs::read_to_string(&cfg_path)
                .with_context(|| format!("Failed to read {}", cfg_path.display()))
                .and_then(|s| {
                    serde_json::from_str::<VmConfig>(&s)
                        .with_context(|| format!("Failed to parse {}", cfg_path.display()))
                }) {
                Ok(vm) => vms.push(vm),
                Err(err) => {
                    eprintln!("Warning: skipping invalid VM config {}: {err:#}", cfg_path.display());
                }
            }
        }
        vms.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(vms)
    }

    pub fn save(&self, vm: &VmConfig) -> Result<()> {
        let dir = self.vm_dir(&vm.id);
        fs::create_dir_all(&dir)
            .with_context(|| format!("Failed to create VM dir {}", dir.display()))?;
        let cfg_path = dir.join("config.json");
        let tmp_path = dir.join("config.json.tmp");
        let json = serde_json::to_string_pretty(vm)?;
        fs::write(&tmp_path, json)?;
        fs::rename(&tmp_path, &cfg_path)?;
        Ok(())
    }

    pub fn create_vm(&self, params: NewVmParams, existing: &[VmConfig]) -> Result<VmConfig> {
        let uuid = generate_uuid_v4();
        let short_tag = &uuid[..8];
        let bhyve_name = make_bhyve_name(&params.name, short_tag);
        let id = bhyve_name.clone();
        let vm_dir = self.vm_dir(&id);
        fs::create_dir_all(&vm_dir)
            .with_context(|| format!("Failed to create VM directory {}", vm_dir.display()))?;

        let disk_path = vm_dir.join("disk0.img");
        let disk_bytes = params
            .disk_size_gib
            .max(1)
            .checked_mul(1024 * 1024 * 1024)
            .ok_or_else(|| anyhow!("Disk size overflow"))?;
        create_sparse_disk(&disk_path, disk_bytes)?;

        let uefi_vars_path = match &params.firmware_mode {
            FirmwareMode::UefiVars => {
                let template = Path::new(DEFAULT_UEFI_VARS);
                if template.exists() {
                    let dst = vm_dir.join("UEFI_VARS.fd");
                    fs::copy(template, &dst).with_context(|| {
                        format!(
                            "Failed to copy UEFI VARS template {} -> {}",
                            template.display(),
                            dst.display()
                        )
                    })?;
                    Some(dst)
                } else {
                    None
                }
            }
            _ => None,
        };

        let vnc_port = allocate_vnc_port(existing);
        let vm = VmConfig {
            id,
            bhyve_name,
            name: params.name.trim().to_string(),
            os_type: params.os_type,
            uuid,
            cpus: params.cpus.max(1),
            memory_mib: params.memory_mib.max(256),
            disk_size_gib: params.disk_size_gib.max(1),
            disk_bus: params.disk_bus,
            disk_path,
            iso_path: params.iso_path,
            secondary_iso_path: params.secondary_iso_path,
            network_mode: params.network_mode,
            nic_model: params.nic_model,
            mac_address: generate_mac_address(),
            display_width: params.display_width.clamp(640, 1920),
            display_height: params.display_height.clamp(480, 1200),
            vga_mode: params.vga_mode,
            vnc_bind: "127.0.0.1".to_string(),
            vnc_port,
            vnc_wait: params.vnc_wait,
            firmware_mode: params.firmware_mode,
            uefi_vars_path,
            rtc_utc: params.rtc_utc,
            enable_audio: params.enable_audio,
            enable_tablet: params.enable_tablet,
            enable_virtio_rnd: params.enable_virtio_rnd,
            extra_args: String::new(),
            notes: params.notes,
            created_at: Utc::now(),
        };

        self.save(&vm)?;
        Ok(vm)
    }

    pub fn clone_vm<F>(
        &self,
        source: &VmConfig,
        new_name: &str,
        existing: &[VmConfig],
        mut on_progress: F,
    ) -> Result<VmConfig>
    where
        F: FnMut(f64),
    {
        let uuid = generate_uuid_v4();
        let short_tag = &uuid[..8];
        let bhyve_name = make_bhyve_name(new_name, short_tag);
        let id = bhyve_name.clone();
        let vm_dir = self.vm_dir(&id);
        fs::create_dir_all(&vm_dir)
            .with_context(|| format!("Failed to create clone directory {}", vm_dir.display()))?;

        let new_disk_path = vm_dir.join("disk0.img");
        if source.disk_path.exists() {
            copy_sparse_file(&source.disk_path, &new_disk_path, &mut on_progress)?;
        } else {
            let disk_bytes = source.disk_size_gib.max(1) * 1024 * 1024 * 1024;
            create_sparse_disk(&new_disk_path, disk_bytes)?;
            on_progress(1.0);
        }

        let new_vars_path = if let Some(src_vars) = &source.uefi_vars_path {
            if src_vars.exists() {
                let dst = vm_dir.join("UEFI_VARS.fd");
                fs::copy(src_vars, &dst)?;
                Some(dst)
            } else {
                None
            }
        } else {
            None
        };

        let mut cloned = source.clone();
        cloned.id = id;
        cloned.bhyve_name = bhyve_name;
        cloned.name = new_name.trim().to_string();
        cloned.uuid = uuid;
        cloned.mac_address = generate_mac_address();
        cloned.vnc_port = allocate_vnc_port(existing);
        cloned.disk_path = new_disk_path;
        cloned.uefi_vars_path = new_vars_path;
        cloned.created_at = Utc::now();

        self.save(&cloned)?;
        Ok(cloned)
    }

    pub fn delete_vm(&self, vm: &VmConfig, delete_files: bool) -> Result<()> {
        let vm_dir = self.vm_dir(&vm.id);
        if delete_files {
            if vm_dir.exists() {
                fs::remove_dir_all(&vm_dir).with_context(|| {
                    format!("Failed to delete VM directory {}", vm_dir.display())
                })?;
            }
        } else {
            let cfg_path = vm_dir.join("config.json");
            if cfg_path.exists() {
                fs::remove_file(&cfg_path).with_context(|| {
                    format!("Failed to remove VM config {}", cfg_path.display())
                })?;
            }
        }
        Ok(())
    }

    /// Ensure a VM configured for UefiVars has its own writable VARS file.
    pub fn ensure_uefi_vars(&self, vm: &mut VmConfig) -> Result<()> {
        if matches!(vm.firmware_mode, FirmwareMode::UefiVars) {
            let needs_copy = vm
                .uefi_vars_path
                .as_ref()
                .map(|p| !p.exists())
                .unwrap_or(true);
            if needs_copy {
                let template = Path::new(DEFAULT_UEFI_VARS);
                if template.exists() {
                    let dst = self.vm_dir(&vm.id).join("UEFI_VARS.fd");
                    fs::create_dir_all(self.vm_dir(&vm.id))?;
                    fs::copy(template, &dst)?;
                    vm.uefi_vars_path = Some(dst);
                    self.save(vm)?;
                }
            }
        }
        Ok(())
    }
}

pub fn create_sparse_disk(path: &Path, size_bytes: u64) -> Result<()> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .with_context(|| format!("Failed to create disk image {}", path.display()))?;
    file.set_len(size_bytes)
        .with_context(|| format!("Failed to size disk image {}", path.display()))?;
    Ok(())
}

/// Sparse-aware file copy: skips all-zero blocks so large sparse disk images copy quickly
/// without inflating actual disk usage.
pub fn copy_sparse_file<F>(src: &Path, dst: &Path, on_progress: &mut F) -> Result<()>
where
    F: FnMut(f64),
{
    let mut reader =
        File::open(src).with_context(|| format!("Failed to open source disk {}", src.display()))?;
    let total_len = reader.metadata()?.len();

    let mut writer = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(dst)
        .with_context(|| format!("Failed to create target disk {}", dst.display()))?;

    if total_len == 0 {
        on_progress(1.0);
        return Ok(());
    }

    const CHUNK_SIZE: usize = 1024 * 1024; // 1 MiB
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut offset: u64 = 0;
    let mut last_reported = 0.0_f64;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let slice = &buf[..n];
        let is_zero = slice.iter().all(|&b| b == 0);
        if is_zero {
            writer.seek(SeekFrom::Current(n as i64))?;
        } else {
            writer.write_all(slice)?;
        }
        offset += n as u64;
        let progress = (offset as f64 / total_len as f64).clamp(0.0, 1.0);
        if progress - last_reported >= 0.01 || offset == total_len {
            last_reported = progress;
            on_progress(progress);
        }
    }

    writer.set_len(total_len)?;
    writer.sync_all()?;
    on_progress(1.0);
    Ok(())
}

/// Returns (allocated_bytes, virtual_bytes) for a disk image.
pub fn disk_usage_bytes(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    let allocated = meta.blocks() * 512;
    let virtual_size = meta.len();
    Some((allocated, virtual_size))
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub fn allocate_vnc_port(existing: &[VmConfig]) -> u16 {
    let used: HashSet<u16> = existing.iter().map(|vm| vm.vnc_port).collect();
    for port in 5900..=6100 {
        if used.contains(&port) {
            continue;
        }
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    5900
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::OsProfile;

    #[test]
    fn test_create_clone_delete_sparse_vm() {
        let tmp = std::env::temp_dir().join(format!("bh-test-{}", generate_uuid_v4()));
        let store = VmStore::new(tmp.clone()).unwrap();

        let prof = OsProfile::for_os(OsType::MidnightBsd);
        let vm = store
            .create_vm(
                NewVmParams {
                    name: "MidnightBSD Test".to_string(),
                    os_type: OsType::MidnightBsd,
                    cpus: prof.cpus,
                    memory_mib: prof.memory_mib,
                    disk_size_gib: 1,
                    disk_bus: prof.disk_bus,
                    iso_path: None,
                    secondary_iso_path: None,
                    network_mode: prof.network_mode,
                    nic_model: prof.nic_model,
                    display_width: prof.display_width,
                    display_height: prof.display_height,
                    vga_mode: prof.vga_mode,
                    firmware_mode: FirmwareMode::UefiSingle,
                    rtc_utc: prof.rtc_utc,
                    enable_audio: prof.enable_audio,
                    enable_tablet: prof.enable_tablet,
                    enable_virtio_rnd: prof.enable_virtio_rnd,
                    vnc_wait: false,
                    notes: String::new(),
                },
                &[],
            )
            .unwrap();

        assert!(vm.disk_path.exists());
        assert_eq!(fs::metadata(&vm.disk_path).unwrap().len(), 1024 * 1024 * 1024);

        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 1);

        let mut last_p = 0.0;
        let cloned = store
            .clone_vm(&vm, "MidnightBSD Clone", &loaded, |p| last_p = p)
            .unwrap();
        assert_eq!(last_p, 1.0);
        assert_ne!(cloned.id, vm.id);
        assert_ne!(cloned.mac_address, vm.mac_address);
        assert_ne!(cloned.vnc_port, vm.vnc_port);
        assert!(cloned.disk_path.exists());

        store.delete_vm(&cloned, true).unwrap();
        store.delete_vm(&vm, true).unwrap();
        assert!(store.load_all().unwrap().is_empty());

        let _ = fs::remove_dir_all(tmp);
    }
}
