---
title: Benchmark
slug: docs/benchmark
description: How long signing takes next to zsign, how it was measured and how to repeat it.
---

These are the measurements behind the [chart on the start page](/#speed). [zsign](https://github.com/zhlynn/zsign) is an open-source signing program. Versions 1 to 3 of Sideload Signer used it too.

## Results

Median of 10 runs, in seconds. Lower is better.

| App | IPA | Sideload Signer | zsign, same compression | zsign, no compression |
| --- | --- | --- | --- | --- |
| Feather 2.10.1 | 14 MB | **0.37** | 1.64 | 0.39 |
| Delta 1.6 | 88 MB | **0.52** | 4.11 | 0.79 |
| UTM SE 5.0.9 | 237 MB | **3.87** | 61.22 | 17.79 |
| Provenance 3.3.0 | 1.1 GB | **13.77** | 106.41 | 38.16 |

At the same compression, Sideload Signer was 4.4x faster for Feather, 7.9x for Delta, 15.8x for UTM SE and 7.7x for Provenance. The "up to 16x" on the start page is UTM SE. Against zsign without compression it was 1.05x, 1.5x, 4.6x and 2.8x faster. A multiplier is the time of zsign divided by the time of Sideload Signer. How much it gains depends on the app: the more of it is program code, the longer zsign compresses.

Without compression, which is zsign's own standard, the small app Feather takes about the same time in both. The signed files are then larger, and your iPhone has to download them:

| App | Sideload Signer | zsign, same compression | zsign, no compression |
| --- | --- | --- | --- |
| Feather | 14 MB | 14 MB | 30 MB |
| Delta | 88 MB | 88 MB | 109 MB |
| UTM SE | 231 MB | 236 MB | 1711 MB |
| Provenance | 1093 MB | 1084 MB | 2477 MB |

## What was measured

- **The whole program,** from the IPA on disk to the signed IPA on disk. For Sideload Signer this includes verifying the signed app, which zsign doesn't do.
- **Only signing.** The upload, Apple's answers for App IDs and profiles, and the installation are not included.
- **The same work.** Both used the same certificate and the same profiles, made for this test, and left out Apple Watch apps. zsign ran without its cache (`-f`), because every upload is a new app.
- **Compression 6,** the standard of Sideload Signer, and for zsign also 0, its own standard.
- **Sideload Signer** from 24 December 2026, built from its source code, against the official Linux build of **zsign 1.1.3**.
- **Computer:** Intel Core i5-8600K with 6 cores, Docker Desktop on Windows 11. One run to warm up came before the 10 measured ones.

Sideload Signer uses all cores, so it gains less on a server with one or two.

## Size and memory

Measured on 24 December 2026 with the image built from the source code: the program is 12.8 MB, with the web page, its font and its icons inside. A new instance that waits for work uses 3.6 MiB of memory, as shown by `docker stats`. Signing uses more, depending on the app.

## What the switch from zsign changed

When the service was rewritten in Rust, [the change itself](https://github.com/JaroxCraft/sideload-signer/pull/32) recorded another measurement. Signing a 237 MB app with 58 programs went from 66.5 seconds in version 3, which used zsign, to 4.1 seconds on the same computer.

This was the signing step inside the running service. The computer, app and number of runs were not written down, so these numbers are not part of the tables above. They point the same way.

## Repeat it

You need Git, GNU Make and Docker with Linux containers on an x86-64 computer. On ARM, such as a Mac with Apple silicon, Docker has to emulate x86-64, so the times say little. In a copy of the [repository](https://github.com/JaroxCraft/sideload-signer), run:

```sh
make benchmark
```

It downloads the four apps, signs each one with both programs and prints the medians. This takes about an hour and 10 GB of disk space. The steps are in [`benchmark/run.sh`](https://github.com/JaroxCraft/sideload-signer/blob/main/benchmark/run.sh).

If your numbers look different, [tell us](https://github.com/JaroxCraft/sideload-signer/issues).
