// Runs the wasm32 determinism harness and compares its checksum with the
// constant committed in tests/determinism.rs. Usage: node check-wasm-checksum.mjs <module.wasm>
import { readFileSync } from "node:fs";

const [wasmPath] = process.argv.slice(2);
const source = readFileSync(new URL("../crates/driftline-core/tests/determinism.rs", import.meta.url), "utf8");
const match = source.match(/EXPECTED_CHECKSUM: u64 = ([\d_]+);/);
if (!match) {
  console.error("EXPECTED_CHECKSUM not found in tests/determinism.rs");
  process.exit(1);
}
const expected = BigInt(match[1].replaceAll("_", ""));
const { instance } = await WebAssembly.instantiate(readFileSync(wasmPath), {});
const actual = BigInt.asUintN(64, instance.exports.checksum());
if (actual !== expected) {
  console.error(`wasm32 checksum ${actual} != committed ${expected}`);
  process.exit(1);
}
console.log(`ok   wasm32 checksum matches native: ${actual}`);
