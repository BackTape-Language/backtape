import examples from "./examples.js";

const code = document.querySelector("#code");
const out = document.querySelector("#out");
const status = document.querySelector("#status");
const stop = document.querySelector("#stop");
const pick = document.querySelector("#example");
let worker = null;

function finish(message) {
  status.textContent = message;
  stop.disabled = true;
}

function end() {
  worker?.terminate();
  worker = null;
}

// A fresh worker for each run: a program that loops for ever is stopped by ending it.
function start() {
  end();
  out.textContent = "";
  status.textContent = "Running...";
  stop.disabled = false;
  const began = performance.now();
  worker = new Worker("worker.js", { type: "module" });
  worker.onerror = () => { end(); finish("Could not start. Your browser may be too old."); };
  worker.onmessage = ({ data }) => {
    if ("text" in data) out.textContent += data.text;
    else {
      end();
      const time = `${((performance.now() - began) / 1000).toFixed(2)} s`;
      finish(data.code === 0 ? `Done in ${time}` : `Exit code ${data.code}`);
    }
  };
  worker.postMessage(code.value);
}

for (const name of Object.keys(examples)) pick.add(new Option(name));
pick.onchange = () => { code.value = examples[pick.value]; };
pick.onchange();
document.querySelector("#run").onclick = start;
stop.onclick = () => { end(); finish("Stopped."); };
code.onkeydown = (e) => {
  if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
    e.preventDefault();
    start();
  }
};
