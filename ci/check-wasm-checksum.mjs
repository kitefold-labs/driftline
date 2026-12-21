// Runs the wasm32 determinism harness and compares its checksum with the
// constant committed in tests/determinism.rs. Usage: node check-wasm-checksum.mjs <module.wasm>
// A missing, empty or unloadable module, or one without the export, fails: it never passes
// by checking nothing.
import { readFileSync } from "node:fs";

function fail(message) {
  console.error(`FAIL: ${message}`);
  process.exit(1);
}

const [wasmPath] = process.argv.slice(2);
if (!wasmPath) {
  fail("usage: node check-wasm-checksum.mjs <module.wasm>");
}
const source = readFileSync(new URL("../crates/driftline-core/tests/determinism.rs", import.meta.url), "utf8");
const match = source.match(/EXPECTED_CHECKSUM: u64 = ([\d_]+);/);
if (!match) {
  fail("EXPECTED_CHECKSUM not found in tests/determinism.rs");
}
const expected = BigInt(match[1].replaceAll("_", ""));

let bytes;
try {
  bytes = readFileSync(wasmPath);
} catch (error) {
  fail(`cannot read the wasm module ${wasmPath}: ${error.message}`);
}
if (bytes.length === 0) {
  fail(`the wasm module ${wasmPath} is empty`);
}
let instance;
try {
  ({ instance } = await WebAssembly.instantiate(bytes, {}));
} catch (error) {
  fail(`cannot load the wasm module ${wasmPath}: ${error.message}`);
}
const { checksum } = instance.exports;
if (typeof checksum !== "function") {
  fail(`the wasm module ${wasmPath} has no checksum export`);
}
const result = checksum();
if (typeof result !== "bigint") {
  fail(`the checksum export of ${wasmPath} did not return an i64`);
}
const actual = BigInt.asUintN(64, result);
if (actual !== expected) {
  fail(`wasm32 checksum ${actual} != committed ${expected}`);
}
console.log(`ok   wasm32 checksum matches native: ${actual}`);
