# Benchmark results

Tables written by `tmx-bench`, apart from the section on other runs. [Method and limits](BENCHMARKS.md).

| | |
|---|---|
| Processor | AMD Ryzen 7 7800X3D 8-Core Processor |
| Memory | 32.0 GB at 6000 MT/s |
| Graphics | NVIDIA GeForce RTX 5080 (driver 621.47) |
| Windows | Windows 11 Pro 26H2 (build 26300.10253) |
| Task Manager X | 1.0.0 |
| Windows Task Manager | 10.0.26100.10248 |
| Processes running | 354 |
| Uptime | 2h 22m |
| Rights | Standard user (Task Manager elevates itself) |

## Side by side

| | Task Manager X | Windows Task Manager |
|---|---|---|
| Cold start to visible window | not measured | not measured |
| Warm start to visible window, median | 120 ms (slowest 127 ms) | not measured |
| Memory, private working set | 51.2 MB | 126 MB |
| Memory, committed | 53.5 MB | 178 MB |
| Memory, whole working set | 74.8 MB | 237 MB |
| Processor use, share of one core | not measured | not measured |
| Time to answer a message, median | not measured | not measured |
| Time to answer a message, 95% | not measured | not measured |
| Time to answer a message, worst | not measured | not measured |
| Memory with 300 more processes | 52.6 MB | 142 MB |
| Processor use with 300 more processes | not measured | not measured |
| Seconds left out as disturbed | not measured | not measured |

### Processor use and response, from other runs

The PC was in use during the run above, so its processor and response readings were discarded. These come from
earlier runs on the same day and Windows build. **They were not taken under equal conditions:** the Windows Task
Manager readings predate the rule that leaves out disturbed seconds, so the pointer or another window may have
affected them.

| | Task Manager X | Windows Task Manager |
|---|---|---|
| Processor use, share of one core | 0.93% | 9.5%, 9.5% and 11.9% (three readings) |
| Processor use with 300 more processes | 1.20% | 28.3% (one reading) |
| Time to answer a message: median, 95%, worst | 0.03, 0.04, 1.1 ms | 0.04, 0.25, 11.7 ms |
| Disturbed seconds left out | yes, 4 | no |

Two earlier readings of Task Manager X without that rule gave 0.39% and 3.75%. In a second-by-second trace, use rose
to between 12 and 23% while the pointer was over its window and fell back to 0 to 3% afterwards.
Minimised or in the notification area it used no measurable processor time over 5 seconds.
Started in the notification area it held 1.9 MB of private working set.

Private working set of Windows Task Manager ranged from 104 to 144 MB across all readings.

## Cost of each reading

200 readings each, in this process.

| Reading | Median | 95% | Worst |
|---|---|---|---|
| Processor load, all cores | 0.01 ms | 0.05 ms | 0.14 ms |
| Memory | 0.02 ms | 0.02 ms | 0.10 ms |
| Disks | 0.00 ms | 0.00 ms | 0.01 ms |
| Network adapters | 0.03 ms | 0.05 ms | 0.14 ms |
| GPU through NVML (or DXGI only) | 0.17 ms | 0.31 ms | 2.33 ms |
| GPU with Windows counters, per process | 0.87 ms | 1.30 ms | 2.19 ms |
| Process list, 351 processes | 1.44 ms | 2.01 ms | 3.05 ms |
| Process list, 651 processes | 3.28 ms | 4.69 ms | 8.24 ms |

## Time to draw one frame

1180 x 780 pixels on live data, with the pointer moving over the page. A 144 Hz monitor allows 6.9 ms.

| Page | Median | 95% | Worst |
|---|---|---|---|
| Overview | 0.76 ms | 1.91 ms | 4.62 ms |
| Processes | 0.78 ms | 1.22 ms | 5.59 ms |
| Performance | 0.63 ms | 0.91 ms | 3.09 ms |
