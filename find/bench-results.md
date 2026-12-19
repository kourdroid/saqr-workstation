# saqr-find benchmark: `D:\`

Generated: 2026-12-19T15:59:56+00:00

Environment: 12 logical CPUs; available physical memory 8027 MB at start and 3308 MB at end; available commit 25755 MB at start and 17199 MB at end.

Warm saqr-find timings use 50 in-RAM runs per query. Cold start is the median of 3 fresh processes per query.

| Query | saqr hits | saqr p50 us | saqr p95 us | saqr cold ms | PowerShell hits | PowerShell time | Windows Search hits | Windows Search time |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `cargo.toml` | 3492 | 728.30 | 975.20 | 451.94 | n/a | >120 s | 0 | 0.165 s |
| `.pdf` | 4943 | 881.40 | 1106.40 | 401.28 | n/a | >120 s | 134 | 0.229 s |
| `invoice` | 688 | 762.40 | 945.30 | 393.22 | n/a | >120 s | 58 | 0.205 s |
| `node_modules package.json` | 0 | 644.90 | 833.30 | 387.92 | n/a | >120 s | 0 | 0.280 s |
| `saqr` | 866 | 794.90 | 907.60 | 370.86 | n/a | >120 s | 54 | 0.163 s |
| `.mp4` | 791 | 809.80 | 1171.30 | 442.21 | n/a | >120 s | 626 | 9.775 s |
| `readme` | 46937 | 3981.30 | 5421.50 | 311.61 | n/a | >120 s | 941 | 0.422 s |
| `setup.exe` | 13 | 679.30 | 921.40 | 389.53 | n/a | >120 s | 2 | 0.165 s |
| `.rs main` | 647 | 914.90 | 1236.00 | 543.13 | n/a | >120 s | 4 | 0.332 s |
| `config json` | 7728 | 1121.20 | 1533.60 | 577.71 | n/a | >120 s | 274 | 0.424 s |

## Threading measurement

Warm in-RAM p50 latency in microseconds by scan mode, same index and runs.

| Query | sequential p50 us | parallel p50 us | auto p50 us |
| --- | ---: | ---: | ---: |
| `cargo.toml` | 2722.50 | 843.00 | 728.30 |
| `.pdf` | 2341.30 | 1882.10 | 881.40 |
| `invoice` | 1971.10 | 2351.90 | 762.40 |
| `node_modules package.json` | 1666.60 | 1663.20 | 644.90 |
| `saqr` | 2193.00 | 1902.40 | 794.90 |
| `.mp4` | 3211.20 | 1847.60 | 809.80 |
| `readme` | 6529.30 | 5934.90 | 3981.30 |
| `setup.exe` | 2851.50 | 1255.60 | 679.30 |
| `.rs main` | 3073.10 | 1488.80 | 914.90 |
| `config json` | 3536.00 | 1831.00 | 1121.20 |

## Notes

- saqr-find counts are exact total matches in the index; warm p50 and p95 are in-RAM query latency over the configured runs, excluding index load.
- saqr-find cold start is fresh-process wall clock for the query command (index load plus first query), median of the configured fresh launches per query. The OS file cache is warm; this is not a disk-cold measurement.
- PowerShell single-term queries run Get-ChildItem -Path <root> -Recurse -Filter *term* -ErrorAction SilentlyContinue -Force. Multi-term queries pass the longest term to -Filter and require the remaining terms in Name via Where-Object, matching saqr-find all-terms-in-name semantics. Each query is capped at the configured timeout; timeouts are recorded as >timeout.
- PowerShell -Filter uses provider wildcard semantics and can match 8.3 short-name aliases, so its counts can differ slightly from literal substring counts.
- Windows Search runs SELECT System.ItemPathDisplay FROM SystemIndex WHERE System.FileName LIKE '%term%' (with AND for multiple terms) through ADODB. Windows Search only covers locations configured in Windows Search indexing options, so its counts and timings reflect indexed coverage on the tested root, not a full-drive scan.
- No file names are stored in this markdown file or in bench-results.json; only counts and timings are recorded.
- saqr-find warm and cold phases run first, then Windows Search and PowerShell in separate processes; system load can change between phases and is partially visible in the memory snapshots.
- Environment snapshots record available physical memory and commit at phase boundaries; query timings are wall-clock measurements and include any load from other processes on the machine.
