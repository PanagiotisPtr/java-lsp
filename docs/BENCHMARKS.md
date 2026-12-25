# Editing benchmarks

Measurements for a local 0.1.0 release build with Rust 1.101.0, JDK 21 and Gradle 9.7.1. The Linux environment is an ARM64 virtual machine with eight CPUs and 16 GiB RAM. Its network namespace has only loopback. The host is an ARM64 Mac with ten cores, 24 GiB RAM and macOS 27.2.1. The guest and host share physical hardware. These are individual runs, with no machine-specific tuning of server options.

## What was measured

The reference replay builds a temporary 20-module Gradle project with 5,000 generated Java, Kotlin and Scala sources. The build returns 40 source sets. Its 300 distinct JARs occupy 502,293,804 bytes, including two different Spark and Scala classpaths. The test checks each module's selected Spark archive, direct source dependencies and Java completion against Spark. It supplies the artifacts on disk and starts a fresh offline Gradle home. Network download time is excluded.

Startup is measured in seconds from spawning the server, including initialization. Cold runs use an empty server cache. During startup the client opens a Java caller and its unsaved Kotlin dependency. Warm runs restart the server with the populated cache and only open the Java file before requesting its definition in the Kotlin file. The warm launch did not start a build tool. The Rust server measures post-build time from receipt of the build model until the new workspace is installed.

| Machine | First cold completion | Full cold index, including Gradle | After build model | Warm index | First warm definition |
| --- | --- | --- | --- | --- | --- |
| macOS | 0.005 | 3.059 | 0.142 | 0.125 | 0.161 |
| Linux | 0.003 | 4.124 | 0.282 | 0.165 | 0.235 |

The macOS row is a repeat with a fresh project and empty server cache. The first launch of a newly built executable took 0.445 s to return its first completion and 3.555 s to install the full cold index. The goals are under 30 seconds from the build model and under one second for the warm definition.

## Request latency

Times are milliseconds over framed stdio. Each launch replays 1,000 edits, switching the Kotlin member name while alternating valid and invalid Java calls. Each diagnostics sample includes notification delivery and the pull request. Each query verifies a name, destination, type of error or absence of the expected error. Indexing samples exercise the open dependency during the cold scan or build. No request was intentionally cancelled. A missing, incorrect or stale result fails the run.

| Machine | Cache | Operation | Correct | Median | p95 | p99 | p95 goal |
| --- | --- | --- | --- | --- | --- | --- | --- |
| macOS | cold | completion | 1000 | 0.051 | 0.057 | 0.063 | 50 |
| macOS | cold | Completion during indexing | 1000 | 0.090 | 0.167 | 0.336 | 100 |
| macOS | cold | definition | 1000 | 0.038 | 0.045 | 0.048 | 30 |
| macOS | cold | hover | 1000 | 0.040 | 0.047 | 0.050 | 30 |
| macOS | cold | diagnostic | 1000 | 0.222 | 0.251 | 0.326 | 250 |
| macOS | warm | completion | 1000 | 0.052 | 0.058 | 0.066 | 50 |
| macOS | warm | definition | 1000 | 0.039 | 0.046 | 0.051 | 30 |
| macOS | warm | hover | 1000 | 0.040 | 0.047 | 0.051 | 30 |
| macOS | warm | diagnostic | 1000 | 0.223 | 0.251 | 0.325 | 250 |
| Linux | cold | completion | 1000 | 0.111 | 0.129 | 0.145 | 50 |
| Linux | cold | Completion during indexing | 1000 | 0.150 | 0.590 | 0.834 | 100 |
| Linux | cold | definition | 1000 | 0.101 | 0.124 | 0.135 | 30 |
| Linux | cold | hover | 1000 | 0.099 | 0.125 | 0.138 | 30 |
| Linux | cold | diagnostic | 1000 | 0.397 | 0.479 | 0.582 | 250 |
| Linux | warm | completion | 1000 | 0.111 | 0.130 | 0.137 | 50 |
| Linux | warm | definition | 1000 | 0.101 | 0.123 | 0.133 | 30 |
| Linux | warm | hover | 1000 | 0.101 | 0.124 | 0.133 | 30 |
| Linux | warm | diagnostic | 1000 | 0.391 | 0.444 | 0.483 | 250 |

These operations target a small call site. To exercise heavier lookups, a separate macOS replay edits Java prefixes for ten receiver expressions, including Spark functions, datasets, generic bounds and streams. Each repeated request uses the preceding edit unchanged.

| Spark / Scala | Mode | Correct | Median | p95 | p99 |
| --- | --- | --- | --- | --- | --- |
| 3.5.6 / 2.12 | edits | 1000 | 0.246 | 0.563 | 0.604 |
| 3.5.6 / 2.12 | repeated | 1000 | 0.035 | 0.057 | 0.063 |
| 3.5.6 / 2.13 | edits | 1000 | 0.260 | 0.611 | 0.739 |
| 3.5.6 / 2.13 | repeated | 1000 | 0.035 | 0.061 | 0.097 |
| 4.0.0 / 2.13 | edits | 1000 | 0.254 | 0.601 | 0.717 |
| 4.0.0 / 2.13 | repeated | 1000 | 0.035 | 0.060 | 0.084 |

## Memory

All figures are MiB. Steady RSS is measured after editing and before reloads. Server, build descendants and combined peak RSS are sampled roughly every 70 ms. A brief peak can escape sampling. The combined column uses simultaneous samples. Disk usage counts the server cache alone. The target is below 2,048 MiB steady server RSS, including after reloads.

| Machine | Cache | Steady | RSS after each of five reloads | Server peak | Build peak | Combined peak | Disk |
| --- | --- | --- | --- | --- | --- | --- | --- |
| macOS | cold | 162.8 | 205.2, 206.6, 206.8, 207.0, 207.0 | 207.2 | 594.0 | 675.0 | 19.7 |
| macOS | warm | 142.1 | 186.0, 186.3, 186.3, 186.3, 186.5 | 186.5 | 0.0 | 186.5 | 19.7 |
| Linux | cold | 157.4 | 157.9, 157.8, 157.8, 157.9, 157.9 | 197.4 | 561.0 | 634.7 | 19.3 |
| Linux | warm | 138.3 | 139.0, 139.0, 139.1, 139.1, 139.0 | 178.3 | 0.0 | 178.3 | 19.3 |

## Reproduction

Prepare the dependencies in the [test guide](../tests/README.md), then run these commands from the source checkout. Results vary with CPU, storage, platform caches and JVM startup. The generated workload cannot establish latency for every source file or accuracy across arbitrary code. See [compatibility](COMPATIBILITY.md) for whole-project checks.

```sh
python3 tests/tools/bench.py --reference --check --reloads 5 --output target/bench.json
python3 tests/tools/keystrokes.py --label spark-3.5.6-2.12
python3 tests/tools/keystrokes.py --label spark-3.5.6-2.13
python3 tests/tools/keystrokes.py --label spark-4.0.0-2.13
```
