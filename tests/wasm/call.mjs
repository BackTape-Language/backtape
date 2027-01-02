// Calls the library built from ../library/demo.bt the way a JavaScript host would.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { WASI } from 'node:wasi';

const wasi = new WASI({ version: 'preview1' });
const module = await WebAssembly.compile(fs.readFileSync(process.argv[2]));
const instance = await WebAssembly.instantiate(module, wasi.getImportObject());
wasi.initialize(instance);
const lib = instance.exports;

const bytes = () => new Uint8Array(lib.memory.buffer);
const view = () => new DataView(lib.memory.buffer);
const text = at => {
    const b = bytes();
    return new TextDecoder().decode(b.subarray(at, b.indexOf(0, at)));
};
const error = () => {
    const at = lib.demo_error();
    return at === 0 ? null : text(at);
};
const give = s => {
    const data = new TextEncoder().encode(s + '\0');
    const at = lib.demo_alloc(BigInt(data.length));
    bytes().set(data, at);
    return at;
};
const array = (values, set) => {
    const at = lib.demo_alloc(BigInt(8 * values.length));
    values.forEach((v, i) => view()[set](at + 8 * i, v, true));
    return at;
};
const read = (at, n, get) => Array.from({ length: n }, (_, i) => view()[get](at + 8 * i, true));

assert.equal(lib.add(2n, 3n), 5n);
assert.equal(lib.add2(2n, 3n), 10n);
assert.equal(lib.half(5), 2.5);
assert.equal(lib.mix(2n, 1.5, 4n), 7);
assert.equal(lib.many(1n, 1n, 1n, 1n, 1n, 1n, 2, 1n, 1n, 0.5), 36 + 200 + 0.5);
assert.equal(lib.nine(1, 1, 1, 1, 1, 1, 1, 1, 1, 1), 55);
assert.equal(lib.flip(1), 0);
assert.equal(lib.flip(0), 1);
assert.equal(lib.prime(0n), 2n);
assert.equal(error(), null);

const xs = array([1n, 2n, 3n], 'setBigInt64');
assert.equal(lib.total(xs, 3n), 6n);
lib.double_all(xs, 3n);
assert.deepEqual(read(xs, 3, 'getBigInt64'), [2n, 4n, 6n]);
const fs8 = array([1, 2, 6], 'setFloat64');
assert.equal(lib.mean(fs8, 3n), 3);

const count = lib.demo_alloc(8n);
const squares = lib.squares(4n, count);
assert.deepEqual(read(squares, Number(view().getBigInt64(count, true)), 'getBigInt64'), [0n, 1n, 4n, 9n]);
lib.demo_free(squares);
const halves = lib.halves(fs8, 3n, count);
assert.deepEqual(read(halves, 3, 'getFloat64'), [0.5, 1, 3]);
lib.demo_free(halves);

const hello = give('héllo');
const loud = lib.shout(hello);
assert.equal(text(loud), 'HéLLO');
lib.demo_free(loud);

// A result that may be none: 0 and nothing written, or a null pointer.
view().setBigInt64(count, 80n, true);
assert.equal(lib.place(xs, 3n, 5n, count), 0);
assert.equal(view().getBigInt64(count, true), 80n);
assert.equal(lib.place(xs, 3n, 6n, count), 1);
assert.equal(view().getBigInt64(count, true), 2n);
assert.equal(lib.root(9, count), 1);
assert.equal(view().getFloat64(count, true), 3);
assert.equal(lib.root(-1, count), 0);
bytes().fill(1, count, count + 3);
assert.equal(lib.positive(-4n, count + 1), 1);
assert.deepEqual([...bytes().subarray(count, count + 3)], [1, 0, 1]);
assert.equal(lib.positive(0n, count), 0);
const nobody = give('nobody');
assert.equal(lib.nick(nobody), 0);
const small = lib.nick(hello);
assert.equal(text(small), 'héllo');
lib.demo_free(small);
const below = lib.below(0n, count);
assert.notEqual(below, 0);
assert.equal(view().getBigInt64(count, true), 0n);
lib.demo_free(below);
assert.equal(lib.below(-1n, count), 0);
const steps = lib.steps(2n, count);
assert.deepEqual(read(steps, 2, 'getFloat64'), [0, 0.5]);
lib.demo_free(steps);
assert.equal(error(), null);
assert.equal(lib.maybe_prime(100n, count), 0);
assert.match(error(), /index 100 is out of bounds/);

// A failing call gives 0, says why, and leaves the library usable.
assert.equal(lib.prime(100n), 0n);
assert.match(error(), /index 100 is out of bounds/);
assert.match(error(), /demo\.bt:/);
assert.equal(lib.add(1n, 1n), 2n);
assert.equal(error(), null);
assert.equal(lib.down(100n), 100n);
// How deep a call may go is the host's to say; running out leaves the library usable.
assert.throws(() => lib.down(10_000_000n), RangeError);
assert.equal(lib.down(100n), 100n);
assert.equal(lib.total(xs, 3n), 12n);
lib.stop();
assert.equal(error(), 'exit 3');
assert.equal(lib.shout(0), 0);
assert.match(error(), /NULL/);
lib.say(hello);

// Freed blocks are used again, so a long-running host stays small.
lib.demo_free(lib.shout(hello));
const size = lib.memory.buffer.byteLength;
for (let i = 0; i < 100_000; i++) lib.demo_free(lib.shout(hello));
assert.equal(lib.memory.buffer.byteLength, size);
console.log('ok');
