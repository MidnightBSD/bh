use chrono::{DateTime, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Maximum length of a bhyve VM name (VM_MAX_NAMELEN in sys/vmm.h is 31 chars).
pub const BHYVE_MAX_VM_NAME: usize = 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OsType {
    Windows,
    Linux,
    MidnightBsd,
    FreeBsd,
    DragonFlyBsd,
    OpenBsd,
    NetBsd,
    OpenIndiana,
    ArcaOs,
}

impl OsType {
    pub const ALL: [OsType; 9] = [
        OsType::Windows,
        OsType::Linux,
        OsType::MidnightBsd,
        OsType::FreeBsd,
        OsType::DragonFlyBsd,
        OsType::OpenBsd,
        OsType::NetBsd,
        OsType::OpenIndiana,
        OsType::ArcaOs,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            OsType::Windows => "Windows",
            OsType::Linux => "Linux",
            OsType::MidnightBsd => "MidnightBSD",
            OsType::FreeBsd => "FreeBSD",
            OsType::DragonFlyBsd => "DragonFly BSD",
            OsType::OpenBsd => "OpenBSD",
            OsType::NetBsd => "NetBSD",
            OsType::OpenIndiana => "OpenIndiana",
            OsType::ArcaOs => "ArcaOS",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            OsType::Windows => "WIN",
            OsType::Linux => "LNX",
            OsType::MidnightBsd => "MBSD",
            OsType::FreeBsd => "FBSD",
            OsType::DragonFlyBsd => "DFBSD",
            OsType::OpenBsd => "OBSD",
            OsType::NetBsd => "NBSD",
            OsType::OpenIndiana => "OI",
            OsType::ArcaOs => "ARCA",
        }
    }

    pub fn badge_class(self) -> &'static str {
        match self {
            OsType::Windows => "os-badge-windows",
            OsType::Linux => "os-badge-linux",
            OsType::MidnightBsd => "os-badge-midnightbsd",
            OsType::FreeBsd => "os-badge-freebsd",
            OsType::DragonFlyBsd => "os-badge-dragonfly",
            OsType::OpenBsd => "os-badge-openbsd",
            OsType::NetBsd => "os-badge-netbsd",
            OsType::OpenIndiana => "os-badge-openindiana",
            OsType::ArcaOs => "os-badge-arcaos",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            OsType::Windows => {
                "UEFI + AHCI SATA + e1000 NIC + local-time RTC + xHCI tablet (optional VirtIO driver ISO)"
            }
            OsType::Linux => {
                "UEFI with persistent NVRAM + VirtIO block & NIC + VirtIO RNG + UTC RTC + xHCI tablet"
            }
            OsType::MidnightBsd => {
                "UEFI with persistent NVRAM + VirtIO block & NIC + VirtIO RNG + UTC RTC + serial console"
            }
            OsType::FreeBsd => {
                "UEFI with persistent NVRAM + VirtIO block & NIC + VirtIO RNG + UTC RTC + serial console"
            }
            OsType::DragonFlyBsd => {
                "UEFI with persistent NVRAM + AHCI SATA + VirtIO NIC + UTC RTC + xHCI tablet + serial console"
            }
            OsType::OpenBsd => {
                "UEFI (vga=off) + VirtIO block & NIC + VirtIO RNG + UTC RTC + serial console"
            }
            OsType::NetBsd => {
                "UEFI with persistent NVRAM + VirtIO block & NIC + VirtIO RNG + UTC RTC + serial console"
            }
            OsType::OpenIndiana => {
                "illumos UEFI (vga=off, 4 GiB min RAM) + AHCI SATA + VirtIO NIC + vgapci/Xorg video driver notes"
            }
            OsType::ArcaOs => {
                "ArcaOS 5.0.6+ UEFI (vga=off) + AHCI SATA + e1000 NIC + Intel HDA + local-time RTC"
            }
        }
    }

    pub fn to_index(self) -> u32 {
        match self {
            OsType::Windows => 0,
            OsType::Linux => 1,
            OsType::MidnightBsd => 2,
            OsType::FreeBsd => 3,
            OsType::DragonFlyBsd => 4,
            OsType::OpenBsd => 5,
            OsType::NetBsd => 6,
            OsType::OpenIndiana => 7,
            OsType::ArcaOs => 8,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            0 => OsType::Windows,
            1 => OsType::Linux,
            2 => OsType::MidnightBsd,
            3 => OsType::FreeBsd,
            4 => OsType::DragonFlyBsd,
            5 => OsType::OpenBsd,
            6 => OsType::NetBsd,
            7 => OsType::OpenIndiana,
            _ => OsType::ArcaOs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum VgaMode {
    /// bhyve default: decode legacy VGA I/O ports (`vga=io`).
    #[default]
    Io,
    /// Disable legacy VGA I/O decode (`vga=off`); recommended for UEFI GOP guests like OpenIndiana and OpenBSD.
    Off,
    /// Enable full legacy VGA decode (`vga=on`).
    On,
}

impl VgaMode {
    pub fn display_name(self) -> &'static str {
        match self {
            VgaMode::Io => "Default (vga=io)",
            VgaMode::Off => "UEFI GOP Only (vga=off)",
            VgaMode::On => "Legacy VGA (vga=on)",
        }
    }

    pub fn bhyve_value(self) -> &'static str {
        match self {
            VgaMode::Io => "io",
            VgaMode::Off => "off",
            VgaMode::On => "on",
        }
    }

    pub fn to_index(self) -> u32 {
        match self {
            VgaMode::Io => 0,
            VgaMode::Off => 1,
            VgaMode::On => 2,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            0 => VgaMode::Io,
            1 => VgaMode::Off,
            _ => VgaMode::On,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiskBus {
    VirtioBlk,
    AhciHd,
    Nvme,
}

impl DiskBus {
    pub fn display_name(self) -> &'static str {
        match self {
            DiskBus::VirtioBlk => "VirtIO Block (virtio-blk)",
            DiskBus::AhciHd => "AHCI SATA (ahci-hd)",
            DiskBus::Nvme => "NVMe (nvme)",
        }
    }

    pub fn bhyve_driver(self) -> &'static str {
        match self {
            DiskBus::VirtioBlk => "virtio-blk",
            DiskBus::AhciHd => "ahci-hd",
            DiskBus::Nvme => "nvme",
        }
    }

    pub fn to_index(self) -> u32 {
        match self {
            DiskBus::VirtioBlk => 0,
            DiskBus::AhciHd => 1,
            DiskBus::Nvme => 2,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            0 => DiskBus::VirtioBlk,
            1 => DiskBus::AhciHd,
            _ => DiskBus::Nvme,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NicModel {
    VirtioNet,
    E1000,
}

impl NicModel {
    pub fn display_name(self) -> &'static str {
        match self {
            NicModel::VirtioNet => "VirtIO Network (virtio-net)",
            NicModel::E1000 => "Intel e1000 (e1000)",
        }
    }

    pub fn bhyve_driver(self) -> &'static str {
        match self {
            NicModel::VirtioNet => "virtio-net",
            NicModel::E1000 => "e1000",
        }
    }

    pub fn to_index(self) -> u32 {
        match self {
            NicModel::VirtioNet => 0,
            NicModel::E1000 => 1,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        match idx {
            0 => NicModel::VirtioNet,
            _ => NicModel::E1000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NetworkMode {
    None,
    TapAuto,
    BridgedTap { bridge: String },
    TapStatic { interface: String },
    Vmnet { interface: String },
}

impl NetworkMode {
    pub fn display_summary(&self) -> String {
        match self {
            NetworkMode::None => "Disconnected (None)".to_string(),
            NetworkMode::TapAuto => "Auto TAP Interface".to_string(),
            NetworkMode::BridgedTap { bridge } => format!("Bridged TAP ({bridge})"),
            NetworkMode::TapStatic { interface } => format!("Static TAP ({interface})"),
            NetworkMode::Vmnet { interface } => format!("vmnet ({interface})"),
        }
    }

    pub fn mode_index(&self) -> u32 {
        match self {
            NetworkMode::None => 0,
            NetworkMode::TapAuto => 1,
            NetworkMode::BridgedTap { .. } => 2,
            NetworkMode::TapStatic { .. } => 3,
            NetworkMode::Vmnet { .. } => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FirmwareMode {
    /// Separate CODE + per-VM writable VARS file (recommended for UEFI boot persistence).
    UefiVars,
    /// Single read-only BHYVE_UEFI.fd firmware file.
    UefiSingle,
    /// User-specified firmware path.
    Custom { path: PathBuf },
}

impl FirmwareMode {
    pub fn display_summary(&self) -> String {
        match self {
            FirmwareMode::UefiVars => "UEFI (CODE + per-VM VARS)".to_string(),
            FirmwareMode::UefiSingle => "UEFI (BHYVE_UEFI.fd)".to_string(),
            FirmwareMode::Custom { path } => format!("Custom ({})", path.display()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VmState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Error(String),
}

impl VmState {
    pub fn label(&self) -> &'static str {
        match self {
            VmState::Stopped => "Stopped",
            VmState::Starting => "Starting",
            VmState::Running => "Running",
            VmState::Stopping => "Stopping",
            VmState::Error(_) => "Error",
        }
    }

    pub fn css_class(&self) -> &'static str {
        match self {
            VmState::Stopped => "state-stopped",
            VmState::Starting => "state-starting",
            VmState::Running => "state-running",
            VmState::Stopping => "state-stopping",
            VmState::Error(_) => "state-error",
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            VmState::Starting | VmState::Running | VmState::Stopping
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmConfig {
    pub id: String,
    pub bhyve_name: String,
    pub name: String,
    pub os_type: OsType,
    pub uuid: String,
    pub cpus: u16,
    pub memory_mib: u32,
    pub disk_size_gib: u64,
    pub disk_bus: DiskBus,
    pub disk_path: PathBuf,
    pub iso_path: Option<PathBuf>,
    pub secondary_iso_path: Option<PathBuf>,
    pub network_mode: NetworkMode,
    pub nic_model: NicModel,
    pub mac_address: String,
    pub display_width: u16,
    pub display_height: u16,
    #[serde(default)]
    pub vga_mode: VgaMode,
    pub vnc_bind: String,
    pub vnc_port: u16,
    pub vnc_wait: bool,
    pub firmware_mode: FirmwareMode,
    pub uefi_vars_path: Option<PathBuf>,
    pub rtc_utc: bool,
    pub enable_audio: bool,
    pub enable_tablet: bool,
    pub enable_virtio_rnd: bool,
    pub extra_args: String,
    pub notes: String,
    pub created_at: DateTime<Utc>,
}

impl VmConfig {
    pub fn vnc_endpoint(&self) -> String {
        let host = if self.vnc_bind == "0.0.0.0" || self.vnc_bind == "::" {
            "127.0.0.1"
        } else {
            self.vnc_bind.as_str()
        };
        format!("{}:{}", host, self.vnc_port)
    }

    pub fn memory_display(&self) -> String {
        if self.memory_mib >= 1024 && self.memory_mib % 1024 == 0 {
            format!("{} GiB", self.memory_mib / 1024)
        } else {
            format!("{} MiB", self.memory_mib)
        }
    }
}

pub const STANDARD_RESOLUTIONS: [(u16, u16); 6] = [
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1280, 1024),
    (1600, 900),
];

pub fn generate_uuid_v4() -> String {
    let mut rng = rand::thread_rng();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

/// Generate a MAC address using the BSD/bhyve OUI prefix (58:9c:fc).
pub fn generate_mac_address() -> String {
    let mut rng = rand::thread_rng();
    let b3: u8 = rng.gen();
    let b4: u8 = rng.gen();
    let b5: u8 = rng.gen();
    format!("58:9c:fc:{b3:02x}:{b4:02x}:{b5:02x}")
}

/// Sanitize a human VM name into a bhyve-safe VM identifier (<= 31 chars).
pub fn make_bhyve_name(display_name: &str, unique_tag: &str) -> String {
    let mut slug: String = display_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = slug.trim_matches('-');
    let base = if slug.is_empty() { "vm" } else { slug };
    let tag: String = unique_tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(6)
        .collect();
    let max_base = BHYVE_MAX_VM_NAME.saturating_sub(tag.len() + 4);
    let truncated_base: String = base.chars().take(max_base).collect();
    let truncated_base = truncated_base.trim_end_matches('-');
    let final_base = if truncated_base.is_empty() {
        "vm"
    } else {
        truncated_base
    };
    format!("bh-{final_base}-{tag}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bhyve_name_length_and_chars() {
        let name = make_bhyve_name(
            "My Very Long Windows 11 Enterprise Workstation VM!!!",
            "abcdef1234",
        );
        assert!(name.len() <= BHYVE_MAX_VM_NAME);
        assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        assert!(name.starts_with("bh-"));
    }

    #[test]
    fn test_uuid_and_mac_format() {
        let u = generate_uuid_v4();
        assert_eq!(u.len(), 36);
        let mac = generate_mac_address();
        assert!(mac.starts_with("58:9c:fc:"));
        assert_eq!(mac.len(), 17);
    }
}
