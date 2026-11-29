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

// >>> fast-anything: scripts.catalog-score.scoreCatalogBatch >>>
// Uses the verified Rust port. FAST_ANYTHING_DISABLE=1 runs the JavaScript above instead.
// Undo with:  fast-anything disable scripts.catalog-score.scoreCatalogBatch
if (!process.env.FAST_ANYTHING_DISABLE) {
  try {
    scoreCatalogBatch = process.getBuiltinModule("node:module").createRequire(import.meta.url)("../.fast/lib/fa_scripts_catalog_score_scorecatalogbatch.node").scoreCatalogBatch;
  } catch {}
}
// <<< fast-anything: scripts.catalog-score.scoreCatalogBatch <<<
