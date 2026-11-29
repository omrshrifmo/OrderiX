# Port `scripts.catalog-score.scoreCatalogBatch` to Rust

You're in a Rust crate (napi-rs) fast-anything generated for this: `/home/omrshrifmo/OrderiX/.fast/ports/scripts.catalog-score.scoreCatalogBatch`.
Write `scoreCatalogBatch` in `src/lib.rs` so it behaves **exactly** like the JavaScript below, and runs fast.
Only edit files in this folder. Don't touch the JavaScript project.

## The original (scripts/catalog-score.mjs:1)

```js
export function scoreCatalogBatch(queries, names, skus) {
  let total = 0;
  const qLen = queries.length;
  const nLen = names.length;
  for (let qiIdx = 0; qiIdx < qLen; qiIdx++) {
    const q = queries[qiIdx].trim().toLowerCase();
    if (!q) continue;
    for (let i = 0; i < nLen; i++) {
      const name = names[i].toLowerCase();
      const sku = skus[i].toLowerCase();
      if (sku === q || name === q) {
        total += 1000;
        continue;
      }
      if (name.startsWith(q)) {
        total += 800 - Math.min(200, name.length);
        continue;
      }
      if (sku.startsWith(q)) {
        total += 750;
        continue;
      }
      const idx = name.indexOf(q);
      if (idx >= 0) {
        total += 500 - Math.min(200, idx * 4);
        continue;
      }
      let qi = 0;
      for (let j = 0; j < name.length && qi < q.length; j++) {
        if (name.charCodeAt(j) === q.charCodeAt(qi)) qi++;
      }
      if (qi === q.length) {
        total += 200 - Math.min(150, name.length);
      }
    }
  }
  return total;
}
```

## Real calls

fast-anything recorded 500 real calls (out of 550 while the app ran). A few:

```
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
scoreCatalogBatch(["latte", "esp", "oat", "cap", "sku-10", "mocha", "tea", "croiss", "water", "iced"], ["Oat …  ->  341777
```

## Rules

- Same result for every input, edge cases included: empty input, zero, negatives, NaN and infinity, non-ASCII text, very long input. verify tests these too.
- JavaScript strings are UTF-16: `.length`, indexing and `charCodeAt` count UTF-16 code units. Use `s.encode_utf16()` for anything index- or length-based (bytes are fine after checking `is_ascii()`).
- JavaScript numbers are f64. Integer math is exact only up to 2^53; use `f64` unless the values are clearly small integers.
- Results are compared with a relative tolerance of 1e-9. Keep the same order of float operations.
- Where JavaScript throws, return `Err(Error::from_reason(...))`.
- Each call crosses from JavaScript into Rust: keep conversions cheap, don't clone big inputs.
- Make it fast: no needless allocation, borrow, `with_capacity`, fast paths for common cases.
- Keep `#[napi(js_name = "scoreCatalogBatch", catch_unwind)]` as it is.
- Note: no TypeScript types, types are inferred from recorded calls.

## Check

Run `cargo check` here. Then fast-anything builds the crate in release mode and replays all 500 recorded calls against it
(`fast-anything verify scripts.catalog-score.scoreCatalogBatch`).
