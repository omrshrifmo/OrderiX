import { scoreCatalogBatch } from './catalog-score.mjs';

function runCatalogBenchmark() {
  const queries = ['latte', 'esp', 'oat', 'cap', 'sku-10', 'mocha', 'tea', 'croiss', 'water', 'iced'];
  const names = [];
  const skus = [];
  for (let i = 0; i < 400; i++) {
    names.push(['Oat Milk Latte', 'Espresso Double', 'Cappuccino', 'Iced Mocha', 'Green Tea', 'Butter Croissant', 'Sparkling Water'][i % 7] + ` #${i}`);
    skus.push(`SKU-${100 + i}`);
  }
  let total = 0;
  for (let round = 0; round < 550; round++) {
    total += scoreCatalogBatch(queries, names, skus);
  }
  return total;
}

if (import.meta.main || process.argv[1]?.endsWith('bench-hot-loop.mjs')) {
  const t0 = performance.now();
  const sum = runCatalogBenchmark();
  const dt = (performance.now() - t0).toFixed(3);
  console.log(`Catalog benchmark score=${sum} elapsed=${dt}ms`);
}
