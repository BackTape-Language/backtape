import { run } from "./bt.js";

const module = fetch("bt.wasm").then((r) => r.arrayBuffer()).then(WebAssembly.compile);
const LIMIT = 100_000;

onmessage = async ({ data: source }) => {
  let sent = 0;
  const code = run(await module, source, (text) => {
    if (sent < LIMIT) postMessage({ text: text.slice(0, LIMIT - sent) });
    sent += text.length;
  });
  if (sent > LIMIT) postMessage({ text: "\n... output cut off\n" });
  postMessage({ code });
};
