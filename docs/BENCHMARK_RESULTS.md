# Benchmark results

Tables written by `tmx-bench` in one run. [Method and limits](BENCHMARKS.md).

| | |
|---|---|
| Processor | AMD Ryzen 7 7800X3D 8-Core Processor |
| Memory | 32.0 GB at 6000 MT/s |
| Graphics | NVIDIA GeForce RTX 5080 (driver 621.47) |
| Windows | Windows 11 Pro 26H2 (build 26300.10253) |
| Task Manager X | 1.0.0 |
| Windows Task Manager | 10.0.26100.10248 |
| Processes running | 355 |
| Uptime | 2h 41m |
| Rights | Standard user (Task Manager elevates itself) |

## Side by side

| | Task Manager X | Windows Task Manager |
|---|---|---|
| Cold start to visible window | not measured | not measured |
| Warm start to visible window, median | 113 ms (slowest 116 ms) | not measured |
| Memory, private working set | 51.9 MB | 144 MB |
| Memory, committed | 54.8 MB | 197 MB |
| Memory, whole working set | 75.9 MB | 259 MB |
| Processor use, share of one core | 1.10% | 9.81% |
| Time to answer a message, median | 0.03 ms | 0.03 ms |
| Time to answer a message, 95% | 0.05 ms | 0.08 ms |
| Time to answer a message, worst | 3.6 ms | 6.8 ms |
| Memory with 300 more processes | 51.2 MB | 153 MB |
| Processor use with 300 more processes | 1.09% | 17.44% |
| Seconds left out as disturbed | 0 | 0 |

### Also observed

From separate checks on the same day:

- Task Manager X rose to between 12 and 23% of one core while the pointer was over its window, and fell back
  afterwards. The same case was not measured for Windows Task Manager.
- Minimised or in the notification area, Task Manager X used no measurable processor time over 5 seconds. Started in
  the notification area it held 1.9 MB of private working set.
- Private working set of Windows Task Manager at rest ranged from 104 to 144 MB across all readings, that of Task
  Manager X from 51 to 53 MB on its Processes page.

## Cost of each reading

200 readings each, in this process.

| Reading | Median | 95% | Worst |
|---|---|---|---|
| Processor load, all cores | 0.00 ms | 0.00 ms | 0.21 ms |
| Memory | 0.02 ms | 0.04 ms | 0.10 ms |
| Disks | 0.00 ms | 0.00 ms | 0.00 ms |
| Network adapters | 0.02 ms | 0.06 ms | 0.21 ms |
| GPU through NVML (or DXGI only) | 0.28 ms | 0.58 ms | 0.81 ms |
| GPU with Windows counters, per process | 0.97 ms | 1.44 ms | 6.74 ms |
| Process list, 350 processes | 1.34 ms | 1.62 ms | 2.05 ms |
| Process list, 650 processes | 2.70 ms | 3.38 ms | 4.87 ms |

## Time to draw one frame

1180 x 780 pixels on live data, with the pointer moving over the page. A 144 Hz monitor allows 6.9 ms.

| Page | Median | 95% | Worst |
|---|---|---|---|
| Overview | 0.59 ms | 1.61 ms | 4.89 ms |
| Processes | 0.64 ms | 1.01 ms | 3.36 ms |
| Performance | 0.49 ms | 0.73 ms | 2.77 ms |
