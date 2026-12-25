# Changelog

What changed for people who use Vitals, newest first. The last part of a version counts the commits, so numbers
are skipped between releases. All downloads are on the [releases page](https://github.com/AmirAlOmari/vitals/releases).

<!-- The first section becomes the text of the next release. The last part of its number is what
     `git rev-list --count HEAD` says once everything is committed. -->

## 0.1.41 (2026-12-25)

- **Past alerts**: a list of the latest 300, with marks on the charts. Click one, or press Enter in the terminal, to see the charts at that moment. `A` opens the list.
- **Reads and writes of each program**: a new I/O column in the process list. `I` sorts by it.
- **Find a program** in the process list with `F` or `/`.
- **Export the history as CSV** with `vitals-tui --export 24h`. Also takes 1h, 7d, 30d and 1y. Times are in UTC.
- **Notice about new versions**, off by default. Once turned on in the settings, Vitals asks GitHub at the start and once a day. Needs `curl`, which comes with Windows and most Linux systems.

## 0.1.38 (2026-12-24)

### Changed

- **Idle NVIDIA laptop cards can switch off.** Vitals lets go of a card after ten idle seconds and then looks
  only every 20 seconds, and not at all while it is off.
- **Hard disks on Linux can stop spinning.** They are only asked for their temperature after they were used. After
  about ten minutes without use, it is no longer shown.
- The WSL breakdown only asks WSL while you look at it. It stops within seconds when you switch lists, minimize the
  window or open the compact strip.

### Fixed

- The window and the terminal version no longer undo each other's settings. Each saves only what was changed in it.
- A damaged settings file is kept as `settings.damaged.json` instead of being overwritten, and Vitals says so.
- Peaks recorded after the drive was full no longer show the wrong program.
- If LM Studio's log tool keeps failing, Vitals says so and tries again less and less often, instead of every few
  seconds.
- Shortcuts with Ctrl, Alt or the Windows key no longer trigger the window's letter keys.
- Vitals says why it has to end when its window can't open.
- The tray icon, Linux notifications and the CPU temperature helper recover after a failed start.

## 0.1.29 (2026-12-24)

### Added

- **A year of history.** New ranges for 30 days and one year, next to live, 1 hour, 24 hours and 7 days. A week from an
  older version is carried over.
- **Zoom.** Drag across a chart, or press `+` and `-`, to see any stretch down to five minutes. All charts follow,
  and the arrows move back and forward.

### Changed

- Vitals uses about 3 MB less memory.

## 0.1.27 (2026-12-23)

### Changed

- The first look at a longer range is instant, because the history is read in the background at the start.

## 0.1.26 (2026-12-23)

The first release. Everything below was built on 22 and 23 December 2026.

### Added

- **Live charts** for CPU with every core, memory, disks, network, GPU and VRAM, each with its scale on the left, and a
  list of the busiest programs.
- **LM Studio**: the loaded model, reply and prompt speed, context use, recent requests, a comparison of your models,
  reply speed by prompt length, and buttons to load and unload models. No text is ever stored.
- **A week of history** for every number shown. Click a number to see it in its card's chart, and a point on a chart to
  see which programs were busiest then.
- **Alerts** as system notifications for memory, CPU, VRAM, temperatures, drive space and models that spill out of
  VRAM, each with its own switch and limit.
- **Temperatures** of everything with a sensor. The CPU's on Windows is optional, because it needs a driver and
  admin rights.
- **Compact strip** with the main numbers that stays on top, a **tray icon**, and starting with the system.
- **Inside WSL**: the Linux programs and file cache behind `vmmemWSL`.
- **Linux**, with NVIDIA and AMD graphics, including AMD APUs.
- **`vitals-tui`**, the same monitor in the terminal, which also works over SSH.
- Downloads for Windows and Linux with every change to `main`, under the MIT license.
