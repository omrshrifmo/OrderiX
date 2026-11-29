# ⚡ OrderiX: 1.2× faster

`node scripts/bench-hot-loop.mjs` went from **543ms** to **465ms** (median of 5 runs each, original and Rust interleaved).

![fast-anything report](report.svg)

| function | per call | checked against |
|---|---|---|
| `scripts.catalog-score.scoreCatalogBatch` | **1.3×** (821.4µs → 632.5µs) | 724/724 recorded real calls |

The original code stays in place: set `FAST_ANYTHING_DISABLE=1` to run it, or `fast-anything disable <id>` to remove the switch.

<sub>Made with [fast-anything](https://github.com/EL4CTEO/fast-anything)</sub>
