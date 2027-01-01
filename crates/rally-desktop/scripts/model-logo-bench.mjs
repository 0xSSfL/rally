// Benchmark: real providerLogoMark resolution for a 491-model catalog,
// before (coloured dot: hash only) vs after (logo mark lookup).
// Run: node scripts/model-logo-bench.mjs  (Node >=22 type stripping)
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { providerLogoMark, providerMonogram } from "../src-react/lib/providerLogo.ts";

const src = readFileSync(new URL("../src-react/lib/providerLogo.ts", import.meta.url), "utf8");
console.log(`providerLogo.ts bytes: ${src.length}, gzip: ${gzipSync(src).length}`);
const providers = ["", "__free", "opencode", "openrouter", "token-harbor", "openai", "adaption-labs", "100millionseek"];
const rows = Array.from({ length: 491 }, (_, i) => providers[i % providers.length]);

function time(label, fn) {
  const start = performance.now();
  let hits = 0;
  for (let round = 0; round < 1000; round += 1) {
    for (const id of rows) if (fn(id)) hits += 1;
  }
  const ms = performance.now() - start;
  console.log(`${label}: ${ms.toFixed(1)}ms / 1000 catalogs, ${(ms / 1000).toFixed(3)}ms per 491-row catalog, hits=${hits}`);
}
time("before (dot hash)", (id) => {
  let hash = 0;
  for (const char of id) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  return hash % 6;
});
time("after (logo resolve)", (id) => providerLogoMark(id) ?? providerMonogram(id, id));
console.log("Rendered DOM: provider column (~8 tiles) + active group rows only; tiles memoised.");
