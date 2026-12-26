# Editing benchmarks

Measurements for a local 0.1.0 release build with Rust 1.101.0, JDK 21 and Gradle 9.7.1. The Linux environment is an ARM64 virtual machine with eight CPUs and 16 GiB RAM. Its network namespace has only loopback. The host is an ARM64 Mac with ten cores, 24 GiB RAM and macOS 27.2.1. The guest and host share physical hardware. These are individual runs, with no machine-specific tuning of server options.

## What was measured

The reference replay builds a temporary 20-module Gradle project with 5,000 generated Java, Kotlin and Scala sources. The build returns 40 source sets. Its 300 distinct JARs occupy 502,293,804 bytes, including two different Spark and Scala classpaths. The test checks each module's selected Spark archive, direct source dependencies and Java completion against Spark. It supplies the artifacts on disk and starts a fresh offline Gradle home. Network download time is excluded.

Startup is measured in seconds from spawning the server, including initialization. Cold runs use an empty server cache. During startup the client opens a Java caller and its unsaved Kotlin dependency. Warm runs restart the server with the populated cache and only open the Java file before requesting its definition in the Kotlin file. The warm launch did not start a build tool. The Rust server measures post-build time from receipt of the build model until the new workspace is installed.

| Machine | First cold completion | Full cold index, including Gradle | After build model | Warm index | First warm definition |
| --- | --- | --- | --- | --- | --- |
| macOS | 0.024 | 4.489 | 0.360 | 0.147 | 0.186 |
| Linux | 0.007 | 11.070 | 0.319 | 0.224 | 0.300 |

Cold launches use a fresh server cache with dependencies on disk. A separate Linux run under concurrent compilation load took 19.224 seconds including Gradle and 1.049 seconds after the build model arrived. Its warm definition took 0.387 seconds. The goals are under 30 seconds from the build model and under one second for the warm definition.

### Linux x86_64 under emulation

A separate run used the x86_64 server through QEMU user emulation in the same ARM64 guest. Gradle and the test client ran on ARM64. All 9,000 measured requests returned the expected results across the cold and warm runs. The first warm definition took 1.977 seconds, above the one-second target. The worst p95 times across both runs were 5.444 ms for completion, 2.827 ms for definition, 2.742 ms for hover and 16.975 ms for diagnostics. These measurements include translation overhead. Native x86_64 performance remains unverified.

## Request latency

Times are milliseconds over framed stdio. Each launch replays 1,000 edits, switching the Kotlin member name while alternating valid and invalid Java calls. Each diagnostics sample includes notification delivery and the pull request. Each query verifies a name, destination, type of error or absence of the expected error. Indexing samples exercise the open dependency during the cold scan or build. No request was intentionally cancelled. A missing, incorrect or stale result fails the run.

| Machine | Cache | Operation | Correct | Median | p95 | p99 | p95 goal |
| --- | --- | --- | --- | --- | --- | --- | --- |
| macOS | cold | completion | 1000 | 0.110 | 0.346 | 0.748 | 50 |
| macOS | cold | Completion during indexing | 1000 | 0.171 | 0.424 | 1.668 | 100 |
| macOS | cold | definition | 1000 | 0.038 | 0.155 | 0.596 | 30 |
| macOS | cold | hover | 1000 | 0.039 | 0.131 | 0.399 | 30 |
| macOS | cold | diagnostic | 1000 | 0.250 | 0.939 | 1.596 | 250 |
| macOS | warm | completion | 1000 | 0.111 | 0.127 | 0.175 | 50 |
| macOS | warm | definition | 1000 | 0.042 | 0.051 | 0.081 | 30 |
| macOS | warm | hover | 1000 | 0.043 | 0.053 | 0.081 | 30 |
| macOS | warm | diagnostic | 1000 | 0.245 | 0.324 | 0.512 | 250 |
| Linux | cold | completion | 1000 | 0.362 | 0.837 | 1.285 | 50 |
| Linux | cold | Completion during indexing | 1000 | 0.706 | 1.640 | 3.210 | 100 |
| Linux | cold | definition | 1000 | 0.195 | 0.474 | 0.731 | 30 |
| Linux | cold | hover | 1000 | 0.177 | 0.422 | 0.719 | 30 |
| Linux | cold | diagnostic | 1000 | 0.918 | 2.116 | 3.548 | 250 |
| Linux | warm | completion | 1000 | 0.303 | 0.664 | 0.844 | 50 |
| Linux | warm | definition | 1000 | 0.151 | 0.368 | 0.536 | 30 |
| Linux | warm | hover | 1000 | 0.145 | 0.353 | 0.531 | 30 |
| Linux | warm | diagnostic | 1000 | 0.685 | 1.584 | 1.932 | 250 |

These operations target a small call site. To exercise heavier lookups, a separate macOS replay edits Java prefixes for ten receiver expressions, including Spark functions, datasets, generic bounds and streams. Each repeated request uses the preceding edit unchanged.

| Spark / Scala | Mode | Correct | Median | p95 | p99 |
| --- | --- | --- | --- | --- | --- |
| 3.5.6 / 2.12 | edits | 1000 | 0.259 | 0.592 | 0.643 |
| 3.5.6 / 2.12 | repeated | 1000 | 0.041 | 0.072 | 0.080 |
| 3.5.6 / 2.13 | edits | 1000 | 0.261 | 0.591 | 0.654 |
| 3.5.6 / 2.13 | repeated | 1000 | 0.042 | 0.072 | 0.082 |
| 4.0.0 / 2.13 | edits | 1000 | 0.279 | 0.644 | 0.759 |
| 4.0.0 / 2.13 | repeated | 1000 | 0.046 | 0.078 | 0.104 |

## Memory

All figures are MiB. Steady RSS is measured after editing and before reloads. Server, build descendants and combined peak RSS are sampled roughly every 70 ms. A brief peak can escape sampling. The combined column uses simultaneous samples. Disk usage counts the server cache alone. The target is below 2,048 MiB steady server RSS, including after reloads.

| Machine | Cache | Steady | RSS after each of five reloads | Server peak | Build peak | Combined peak | Disk |
| --- | --- | --- | --- | --- | --- | --- | --- |
| macOS | cold | 181.1 | 231.4, 236.5, 236.7, 236.9, 237.0 | 237.1 | 536.6 | 627.5 | 21.6 |
| macOS | warm | 152.1 | 199.4, 201.2, 201.2, 201.4, 201.4 | 201.6 | 0.0 | 201.6 | 21.6 |
| Linux | cold | 170.5 | 169.7, 169.9, 170.1, 170.1, 170.1 | 212.4 | 562.6 | 642.1 | 21.2 |
| Linux | warm | 149.0 | 149.0, 149.0, 149.1, 149.1, 149.2 | 192.0 | 0.0 | 192.0 | 21.2 |

## Reproduction

Prepare the dependencies in the [test guide](../tests/README.md), then run these commands from the source checkout. Results vary with CPU, storage, platform caches and JVM startup. The generated workload cannot establish latency for every source file or accuracy across arbitrary code. See [compatibility](COMPATIBILITY.md) for whole-project checks.

```sh
python3 tests/tools/bench.py --reference --check --reloads 5 --output target/bench.json
python3 tests/tools/keystrokes.py --label spark-3.5.6-2.12
python3 tests/tools/keystrokes.py --label spark-3.5.6-2.13
python3 tests/tools/keystrokes.py --label spark-4.0.0-2.13
```
