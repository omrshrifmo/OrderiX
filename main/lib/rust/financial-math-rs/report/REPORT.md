## `financial-math-rs` in Rust

![financial-math-rs report card](card.svg)

| | |
| --- | --- |
| Unit | `financial-math.mjs` (TypeScript/JavaScript) |
| Recorded cases matched | 1336 / 1336 |
| Speedup, call included | 0.2x (geometric mean) |
| Fallback to the original | 0.0% (0 of 1336 cases) |
| Switched on | off |

| Function | Cases | Original per call | Rust per call | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `round2` | 15 | 35 ns | 800 ns | 0.0x |
| `computeBomGrossQuantity` | 217 | 662 ns | 1.8 µs | 0.4x |
| `computeWeightedAvgCost` | 218 | 567 ns | 1.6 µs | 0.4x |
| `computeLineTax` | 222 | 1.0 µs | 4.5 µs | 0.2x |
| `reconcileShiftCash` | 226 | 1.3 µs | 7.8 µs | 0.2x |
| `classifyAnomalyRisk` | 213 | 1.1 µs | 6.5 µs | 0.2x |
| `computeBomExpectedProfit` | 225 | 2.3 µs | 8.0 µs | 0.3x |

Measured with `rust-anything report` on Intel(R) Core(TM) i7-5500U CPU @ 2.40GHz, 4 cores, Linux: `diff` replays every recorded case, `bench` times them on both sides as callers call them. Reproduce: `rust-anything diff` and `rust-anything bench` in the crate folder.
