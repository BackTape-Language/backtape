// The playground's interpreter must print what the native one prints. Run after web/build.sh.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { run } from "../web/bt.js";
import examples, { ez } from "../web/examples.js";

const root = new URL("..", import.meta.url);
const read = (path) => readFileSync(new URL(path, root));
const module = await WebAssembly.compile(read("target/site/bt.wasm"));
const go = (source, name) => {
  let text = "";
  const code = run(module, source, (chunk) => (text += chunk), name);
  return { code, text };
};

for (const name of ["hello", "tour", "stress", "maps", "generics", "escape", "consts", "types", "closures", "options", "enums", "tuples", "more", "missing"]) {
  const got = go(String(read(`tests/programs/${name}.bt`)));
  assert.deepEqual(got, { code: 0, text: String(read(`tests/programs/${name}.out`)) }, name);
}
for (const [name, source] of Object.entries(examples)) {
  const got = go(source);
  assert.equal(got.code, 0, `${name}: ${got.text}`);
  assert.ok(got.text.length > 0, name);
}

// EZwrap runs as main.ez, and its mistakes are said in its spelling.
for (const [name, source] of Object.entries(ez)) {
  const got = go(source, "main.ez");
  assert.equal(got.code, 0, `${name}: ${got.text}`);
  assert.ok(got.text.length > 0, name);
}
assert.equal(go('name = "tape"\nprint "hi {name}"\n', "main.ez").text, "hi tape\n");
assert.match(go("print nothing\n", "main.ez").text, /main\.ez:1:7: error: 'nothing' does not exist/);

assert.match(go("print! nothing\n").text, /main\.bt:1:8: error: 'nothing' does not exist/);
assert.match(go("xs := [1]\nprint! xs[3]\n").text, /index 3 is out of bounds/);
assert.equal(go("exit! 3\n").code, 3);
assert.match(go("fn f(n: int) -> int { 1 + f(n) }\nprint! f(1)\n").text, /recursion is too deep|too many calls|stack/i);
assert.equal(go('print! read! "secret"\n').code, 1);
console.log("playground ok");
