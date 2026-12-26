# Benchmark method and limits

Results: [BENCHMARK_RESULTS.md](BENCHMARK_RESULTS.md), written by the tool, plus a short section of other observations.

## Run it

```powershell
cargo build --release
.\target\release\tmx-bench.exe --out docs\BENCHMARK_RESULTS.md
```

It takes about two minutes. Task Manager X must not be running. Leave the PC alone meanwhile, with neither window covered. If either is
disturbed too long, the reading is given as "not measured".

| Option | Meaning | Default |
|---|---|---|
| `--runs N` | Launches per app | 7 |
| `--seconds N` | Length of each processor measurement | 10 |
| `--load N` | Extra processes for the load test | 300 |
| `--cold` | Also measure a cold start (administrator only) | off |
| `--only x` / `--only windows` | Measure one app | both |

Windows Task Manager always elevates itself, and Windows doesn't let a normal program close an elevated one.
So there are two ways to run the comparison:

- **Normal prompt:** open Task Manager yourself on its Processes page first. Its memory, processor use and
  response times are measured, its start time is not.
- **Administrator prompt:** close Task Manager first. The tool launches and closes both apps itself, which adds
  start times. `--cold` adds a start with an empty file cache.

## What is measured

| Measurement | How |
|---|---|
| Start | From process creation until the main window is visible and not cloaked by the window manager. Median of the runs, after one unrecorded launch. |
| Memory | Private working set (what Task Manager itself calls Memory), committed memory and whole working set, read from Windows. |
| Processor use | Processor cycles used over the measuring period, as a share of **one** core. Only seconds in which the window was in full view and the pointer was elsewhere count, because moving the pointer over a window makes it redraw. Divide by the number of logical processors to compare with a task manager's percentage. |
| Response | Round trip of an empty message to the window every 20 ms for 4 seconds. It shows how often the window thread is busy. |
| Load | The same memory and processor measurements with extra idle processes running. |
| Cost of each reading | 200 calls of each collector, timed inside the benchmark. |
| Frame | Layout and drawing of a page on live data, without a window. |

Both apps show their Processes page and refresh once a second. Neither has its memory trimmed first.

## Limits

- One PC, one Windows build, one session. Other programs were open, as in daily use.
- From a normal prompt, Task Manager runs elevated and Task Manager X doesn't. Task Manager can then read
  details of protected processes that Task Manager X can't, which is extra work for it.
- Task Manager had already been open for a while when it was measured, Task Manager X for seconds.
- The apps don't show the same things. Task Manager also has network and power columns, Task Manager X
  has per-process GPU memory.
- Start time ends at a visible window. For Task Manager X that window already holds data; Task Manager may
  still be filling its list.
- Using an app costs more than watching it. With the pointer moving over its window, Task Manager X used roughly
  12 to 23% of one core on this PC. The same case was not measured for Task Manager.
- Frame times leave out copying the picture to the screen.
- About 20 MB of Task Manager X's memory is NVIDIA's own NVML library. PCs without an NVIDIA GPU don't load it.
