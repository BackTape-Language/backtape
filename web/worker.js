import { run } from "./bt.js";

// Each version of the interpreter is fetched once, the first time a program needs it.
const modules = {};
const load = (channel) => (modules[channel] ??= fetch(channel === "stable" ? "stable/bt.wasm" : "bt.wasm").then((r) => {
  if (!r.ok) throw new Error(`${r.status}`);
  return r.arrayBuffer();
}).then(WebAssembly.compile));
const LIMIT = 100_000;

onmessage = async ({ data: { source, name, channel } }) => {
  let module;
  try {
    module = await load(channel);
  } catch {
    delete modules[channel];
    postMessage({ text: `Could not load the ${channel} version of BackTape. Try again, or pick the other one.\n` });
    postMessage({ code: 1 });
    return;
  }
  let sent = 0;
  const code = run(module, source, (text) => {
    if (sent < LIMIT) postMessage({ text: text.slice(0, LIMIT - sent) });
    sent += text.length;
  }, name);
  if (sent > LIMIT) postMessage({ text: "\n... output cut off\n" });
  postMessage({ code });
};
