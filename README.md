# AlienRGB Rust v0.1.0

Lightweight, standalone Windows desktop utility written in Rust to control **Alienware AW-ELC (`0x187C:0x0550`)** RGB lighting and **Dell/Alienware WMI (`AWCCWmiMethodFunction`)** fan curves — built as a clean, zero-bloat alternative to Alienware Command Center (AWCC).

## Features

- **Hardware RGB Studio (`STUDIO`):**
  - Supports **Static**, **Pulse**, **Morph**, **Spectrum**, **Wave**, **Multi-Stop Gradient** (2–4 stops, Spatial or Flowing), and **Hardware Off**.
  - **FW `v1.1.12` Smooth & Safe Engine:** Uses `25 ms`/packet live dirty-zone `0x27` streaming (**10 FPS** across 4 zones / **15 FPS** across 2 zones, zero double-sleep) for per-zone effects, and **`15 ms` (`0x000F`, ~66 FPS)** native single-pair hardware interpolation for unified / **Hardware-Only Sync Mode** animations.
  - Automatic ELC zone discovery (`0x20 0x02`) supporting both 2-zone and 4-zone Alienware Aurora chassis (`Power Button`, `Front Small Ring`, `Front Mesh Ring`, `Side ALIENWARE Logo`) with customizable zone names, per-zone toggles, and a **Zone Scanner**.
  - Live interactive **3D Aurora Chassis Hologram** (`ISO`, `FRONT`, `SIDE`, and `INTERIOR` angles).
  - Volatile updates by default, with opt-in persistent save (`0x0061` + safe non-looping `0x005C` rebind) and safe `Reset Lighting` default recovery.
- **Custom Fan Control (`FANS`):**
  - Native Windows COM WMI integration (`root\WMI` -> `AWCCWmiMethodFunction`) with **BIOS Auto safety reset** on quit or repeated sensor failure.
  - Built-in profiles (**`Quiet`**, **`Balanced`**, **`Performance`**, **`Max Cool`**) plus custom/imported profiles, interactive drag-and-drop curve editor, hysteresis smoothing, response delay, fan calibration (**`Calibrate Fans`**), and per-channel `100%` spin tests.
  - Real NVIDIA GPU die temperature polling via **`nvml-wrapper`** alongside motherboard WMI sensors (`CPU`, `Ambient`, `Chassis`).
- **System & Quality-of-Life (`SYSTEM` / `SETTINGS`):**
  - Startup model auto-detection via WMI `Win32_ComputerSystem`.
  - Five UI themes (**Ember Dark**, **Obsidian Neon**, **Transparent Glass**, **Clean Light**, **Crimson Core**) and interface scaling (`85%`–`130%`).
  - System tray minimize-on-close, Windows logon task registration, profile export/import (`presets.toml`), optional AWCC Windows service toggle, and **zero flashing CMD windows**.

## Tested Hardware

| Model | RGB Controller | Fan & Thermal Control | Status |
| :--- | :--- | :--- | :--- |
| **Alienware Aurora R12** | AW-ELC (`0x187C:0x0550`, 2-Zone & 4-Zone Lunar Light) | `AWCCWmiMethodFunction` (Top Fan + Front Fan + Motherboard Sensors) + NVIDIA NVML | **Verified** |
| **Other Alienware Aurora / Dell G-Series** | Compatible `0x187C:0x0550` controllers (zone count auto-queried) | `AWCCWmiMethodFunction` (auto-detected fans & sensors) | **Detected (Best-Effort)** |

## Requirements

- **OS:** Windows 10 or Windows 11 (64-bit).
- **Privileges:** Administrator elevation (embedded `requireAdministrator` manifest in release builds) is required for Dell/Alienware ACPI/WMI fan speed writes and Windows service/startup control.
- **Conflicting Software:** Close Alienware Command Center (AWCC) or third-party AlienFX apps if lighting flickers or device access is blocked. You can toggle the AWCC Windows service directly inside **Settings -> Hardware**.

> [!NOTE]
> **Windows Defender / SmartScreen Note:** Because release binaries are unsigned, request Administrator privileges for WMI hardware access, and communicate directly with USB HID / WMI fan endpoints, Windows Defender or third-party antivirus software may display an initial SmartScreen warning or false-positive heuristic alert. You can inspect the entire Rust source tree and compile the binary yourself below.

## Build from Source

### Prerequisites
- [Rust toolchain](https://rustup.rs/) (`rustc` and `cargo`, MSVC target `x86_64-pc-windows-msvc`)
- Visual Studio 2022 Build Tools (Desktop development with C++)

### Build Steps
```powershell
git clone https://github.com/TheMrStache/AlienRGB-Rust.git
cd AlienRGB-Rust
cargo test
cargo build --release
```

The standalone executable will be generated at:
```text
target\release\alienrgb-rust.exe
```

## CLI Commands

```text
alienrgb-rust                      Launch Studio GUI (minimizes to tray on close)
alienrgb-rust --minimized          Launch minimized to system tray
alienrgb-rust set all #00F5FF      Set all enabled zones to a color
alienrgb-rust off                  Hardware dim all zones off
alienrgb-rust preset Cyberpunk     Apply a saved preset from presets.toml
alienrgb-rust --scan               Read-only HID device scan
alienrgb-rust --fan-scan           Read-only WMI fan & sensor scan (Admin)
```

## Attribution & Credits

Hardware protocol behavior for the Alienware AW-ELC (`0x187C:0x0550`) USB HID lighting controller and `AWCCWmiMethodFunction` fan/thermal interface was informed by the open-source research in:

- **[T-Troll/alien-tools](https://github.com/T-Troll/alien-tools)** — MIT License

## Disclaimer

This is an independent, unofficial open-source project and is not affiliated with, endorsed by, or supported by Dell Inc. or Alienware. All product names, logos, and brands are property of their respective owners. This software communicates directly with USB HID and ACPI/WMI hardware interfaces and is provided "as is" under the MIT License; use at your own risk.

## License

Released under the [MIT License](LICENSE).
