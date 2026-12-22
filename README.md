# Vitals

A native monitor for CPU, memory, disk, network, GPU, VRAM and LM Studio, for Windows and Linux. Built with
Rust and [GPUI](https://gpui.rs).

![Vitals showing the last 24 hours, with the busiest programs at a chosen moment](screenshot.png)

There is no installer. [Build it](#build), then run `vitals`. It doesn't need admin rights.

## What it does

- **Live charts and a week of history.** Switch between Live, 1h, 24h and 7d at the top. On the longer
  ranges the line is the average and the shaded area reaches up to the peaks.
- **What caused this spike?** Click any point on a chart to see which programs were busiest then.
- **Alerts** as system notifications, each with its own switch and limit.
- **LM Studio**: speed, context use, a comparison of your models, reply speed by prompt length, and
  buttons to load and unload models.
- **Compact strip**: the main numbers in a small window that stays on top.
- **Inside WSL** (Windows): click `vmmemWSL` in the process list to see the Linux programs and the file cache.
- **Tray icon**: closing the window keeps Vitals running. Right-click the icon to quit.

## Controls

| Key | Action |
|---|---|
| `L` `H` `D` `W` | Show live readings, the last hour, day or week |
| `1` `2` `3` | Update every 0.5, 1 or 2 seconds |
| `Space` | Pause or resume |
| `T` | Keep the window on top (Windows) |
| `K` | Swap to the compact strip |
| `S` | Settings |
| `C` `M` `G` `V` | Sort processes by CPU, memory, GPU or VRAM |
| `Esc` | Close the settings, or go back to live processes |

Hover a chart to read its values. The layout goes from four columns to two to one as the window narrows.
`vitals --dump` prints one reading as text (on Windows, add `| more`), and `--tray` starts without a window.

## Alerts

Change these under **Settings**. A limit has to be passed for several seconds before it alerts, and the
same alert stays quiet for 30 minutes.

| Alert | Limit at first |
|---|---|
| Reserved memory: what programs asked for, including the page file. On Linux, RAM and swap in use | 95% |
| A model that spills out of VRAM into system RAM | 1 GB |
| GPU temperature | 85 °C |
| Free drive space | 20 GB |
| RAM, CPU for a minute, VRAM | Off |

A drive smaller than the space limit alerts at 10% free instead.

## LM Studio

Vitals connects to LM Studio's local server on port 1234. Set `VITALS_LMS_PORT` to use another port.

- **Token speeds, context use and requests** come from `lms log stream --source runtime`, which Vitals
  runs in the background while a model is loaded. That helper uses about 210 MB of RAM. Click
  **Token stats** to turn it off.
- With that source, the `lms` tool leaves out prompt and reply text, so Vitals never receives it.
- Requests are only recorded while Vitals runs. **First token** is the time spent reading the prompt.
  **Prompt tok** counts only tokens that were not already cached, while the speed chart uses the whole
  prompt length.
- Speeds in the model comparison are medians.

## What is stored

Everything stays on this computer, in `%LOCALAPPDATA%\Vitals` or `~/.local/share/vitals`. Delete the folder
to start afresh. Set `VITALS_DATA_DIR` to use another one.

| File | Contents |
|---|---|
| `settings.json` | Your settings |
| `history\` | A week of readings, about 10 MB, with the names of the busiest programs |
| `requests.jsonl` | Model names, token counts and speeds of the last few thousand requests. Never any text |

**Start with Windows** adds a `Vitals` entry under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
**Start at login** on Linux adds `~/.config/autostart/vitals.desktop`.

## Good to know

- Only one graphics card is shown.
- Processes with the same name are added together. Memory is what only they use, without shared parts.
- Network counts physical adapters only, since VPN and virtual traffic passes through them as well. The
  system doesn't say which program used the network.

On Windows:

- GPU and VRAM totals need an NVIDIA card.
- CPU temperature is missing because Windows only exposes it through a kernel driver.
- The WSL breakdown runs a small command in each running distribution while it is open, which keeps WSL
  awake.

## Linux

Made for CachyOS with KDE Plasma on Wayland. Other distributions and desktops should work too.

- **NVIDIA** and **AMD** graphics are supported, AMD through the `amdgpu` driver. An NVIDIA card is shown first,
  then the AMD card with the most memory of its own.
- **AMD APUs** use the computer's RAM for graphics. The GPU memory card counts the part set aside at boot
  and the RAM they borrow as one, because models run equally fast in both. The spill alert doesn't apply.
- GPU use per program on AMD covers your own programs. The system hides those of other users.
- The compact strip sits in the bottom right corner. On GNOME, which has no support for such panels, it is
  an ordinary small window.
- Wayland doesn't let programs keep their own window on top. Your desktop may offer it in the title bar's
  menu.
- Without a tray, closing the window quits Vitals. GNOME needs an extension for tray icons.

## How the code is organised

| Folder | Contents |
|---|---|
| `src/core` | Readings, history, alert rules and comparisons. `ports.rs` lists what it needs from outside |
| `src/adapters` | Windows, Linux with AMD, NVIDIA, LM Studio and files, each fitting one of those ports |
| `src/ui` | The GPUI windows |
| `src/main.rs` | Connects them |

Dependencies only point inwards, towards the core. Where speed mattered more than that model, a comment
starting with `PERF` says why.

## Build

Needs Rust 1.100 or newer.

```
cargo build --release
```

**Windows** also needs the Visual Studio C++ tools and the Windows SDK. If linking fails with `LNK1104: cannot open file`, the project path is too long for the linker. Move the
project somewhere shorter, or set `CARGO_TARGET_DIR` to a short folder.

**Linux** also needs a few packages. On CachyOS and Arch:

```bash
sudo pacman -S --needed base-devel rust wayland libxkbcommon libxkbcommon-x11 libxcb fontconfig vulkan-icd-loader
```

To get it into the application menu with its icon:

```bash
install -Dm755 target/release/vitals ~/.local/bin/vitals
install -Dm644 packaging/vitals.desktop -t ~/.local/share/applications
install -Dm644 packaging/vitals.svg -t ~/.local/share/icons/hicolor/scalable/apps
```
