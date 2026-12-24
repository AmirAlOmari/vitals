# Vitals

A native monitor for CPU, memory, disk, network, GPU, VRAM and LM Studio, for Windows and Linux, in a window or
in the terminal. Built with Rust, [GPUI](https://gpui.rs) and [Ratatui](https://ratatui.rs).

![Vitals on Windows, showing live readings and the busiest programs](docs/live.png)

**Download the latest version** for
[Windows](https://github.com/AmirAlOmari/vitals/releases/latest/download/vitals-windows-x64.zip) or
[Linux](https://github.com/AmirAlOmari/vitals/releases/latest/download/vitals-linux-x64.tar.gz), or [build it](#build).
There is no installer: unpack it, then run `vitals` for the window or `vitals-tui` for the
[terminal version](#in-the-terminal). It doesn't need admin rights. The
[CPU temperature on Windows](#temperatures) is optional and does.

Every change to `main` becomes a [release](https://github.com/AmirAlOmari/vitals/releases), and the
[changelog](CHANGELOG.md) says what's new. The programs aren't
signed, so Windows may warn you the first time you start one.

## What it does

- **Live charts and a year of history.** Switch between Live, 1h, 24h, 7d, 30d and 1y at the top. On the longer
  ranges the line is the average and the shaded area reaches up to the peaks.
- **Any time in between.** Drag across a chart to zoom in, down to five minutes. All charts follow. The arrows at the
  top move back and forward, and `×` returns to the present.
- **Every number over time.** Click a number, like a temperature, a processor core, the clock, free drive space or
  LM Studio's reply speed, to see it in the card's chart, live or up to a year back. Click it again to go back.
- **What caused this spike?** Click any point on a chart to see which programs were busiest then.
- **Temperatures** of everything that has a sensor, with a chart, the highest and the maker's limit. Switch
  the process list to **Temperatures** to see them.
- **Alerts** as system notifications, each with its own switch and limit. Past ones are kept in a list and marked on
  the charts. Click one to see that moment.
- **Programs** by CPU, memory, GPU, VRAM, or what they read and write (I/O). Press `F` to find one by name.
- **Export** of the history [as CSV](#export).
- **LM Studio**: speed, context use, a comparison of your models, reply speed by prompt length, and
  buttons to load and unload models.
- **Compact strip**: the main numbers in a small window that stays on top.
- **Inside WSL** (Windows): click `vmmemWSL` in the process list to see the Linux programs and the file cache.
- **Tray icon**: closing the window keeps Vitals running. Right-click the icon to quit.

## Screenshots

On Windows, the LM Studio numbers and the history are sample data. The rest are real readings.

**Zoomed in on three weeks**, with the CPU's temperature, the free space of a drive, the programs that caused a peak, and
reply speed by prompt length:

![Charts of three weeks, with the busiest programs at a chosen moment](docs/history.png)

**Linux**, on KDE Plasma with an AMD APU:

![Vitals on Linux with an AMD APU](docs/linux.png)

**Temperatures**, and the **settings** with a limit for each alert:

<img src="docs/temperatures.png" width="55%" alt="A temperature over the last 24 hours, above the list with the highest and the limit of each"> <img src="docs/settings.png" width="35%" alt="Settings with a switch and limit for each alert">

**Compact strip**, which stays on top of other windows:

![The compact strip with CPU, memory, GPU, VRAM and reply speed](docs/strip.png)

## Controls

| Key | Action |
|---|---|
| `L` `H` `D` `W` `O` `Y` | Show live readings, the last hour, day, week, 30 days or year |
| `+` `-` | Zoom in on the point under the mouse, or out |
| `,` `.` or `←` `→` | Go back or forward by half of the time shown |
| `1` `2` `3` | Update every 0.5, 1 or 2 seconds |
| `Space` | Pause or resume |
| `T` | Keep the window on top (Windows) |
| `K` | Swap to the compact strip |
| `S` | Settings |
| `C` `M` `G` `V` `I` | Sort processes by CPU, memory, GPU, VRAM or I/O |
| `F` or `/` | Find a program by name. `Enter` keeps what was found, `Esc` shows all again |
| `A` | Past alerts |
| `Esc` | Close the settings, go back to live processes, show all of them, then return to the present |

Hover a chart to read its values, and click a number to see it over time. The layout goes from four columns to two to one as the window narrows.
`vitals --dump` prints one reading as text (on Windows, add `| more`), and `--tray` starts without a window.
`--version` prints the version.

## In the terminal

`vitals-tui` shows the same charts, history, temperatures, alerts and LM Studio numbers. It is one small file that
needs no desktop, so it also works over SSH. In the picture, the history and LM Studio
numbers are sample data.

![The terminal version zoomed in on two weeks, with the busiest programs at a chosen moment](docs/terminal.png)

The letters, numbers and signs above do the same here, except `T` and `K`. These are new or different:

| Key | Action |
|---|---|
| `←` `→` | Choose a moment, to see its busiest programs or to zoom in on with `+`. `Shift` moves faster |
| `E` | Go to the next chart, at the same moment. Its title is highlighted |
| `N` `B` | Show the next or last number in that chart, like the temperature or the clock |
| `Tab` | Next list: processes, temperatures, alerts, requests, models, speed by length |
| `↑` `↓` | Select in the list |
| `Enter` | Load or unload the selected model, show the time of an alert, or open WSL in the process list |
| `?` | Show all keys |
| `Q` | Quit |

You can also click charts, lists, and the title of a card for its next number, and drag across a chart to zoom in. The layout adapts to the size, and 80 by 24 characters are enough for
everything.

- **Icons and smooth charts** need a [Nerd Font](https://www.nerdfonts.com). They are on by default on Linux and off on
  Windows. If you see boxes instead of icons, turn them off in the settings (`S`).
- **Alerts** appear at the bottom, together with the terminal's bell.
- **Both versions can run at once** and share their history and settings. The one that started first records.
  When it ends, the other takes over. A setting changed in one reaches the other when that starts again.

### Export

`vitals-tui` prints the history as CSV, for a spreadsheet or your own scripts:

```
vitals-tui --export 24h > vitals.csv
```

It takes `1h`, `24h` and `7d`, with a line every ten seconds, or `30d` and `1y`, with a line every five minutes. Each
number has a column for the average and one for the peak, with the unit in its name. The last columns name the busiest
programs. Times are in UTC.

## Alerts

Change these under **Settings**. A limit has to be passed for several seconds before it alerts, and the
same alert stays quiet for 30 minutes.

| Alert | Limit at first |
|---|---|
| Reserved memory: what programs asked for, including the page file. On Linux, RAM and swap in use | 95% |
| A model that spills out of VRAM into system RAM | 1 GB |
| Temperature of the CPU | 97 °C |
| Temperature of the GPU, and of its hot spot and memory | 85 °C and 105 °C |
| Temperature of a drive | 75 °C |
| Temperature of the RAM, and of anything else | 80 °C and 95 °C |
| Free drive space | 20 GB |
| RAM, CPU for a minute, VRAM | Off |

A drive smaller than the space limit alerts at 10% free instead. Temperature limits are only listed for parts
that report one. Many processors reach 95 or 100 °C under load by design, hence the high limit.

The latest 300 alerts are listed under **Alerts**, next to the processes. A small triangle at the top of a chart marks
when one of them happened.

## Temperatures

| | Windows | Linux |
|---|---|---|
| CPU | [Optional](#cpu-temperature-on-windows), AMD Ryzen and Intel | Yes |
| GPU | NVIDIA | NVIDIA, and AMD with hot spot and memory |
| Drives | Those that tell Windows, which most NVMe drives do | NVMe. SATA with the `drivetemp` module |
| RAM, motherboard, Wi-Fi and others | No | Whatever the kernel has a driver for |

### CPU temperature on Windows

Windows leaves this to kernel drivers, and only administrators may use those. So it is off until you turn on
**CPU temperature** in the settings. Windows then asks for admin rights once, and Vitals:

1. installs [PawnIO](https://pawnio.eu), a signed open-source driver made for this, unless you already have it.
   It is downloaded from its GitHub releases, and only started if it is exactly the expected file.
2. adds a small service, `Vitals CPU temperature`, which reads the temperature once a second and shares that
   one number. It takes no input and gives up all special rights but access to the driver.

Vitals itself keeps running without admin rights. Turning the switch off removes the service, for which
Windows asks again. PawnIO stays, because other programs may use it. You can uninstall it under
**Settings > Apps**.

## LM Studio

Vitals connects to LM Studio's local server on port 1234. Set `VITALS_LMS_PORT` to use another port.

- **Token speeds, context use and requests** come from `lms log stream --source runtime`, which Vitals
  runs in the background while a model is loaded. That helper uses about 210 MB of RAM. Click
  **Token stats** to turn it off. If it keeps ending, Vitals says so and tries again less and less often.
- With that source, the `lms` tool leaves out prompt and reply text, so Vitals never receives it.
- Requests are only recorded while Vitals runs. **First token** is the time spent reading the prompt.
  **Prompt tok** counts only tokens that were not already cached, while the speed chart uses the whole
  prompt length.
- Speeds in the model comparison are medians.

## What is stored

Your readings stay on this computer, in `%LOCALAPPDATA%\Vitals` or `~/.local/share/vitals`. Delete the folder
to start afresh. Set `VITALS_DATA_DIR` to use another one.

| File | Contents |
|---|---|
| `settings.json` | Your settings. A damaged file is kept as `settings.damaged.json` |
| `history\` | Every number shown, with the names of the busiest programs: every ten seconds for a week, in 30 to 40 MB, and every five minutes for a year, in up to 60 MB |
| `alerts.jsonl` | The latest alerts, with their time and text |
| `requests.jsonl` | Model names, token counts and speeds of the last few thousand requests. Never any text |
| `recording.lock`, `settings.lock` | Empty. Mark which running copy records or saves settings |

**Look for new versions** is off at first. Once you turn it on in the settings, Vitals asks GitHub for the number of the
latest release, at the start and once a day. It uses `curl` for that, and only sends its own name, without your version or
readings. It never downloads or installs anything by itself.

**Start with Windows** adds a `Vitals` entry under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
**Start at login** on Linux adds `~/.config/autostart/vitals.desktop`.

## Good to know

- Only one graphics card is shown.
- **I/O** is everything a program reads and writes. On Windows that includes more than drives, like the network. On Linux
  it covers only drives, and only your own programs.
- Processes with the same name are added together. Memory is what only they use, without shared parts.
- Network counts physical adapters only, since VPN and virtual traffic passes through them as well. The
  system doesn't say which program used the network.
- **NVIDIA cards in laptops** can switch themselves off. Once one has been idle for ten seconds, Vitals only
  looks at it every 20 seconds, and not at all while it is off.

On Windows:

- GPU and VRAM totals need an NVIDIA card.
- The WSL breakdown runs a small command in each running distribution while you look at it, which keeps WSL
  awake.

## Linux

Made for CachyOS with KDE Plasma on Wayland. Other distributions and desktops should work too.

- **NVIDIA** and **AMD** graphics are supported, AMD through the `amdgpu` driver. An NVIDIA card is shown first,
  then the AMD card with the most memory of its own.
- **AMD APUs** use the computer's RAM for graphics. The GPU memory card counts the part set aside at boot
  and the RAM they borrow as one, because models run equally fast in both. The spill alert doesn't apply.
- GPU use per program on AMD covers your own programs. The system hides those of other users.
- **Hard disks** are only asked for their temperature after they were used, so that they can stop spinning.
  After about ten minutes without use, it is no longer shown.
- The compact strip sits in the bottom right corner. On GNOME, which has no support for such panels, it is
  an ordinary small window.
- Wayland doesn't let programs keep their own window on top. Your desktop may offer it in the title bar's
  menu.
- Without a tray, closing the window quits Vitals. GNOME needs an extension for tray icons.

## How the code is organised

| Folder | Contents |
|---|---|
| `crates/core` | Readings, history, alert rules, comparisons and everything else that any user interface needs. `ports.rs` lists what it needs from outside |
| `crates/adapters` | Windows, Linux with AMD, NVIDIA, LM Studio and files, each fitting one of those ports |
| `crates/gui` | `vitals`, the GPUI windows |
| `crates/tui` | `vitals-tui`, the terminal version |

Dependencies only point inwards, towards the core. As each folder is a crate of its own, the compiler enforces that.
The `main.rs` of each program connects the parts. Where speed mattered more than that model, a comment starting
with `PERF` says why.

## Build

Needs Rust 1.100 or newer.

```
cargo build --release
```

This builds both programs into `target/release`. Add `-p vitals-tui` or `-p vitals` for only one of them.

**Windows** also needs the Visual Studio C++ tools and the Windows SDK. If linking fails with `LNK1104: cannot open file`, the project path is too long for the linker. Move the
project somewhere shorter, or set `CARGO_TARGET_DIR` to a short folder.

**Linux** also needs a few packages for the window. The terminal version only needs Rust and a C compiler. On CachyOS
and Arch:

```bash
sudo pacman -S --needed base-devel rust wayland libxkbcommon libxkbcommon-x11 libxcb fontconfig vulkan-icd-loader
```

To get the window into the application menu with its icon (in a download, all three files are in the same folder):

```bash
install -Dm755 target/release/vitals ~/.local/bin/vitals
install -Dm644 packaging/vitals.desktop -t ~/.local/share/applications
install -Dm644 packaging/vitals.svg -t ~/.local/share/icons/hicolor/scalable/apps
```

## License

[MIT](LICENSE): use, change and share it as you like, as long as you keep the copyright notice.

The two PawnIO modules in [packaging/pawnio](packaging/pawnio) are someone else's work under the LGPL 2.1. The Windows
version contains them, unchanged.
