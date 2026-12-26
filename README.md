# Task Manager X

A small, fast task manager for Windows 11, written in Rust. One 3.5 MB program, nothing to install. It should also run on
Windows 10, but has not been tried there.

It shows processor, memory, graphics, disk and network activity live, and manages processes, startup apps and
services. NVIDIA GPUs get detailed readings: temperature, power, clocks, fan and video memory.

## Use it

Download `TaskManagerX.exe` from [Releases](https://github.com/cussyahhh/task-manager-x/releases/latest), or
[build it](#build), and run it from any folder. It isn't signed, so Windows may show a SmartScreen warning the first time.

To remove it, turn off **Start with Windows** in Settings if you used it, then delete the program and
`%APPDATA%\TaskManagerX`, where settings are kept.

| Page | What it does |
|---|---|
| Overview | Everything at a glance. Click a card for details. |
| Processes | Search, sort, filter, group by app or show as a tree. Right-click for actions. |
| Performance | Charts and details for each processor, memory, GPU, disk and network adapter. |
| Startup apps | Turn startup programs on or off, find entries whose program is missing. |
| Services | Start, stop, restart, change startup type. |
| System information | Windows, board, BIOS, memory modules, storage, adapters. |
| Settings | Theme, refresh rate, chart length, tray, compact mode, visible cards and columns. |

Keys on the Processes page: `Ctrl+F` search, arrows and Page Up/Down move, `Left`/`Right` collapse and expand,
`Enter` details, `Delete` end, `Ctrl+C` copy. Hold `Ctrl` to stop rows from moving.

Command line: `--tray` starts hidden in the notification area, `--page Processes` opens a page.

## Measured against Windows Task Manager

On a Ryzen 7 7800X3D with 32 GB and an RTX 5080, both apps showing their process list, left alone:

| | Task Manager X | Windows Task Manager |
|---|---|---|
| Memory (private working set) | 52 MB | 144 MB |
| Processor use, share of one core | 1.1% | 9.8% |
| The same with 300 more processes | 1.1% | 17.4% |
| Warm start to a visible window | 0.11 s | not measured |

Start time and cold start of Windows Task Manager need an administrator prompt and have not been measured, so there
is no claim about which app starts faster.

[All results](docs/BENCHMARK_RESULTS.md) and [how they were measured, with limits](docs/BENCHMARKS.md).

## Safety and permissions

Task Manager X starts as a normal user and needs no administrator rights for monitoring.
**Run as administrator** in the sidebar restarts it with more rights, after the usual Windows prompt.

| | Normal | Administrator |
|---|---|---|
| All system readings, your own processes | Yes | Yes |
| Ending other users' and system processes | Access denied | Mostly; Windows still protects some |
| Network use per process | Unavailable | Yes |
| Changing most services, startup apps for all users | Access denied | Yes |

Tested as administrator: the readings, network use per process (within 3% of a known rate) and taking over from a
normal copy. **Changing services and startup apps for all users has not been tested yet.** The user of Windows' most
protected processes, such as `csrss.exe`, is shown as a dash even then.

- Ending, suspending or restarting a process always asks first.
- Processes Windows can't run without, such as `csrss.exe` and `lsass.exe`, are refused outright.
- Startup and service changes ask first. Critical services get an extra warning.
- "Access denied" is reported as such, with an offer to restart as administrator, separately from real failures.
- Before acting, the app checks that a process ID still belongs to the process you picked.

## Readings

A reading the PC doesn't provide is shown as a dash with the reason. Nothing is estimated in its place.

| Reading | Source | Notes |
|---|---|---|
| Processes, processor use, memory | Windows kernel (`NtQuerySystemInformation`) | |
| Processor speed, power | Windows performance counters | Power only where the PC reports it |
| GPU use, temperature, power, clocks, fan | NVIDIA NVML | NVIDIA only |
| GPU use and memory per process, other GPUs | Windows GPU counters, DXGI | |
| Disk activity | Disk driver counters | Per process this is all file and device I/O, not only disk |
| Network per adapter | IP Helper | |
| Network per process | Windows kernel event trace | Administrator only |
| Memory modules, board, BIOS | SMBIOS | |

**Not available**

- **Processor temperature.** Windows has no supported way to read it on desktop PCs. Tools that show it install
  their own kernel driver, which this app deliberately doesn't do.
- **GPU hotspot temperature.** NVIDIA doesn't include it in NVML.
- **Temperature, power, clocks and fan of AMD and Intel GPUs.** Use and memory are shown.
- **On/off for Store apps' startup.** They are listed, but have to be changed in Windows Settings.

`nvml.dll` comes with the NVIDIA driver and is loaded from System32 if it's there. It accounts for about 20 MB of the
app's memory.

## Build

Needs [Rust](https://rustup.rs) 1.95 or newer with the Visual Studio C++ build tools.

```powershell
cargo build --release
```

The program is `target\release\TaskManagerX.exe`. The Visual C++ runtime is built in, so nothing else is needed to run it.

```powershell
cargo test
```

`examples\drive.rs` operates the real interface without a window and saves pictures, for checking changes.

## How it is built

- `src/system` talks to Windows, one file per subject.
- `src/monitoring` runs one background thread that reads only what the visible page needs, and nothing while
  the window is hidden (unless background monitoring is on).
- `src/ui` has one file per page, using [egui](https://github.com/emilk/egui).
- `src/host.rs` owns the window. Drawing is done on the processor, only when something changed, which avoids the
  memory a GPU context costs.

## Licence

[MIT](LICENSE). The open-source libraries built into the program are listed with their licences in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
