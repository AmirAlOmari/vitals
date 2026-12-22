# Vitals

A native Windows monitor for CPU, memory, disk, network, GPU, VRAM and LM Studio, built with Rust and
[GPUI](https://gpui.rs).

Run `dist\vitals.exe`. It needs no install and no admin rights.

## Controls

| Key | Action |
|---|---|
| `1` `2` `3` | Update every 0.5, 1 or 2 seconds |
| `Space` | Pause or resume |
| `T` | Keep the window on top |
| `C` `M` `G` `V` | Sort processes by CPU, memory, GPU or VRAM |

Hover a chart to read past values. The layout goes from four columns to two to one as the window narrows.
`vitals.exe --dump | more` prints one reading as text.

## LM Studio

Vitals connects to LM Studio's local server on port 1234. Set `VITALS_LMS_PORT` to use another port.

- **Loaded models and their state** come from the local server.
- **Token speeds, context use and request history** come from `lms log stream --source runtime`, which
  Vitals runs in the background while a model is loaded. That helper uses about 210 MB of RAM. Click
  **Token stats** to turn it off.
- With that source, the `lms` tool leaves out prompt and reply text, so Vitals never receives it.
  Nothing is saved to disk or sent off this computer.
- History starts when Vitals opens. **First token** is the time spent reading the prompt.
  **Prompt tok** counts only tokens that were not already cached.

## Good to know

- GPU and VRAM totals need an NVIDIA card, and only the first card is shown.
- CPU temperature is missing because Windows only exposes it through a kernel driver.
- Network counts physical adapters only, since VPN and virtual traffic passes through them as well.
- Processes with the same name are added together. Memory is the private working set, as in Task Manager.

## Build

Needs Rust 1.100 or newer, plus the Visual Studio C++ tools and the Windows SDK.

```powershell
cargo build --release
```

If linking fails with `LNK1104: cannot open file`, the project path is too long for the linker. Move the
project somewhere shorter, or set `CARGO_TARGET_DIR` to a short folder.
