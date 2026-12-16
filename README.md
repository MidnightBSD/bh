# BH — bhyve Virtual Machine Manager

A native graphical desktop application written in Rust and GTK4 for managing `bhyve` virtual machines on MidnightBSD and FreeBSD, inspired by VirtualBox and VMware Workstation.

## Features

- **Full VM Lifecycle Management**: Create, delete (with option to keep or remove disk images), clone/copy (sparse-aware disk cloning with live progress), edit settings, start, graceful ACPI shutdown, force power off, and hard reset.
- **OS Profiles**: Tailored hardware presets for:
  - **Windows** (`ahci-hd`, `e1000`, local-time RTC, 1-socket multi-core topology, UEFI GOP + per-VM NVRAM, xHCI USB tablet, Intel HDA audio, plus optional secondary CD-ROM for `virtio-win.iso`)
  - **Linux** (`virtio-blk`, `virtio-net`, `virtio-rnd`, UTC RTC, UEFI CODE+VARS NVRAM for persistent GRUB/systemd-boot entries)
  - **MidnightBSD** (`virtio-blk`, `virtio-net`, `virtio-rnd`, UTC RTC, UEFI GOP + COM1 serial console)
  - **FreeBSD** (`virtio-blk`, `virtio-net`, `virtio-rnd`, UTC RTC, UEFI GOP + COM1 serial console)
- **Built-in Graphical VM Display**:
  - Pure-Rust RFB 3.8 (VNC) client rendered directly inside the GTK4 application window (`Raw`, `Zlib`, `CopyRect`, and dynamic `DesktopSize` GOP resolution changes).
  - Keyboard, mouse, scroll wheel, `Ctrl+Alt+Del`, TTY key combos, Scale-to-Fit / 1:1 native toggle, PNG screenshots, Fullscreen mode, and detachable **Pop-Out** VM windows.
  - Automatic display connection on boot and automatic reconnection across guest reboots (`bhyve` exit code `0`).
- **Overview & Console Tabs**:
  - Live sparse disk allocation usage, inline ISO mount/eject controls, copyable generated `bhyve` command preview, and live `COM1` serial + hypervisor logs.

## Requirements

- MidnightBSD or FreeBSD with `bhyve` and `bhyvectl` (`/usr/sbin/bhyve`, `/usr/sbin/bhyvectl`)
- `vmm` kernel module (`kldload vmm`)
- UEFI firmware (`edk2-bhyve` / `/usr/local/share/uefi-firmware/BHYVE_UEFI*.fd`)
- GTK 4 (`gtk4`) and Rust toolchain (`cargo`, `rustc`)
- Root privileges (or passwordless `doas`/`sudo` configured for `bhyve`, `bhyvectl`, `ifconfig`, and `kldload`)

## Building & Running

```sh
cargo build --release
./target/release/bh
```

By default, VM configurations and disk images are stored in `$XDG_DATA_HOME/bh/vms` (usually `~/.local/share/bh/vms`). Override with `BH_VM_DIR=/path/to/vms`.
