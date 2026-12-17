# BH — bhyve Virtual Machine Manager

A native graphical desktop application written in Rust and GTK4 for creating, organizing, and running `bhyve` virtual machines on MidnightBSD and FreeBSD, modeled after VirtualBox and VMware Workstation.

## Features

### Virtual Machine Lifecycle
- **Create** new virtual machines from tailored OS templates with custom vCPU, RAM, disk size, controller, display resolution, ISO media, and networking options.
- **Start / Shutdown / Force Off / Reset**:
  - **Start** boots the VM via `bhyve` with UEFI GOP framebuffer and automatically attaches the built-in graphical display.
  - **Shutdown** sends an ACPI power-button signal (`SIGTERM`) for clean guest OS shutdown.
  - **Force Off** terminates and destroys the VMM instance (`bhyvectl --force-poweroff --destroy`).
  - **Reset** issues a hard reset (`bhyvectl --force-reset`).
  - **Automatic Reboot Handling**: When a guest initiates a reboot (`bhyve` exit code `0`), `bh` automatically restarts `bhyve` and reconnects the display.
- **Copy (Clone)**: Creates an independent clone with a new UUID, randomized BSD OUI MAC address (`58:9c:fc:xx:xx:xx`), free VNC port, copied UEFI NVRAM (`UEFI_VARS.fd`), and sparse-aware disk copy with live progress reporting.
- **Delete**: Safely stops/destroys the VM if active and lets you choose whether to also remove the virtual disk and NVRAM files.
- **Edit Settings**: Modify hardware configuration, ISOs, networking, firmware mode, VNC endpoint, and custom extra `bhyve` arguments.

### Built-in OS Profiles

| OS | Default vCPU / RAM / Disk | Disk Bus | NIC | Clock | Notes |
| --- | --- | --- | --- | --- | --- |
| **Windows** | 4 vCPU / 4 GiB / 64 GiB | `ahci-hd` | `e1000` | Local time | Uses 1-socket multi-core topology (`sockets=1,cores=N`), Intel HDA audio, xHCI tablet, UEFI CODE+VARS, and supports a secondary CD-ROM (e.g., `virtio-win.iso`). |
| **Linux** | 2 vCPU / 2 GiB / 32 GiB | `virtio-blk` | `virtio-net` | UTC (`-u`) | Per-VM `UEFI_VARS.fd` preserves GRUB / `systemd-boot` EFI boot entries across reboots. Includes `virtio-rnd` and HDA audio. |
| **MidnightBSD** | 2 vCPU / 2 GiB / 32 GiB | `virtio-blk` | `virtio-net` | UTC (`-u`) | UEFI GOP framebuffer, `virtio-rnd`, xHCI tablet, and `COM1` serial console log capture. |
| **FreeBSD** | 2 vCPU / 2 GiB / 32 GiB | `virtio-blk` | `virtio-net` | UTC (`-u`) | UEFI GOP framebuffer, `virtio-rnd`, xHCI tablet, and `COM1` serial console log capture. |
| **DragonFly BSD** | 2 vCPU / 2 GiB / 32 GiB | `ahci-hd` | `virtio-net` | UTC (`-u`) | AHCI SATA (recommended for DragonFly UEFI & HAMMER2), UEFI GOP framebuffer, xHCI tablet, and `COM1` serial console. |
| **OpenBSD** | 2 vCPU / 2 GiB / 32 GiB | `virtio-blk` | `virtio-net` | UTC (`-u`) | Uses `fbuf vga=off` for UEFI GOP, VirtIO disk (`sd0`), VirtIO network (`vio0`), `virtio-rnd`, and `com0` serial console. |
| **NetBSD** | 2 vCPU / 2 GiB / 32 GiB | `virtio-blk` | `virtio-net` | UTC (`-u`) | VirtIO disk (`ld0`), VirtIO network (`vioif0`), `virtio-rnd`, UEFI GOP framebuffer, and `com0` serial console. |
| **OpenIndiana** | 2 vCPU / 4 GiB min / 40 GiB | `ahci-hd` | `virtio-net` | UTC (`-u`) | Minimum 4 GiB RAM enforced; uses `fbuf vga=off` for UEFI GOP (inside OpenIndiana, override video via `vgapci` (`update_drv -a -i '"pcifb5d,40fb"' vgapci`) or the `vmware`/`scfb` Xorg driver). |
| **ArcaOS** | 2 vCPU / 2 GiB / 20 GiB | `ahci-hd` | `e1000` | Local time | Requires **ArcaOS 5.0.6+** to work with `fbuf vga=off` (prevents legacy VGA register probing). Uses AHCI (`OS2AHCI`), Intel `e1000`, Intel HDA (`UNIAUD`), and xHCI tablet. |

### Embedded Graphical VM Display
- **Pure-Rust RFB 3.8 (VNC) Client** rendered directly inside the GTK4 main window — no external VNC viewer required.
- Supports `Raw`, `Zlib`, `CopyRect`, and dynamic `DesktopSize` / `ExtendedDesktopSize` resolution changes as guests transition from UEFI GOP to OS graphics drivers.
- Full keyboard, mouse, and scroll wheel passthrough (paired with `xhci,tablet` for seamless absolute cursor positioning).
- Display controls:
  - **Ctrl+Alt+Del** button and **Keys** menu (`Ctrl+Alt+F1..F3`, `Alt+F4`, `Super`).
  - **Scale to Fit** toggle (smooth bilinear scaling vs. 1:1 native scrollable view).
  - **Screenshot** export to PNG.
  - **Pop Out** detachable standalone VM window (view multiple running VMs simultaneously) and **Fullscreen** toggle.

### Overview & Console Tabs
- **Overview**: Hardware summary, live sparse disk usage (`allocated / virtual`), inline **Mount ISO** / **Eject** buttons for primary and secondary CD-ROM drives, and a copyable preview of the generated `/usr/sbin/bhyve` command.
- **Console & Logs**: Real-time `COM1` serial output and `bhyve` hypervisor logs with Copy and Clear actions.

## Prerequisites

### Host OS & Hypervisor
- MidnightBSD or FreeBSD on x86_64 with hardware virtualization (Intel VT-x or AMD-V)
- `/usr/sbin/bhyve` and `/usr/sbin/bhyvectl`
- `vmm` kernel module loaded:
  ```sh
  kldload vmm
  ```
  (To load automatically at boot, add `vmm_load="YES"` to `/boot/loader.conf`.)
- UEFI firmware installed under `/usr/local/share/uefi-firmware/`:
  - `BHYVE_UEFI_CODE.fd` and `BHYVE_UEFI_VARS.fd` (recommended, from `edk2-bhyve`), or
  - `BHYVE_UEFI.fd`

### Build Dependencies
- Rust toolchain (`rustc`, `cargo`)
- GTK 4 (`gtk4 >= 4.12`) and `pkg-config`

On MidnightBSD (`mport`):
```sh
mport install rust gtk4 pkgconf edk2-bhyve
```

On FreeBSD (`pkg`):
```sh
pkg install rust gtk4 pkgconf edk2-bhyve
```

### Privileges
Running `bhyve`, `bhyvectl`, `kldload`, and `ifconfig` requires root privileges. Either run `bh` as `root`, or configure passwordless `doas` / `sudo` for those commands (when run as a non-root user, `bh` automatically detects `/usr/bin/doas` or `/usr/local/bin/sudo`).

Example `/usr/local/etc/doas.conf` snippet:
```conf
permit nopass youruser cmd /usr/sbin/bhyve
permit nopass youruser cmd /usr/sbin/bhyvectl
permit nopass youruser cmd /sbin/ifconfig
permit nopass youruser cmd /sbin/kldload
permit nopass youruser cmd /bin/kill
```

### Optional: Bridged Networking
To give VMs direct LAN access via **Bridged TAP**, create a host bridge (e.g. `bridge0`) with your host Ethernet interface:
```sh
ifconfig bridge0 create
ifconfig bridge0 addm em0 up
```
`bh` automatically detects existing `bridge*` interfaces and creates/destroys per-VM `tap` members on start and stop.

## Building

### Release Build (Recommended)
```sh
cargo build --release
```
The compiled binary will be placed at `target/release/bh`.

### Debug Build
```sh
cargo build
```

### Running Tests
```sh
cargo test
```

### Installing Desktop Entry & Icons
```sh
install -m 755 target/release/bh /usr/local/bin/bh
install -d /usr/local/share/applications
install -m 644 data/org.midnightbsd.bh.desktop /usr/local/share/applications/
for sz in 48x48 64x64 128x128 256x256 512x512; do
    install -d /usr/local/share/icons/hicolor/${sz}/apps
    install -m 644 data/icons/hicolor/${sz}/apps/org.midnightbsd.bh.png \
        /usr/local/share/icons/hicolor/${sz}/apps/
done
gtk-update-icon-cache -f /usr/local/share/icons/hicolor
```
For a per-user install, copy them to `~/.local/share/applications/` and `~/.local/share/icons/hicolor/<size>/apps/` instead.

## Running

```sh
./target/release/bh
```
Or via Cargo:
```sh
cargo run --release
```

### VM Storage Location
By default, VM configurations, sparse disk images, and UEFI NVRAM files are stored in:
- `$XDG_DATA_HOME/bh/vms` (typically `~/.local/share/bh/vms`)
- `/var/db/bh/vms` if no home/data directory is set

Override the storage directory with the `BH_VM_DIR` environment variable:
```sh
BH_VM_DIR=/zroot/vms ./target/release/bh
```

Each VM is stored in its own directory:
```text
<BH_VM_DIR>/
  bh-midnightbsd-a1b2c3d4/
    config.json      # VM hardware and display configuration
    disk0.img        # Sparse raw virtual disk image
    UEFI_VARS.fd     # Per-VM writable UEFI NVRAM variables
```

## Project Architecture

- `src/main.rs` — GTK4 application bootstrap
- `src/model.rs` — VM configuration, OS types, device enums, UUID/MAC/name generators
- `src/profiles.rs` — Hardware presets for Windows, Linux, MidnightBSD, FreeBSD, DragonFly BSD, OpenBSD, NetBSD, OpenIndiana, and ArcaOS
- `src/storage.rs` — JSON persistence, sparse disk creation, sparse-aware cloning, and VNC port allocation
- `src/bhyve.rs` — `bhyve`/`bhyvectl` command builder, supervisor loop, reboot handling, TAP/bridge management, and log capture
- `src/vnc/client.rs` — Pure-Rust RFB 3.8 client (`Raw`, `Zlib`, `CopyRect`, `DesktopSize`) and PNG screenshot encoder
- `src/vnc/widget.rs` — Interactive GTK4 `DrawingArea` VM display with keyboard, mouse, scroll, and scaling
- `src/ui/` — GTK4 main window (`window.rs`), New VM dialog (`create_dialog.rs`), Settings dialog (`settings_dialog.rs`), Clone dialog (`clone_dialog.rs`), detachable display window (`display_window.rs`), and stylesheet (`style.css`)

## License

Licensed under the 2-Clause BSD License. See [LICENSE](LICENSE) for details.
