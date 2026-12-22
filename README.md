# ROG Control

Rust application ([gpui-kit](https://github.com/longbridge/gpui-kit), rendered on the GPU)
+ root daemon for controlling ASUS hardware: ROG/TUF laptops
and desktop motherboards. It relies on standard Linux interfaces and enables only what
the machine really offers.

| | ROG Strix G713RM (laptop) | TUF GAMING X670E-PLUS WIFI (desktop) |
|---|---|---|
| Status | designed and used on it; current version to be re-verified | written from kernel and protocol documentation, not yet tested on hardware |
| Operating modes | ACPI `platform_profile` | CPU energy preference (EPP) |
| Fans | `asus_custom_fan_curve`, 8 points | Nuvoton `nct6775`, 4 points |
| CPU / Dynamic Boost limits | `asus-armoury` or `asus-nb-wmi` | not available |
| NVIDIA clock offsets, power limit | NVML (power limit depends on the GPU) | NVML |
| Aura | keyboard | motherboard LEDs and RGB/ARGB headers |
| Battery, MUX, brightness | yes | not present |

See [docs/HARDWARE_TESTS.md](docs/HARDWARE_TESTS.md) for the checks to run on real hardware.

![ROG Control](docs/screenshot.png)

## Features

- **Home**
  - Armoury-Crate-style operating modes: Automatic, Silent, Performance, Turbo, Manual.
  - Live CPU/GPU, fan, memory, storage, battery and platform overview, with the
    history of the last three minutes.
- **Lighting**
  - Backlight brightness (0–3) via `/sys/class/leds/asus::kbd_backlight`.
  - **Aura RGB** via hidraw (`0b05:19b6`): static, breathe, stroboscopic, colour cycle,
    rainbow, comet, flash & dash, stars, rain, reactive, laser, wave; primary and
    secondary colour, speed and direction. Global effect only (this controller does
    not support the four zones independently).
  - Motherboard LEDs and RGB headers on desktop boards.
  - Animated preview; only the settings an effect really uses are shown.
- **Fans**
  - RPM and temperature for CPU and GPU.
  - Custom curve per fan (8 points on laptops, 4 on desktop boards), edited by dragging
    its points or with the keyboard. Unsafe zones are marked and cannot be entered.
  - Ready-made curves to start from.
  - Return to the BIOS automatic mode.
- **Performance**
  - CPU PPT limits (SPL/SPPT/FPPT) through ASUS WMI.
  - NVIDIA thermal target, Dynamic Boost and clock offsets; power limit on desktop
    GPUs (NVML).
  - **Manual mode** with separate AC/battery profiles (fan curves, PPT, NVIDIA limits),
    applied automatically when the power source changes.
  - CPU Boost (amd-pstate).
- **Battery**
  - Percentage, status and power draw in watts, with its history.
  - **Persistent charge limit** (20–100%): restored by the daemon at every boot.
- **GPU and display**
  - Ultimate / Standard / Eco / Optimized modes (mux + dGPU disable).
  - Panel brightness.
  - Panel Overdrive.
  - Refresh rate, and optionally a **reduced one on battery and the maximum on AC**
    (X11, while the application is open).
- **System**
  - Boot sound; touchpad and Windows-key toggles (X11).
  - Model, kernel, distro, uptime, load, governor.
  - All hwmon sensors, daemon status and restart.

## Architecture

```
┌────────────────────┐   JSON over Unix socket  ┌──────────────────────────┐
│  rog-control (GUI) │ ───────────────────────► │ rog-control-daemon (root)│
│  user, gpui-kit    │ ◄─────────────────────── │  sysfs / hwmon / hidraw  │
└────────────────────┘   /run/rog-control/...   └──────────────────────────┘
```

The GUI does not run as root. The daemon only exposes explicit, validated commands
(no arbitrary paths) on a socket restricted to the `rog-control` group.

Inside the daemon a single thread owns the hardware and the configuration: client
requests, power-source changes, resume from suspend and boot retries are handled
one at a time, so no request can observe or overwrite a half-applied state.
Every client gets its own thread with size and time limits.

The daemon is the root package, the interface is in `gui/`. The tests of the interface
draw the real window without a screen against a fake daemon; set `ROG_SCREENSHOTS` to a
folder to keep the images:

```bash
cargo test                    # daemon
cargo test -p rog-control-gui # interface
```

## Installation

Requirements: Rust 1.100 or newer, `systemd`, an X11/Wayland desktop environment and a
Vulkan driver. On Ubuntu and Debian the libraries needed to build the interface are:

```bash
sudo apt install gcc g++ clang pkg-config libfontconfig-dev libwayland-dev \
    libxkbcommon-x11-dev libx11-xcb-dev libssl-dev libzstd-dev libvulkan1
```

```bash
cd rog-control
./install.sh
```

The script builds the project, installs the binaries in `/usr/local/bin`, the
`rog-control-daemon.service` unit, the desktop entry and the icon, creates the
`rog-control` group, adds your user to it and (re)starts the daemon.

**Log out and back in after the first installation**, otherwise your session does
not have the new group yet and the GUI cannot reach the daemon.

GUI and daemon must be the same version: run `./install.sh` again to upgrade both.

Start the GUI manually:

```bash
rog-control
```

## Modes

| Operating mode | Effect |
|---|---|
| Automatic | the system decides: the daemon does not impose a profile |
| Silent / Performance / Turbo | holds the quiet / balanced / performance profile |
| Manual | performance profile plus your curves and limits, separate for AC and battery |

| GPU mode | Effect |
|---|---|
| Ultimate | display driven by the dGPU (reboot) |
| Standard | hybrid; the dGPU power policy is left to the system |
| Optimized | hybrid; the daemon lets the dGPU power off whenever it is idle |
| Eco | dGPU disabled (reboot) |

After switching from Optimized to Standard the previous power policy comes back at the
next boot.

## Security

- The daemon runs as root but does not accept arbitrary paths: every command is
  typed and validated.
- The socket is `0660 root:rog-control`. If the group does not exist the daemon
  refuses to start instead of opening the socket to everyone.
- Requests are limited to 64 KB, 2 seconds and 16 simultaneous clients.
- The systemd unit is sandboxed: read-only system, no network, no access to home
  directories, only the two capabilities it needs.
- dGPU/mux changes always require confirmation in the GUI and a reboot.

## Per-model profiles

PPT and GPU limits are **device-specific**. ROG Control detects the model from DMI:

- **ROG Strix G713RM** has a built-in profile with the official Armoury Crate ranges:
  - SPL 28–90 W, SPPT 28–100 W, FPPT 28–125 W
  - GPU thermal target 75–87 °C, Dynamic Boost 5–25 W
  - Base clock offset 0–200 MHz, memory clock offset 0–300 MHz
- Other ASUS ROG models use a **generic profile**. PPT ranges are read from
  `asus-armoury` when the firmware exposes them; GPU limits use the ranges
  enforced by the kernel.
- On other models CPU limits stay disabled when the firmware does not declare its
  ranges: a value that is right for one laptop can be wrong for another.
- `fan_labels` in `device.json` names the fans by number, for example
  `"fan_labels": { "2": "CPU" }`. Useful on desktop boards, where the chip does not
  know what is plugged into each header.
- You can override the limits per model with `/etc/rog-control/device.json`
  (see `packaging/device.json.example`). The active profile and its source
  (`builtin`, `generic`, `config`) are shown in the UI.

Example:

```json
{
  "profile": "ROG Strix G713RM",
  "ppt_spl": { "min": 28, "max": 90 },
  "ppt_sppt": { "min": 28, "max": 100 },
  "ppt_fppt": { "min": 28, "max": 125 },
  "fppt_supported": true,
  "gpu_temp": { "min": 75, "max": 87 },
  "gpu_boost": { "min": 5, "max": 25 },
  "gpu_base": { "min": 0, "max": 200 },
  "gpu_mem": { "min": 0, "max": 300 }
}
```

## Persistence

The daemon stores **only the values you choose** in
`/var/lib/rog-control/config.json`; anything you never changed stays under
firmware control. Saved values are applied again:

- when the daemon starts, with retries after 2, 5, 15 and 40 seconds for devices
  that are not ready yet;
- after resume from suspend;
- when switching between AC and battery (manual mode has one profile for each).

If another program changes the ACPI profile (Fn key, desktop power menu), that
choice is adopted as the active mode and manual limits are released. Changes made
within 10 seconds of a power-source change or a resume, or within 30 seconds of the
daemon starting, are considered automatic and are reverted.

Display and keyboard brightness are not stored: `systemd-backlight` already
restores them and also knows about changes made with the Fn keys.

Files are written atomically and the previous version is kept as
`config.json.bak`. A damaged file is set aside as `config.json.corrupt` and the
backup is used. Configurations from version 1 are converted automatically.

## Technical notes

- The Aura effect cannot be read back from the controller (the 0x5e handshake
  returns invalid data). The last applied effect is therefore saved to
  `/var/lib/rog-control/aura.json`, shown by the GUI and reapplied by the daemon
  at startup and after resume.
- Aura packets are the same ones used by `asusctl`: `5d b3` (effect), `5d b5`
  (set), `5d b4` (apply), sent as 64-byte reports.
- The `asus-armoury` PPT attributes return `ENODEV` on this board, but SPL, SPPT
  and FPPT are writable through the legacy `asus-nb-wmi` attributes
  (`ppt_pl1_spl`, `ppt_pl2_sppt`, `ppt_fppt`). APU SPPT is exposed read-only and
  rejects writes with `ENODEV`.
- Fan curves use `pwmN_enable=1` (custom) / `2` (BIOS auto), with 8 increasing
  temperature/PWM points. Manual profiles are stored in
  `/var/lib/rog-control/config.json`.
- The charge limit is stored in the same config and restored when the daemon starts.
- Fan curves are refused when they are unsafe: at least 20% at 80 °C and 40% at 90 °C.
  On desktop boards no point can go below 20%, because a header may power a pump, and
  the critical point set by the BIOS is never changed. "Auto" restores the BIOS curve.
- A suspended NVIDIA GPU is never woken up to read its sensors. When the GPU is allowed
  to sleep it is read every 20 seconds and the NVML session is closed in between. With
  active clock offsets or a power limit the session stays open, because the driver
  forgets them when the last client disconnects.
- Desktop Aura effects are stored in the controller itself, so the daemon does not
  rewrite them at every boot.
- `rog-control-daemon --probe` prints everything that is detected, without changing
  any setting.
- NVIDIA clock offsets are applied through NVML (`libnvidia-ml`), so they do not
  require Coolbits or an X11 session. They reset on driver reload and are
  reapplied by the daemon from `/var/lib/rog-control/config.json`.
- GPU MUX values follow the kernel ABI: `gpu_mux_mode=0` is **Ultimate**
  (dGPU only), `1` is **Hybrid/Optimus**. Eco sets `dgpu_disable=1` and
  Hybrid mode. Changes require a reboot.
- Touchpad, Windows key and refresh rate are desktop features: they use
  `xinput`, `xmodmap` and `xrandr`, so they are hidden in a Wayland session.

## Uninstall

```bash
sudo systemctl disable --now rog-control-daemon.service
sudo rm -f /etc/systemd/system/rog-control-daemon.service \
           /usr/local/bin/rog-control /usr/local/bin/rog-control-daemon \
           /usr/share/applications/rog-control.desktop
sudo rm -f /usr/share/icons/hicolor/*/apps/rog-control.png
sudo rm -rf /var/lib/rog-control
sudo systemctl daemon-reload
```

## Credits

- [gpui-kit](https://github.com/longbridge/gpui-kit) (Apache-2.0), the interface toolkit.
- **Archivo Black** font, SIL Open Font License 1.1 (`assets/OFL.txt`).
- **Inter** font, SIL Open Font License 1.1 (`assets/OFL-Inter.txt`), reduced to three
  weights with fixed-width digits by `assets/make-fonts.py`.
- The dark palette follows [OpenCode](https://github.com/anomalyco/opencode) (MIT).
- Aura packet layout documented by the [asusctl](https://gitlab.com/asus-linux/asusctl) project (MPL-2.0).
