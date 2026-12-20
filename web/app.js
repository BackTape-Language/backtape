import examples, { ez } from "./examples.js";

const code = document.querySelector("#code");
const out = document.querySelector("#out");
const status = document.querySelector("#status");
const stop = document.querySelector("#stop");
const pick = document.querySelector("#example");
const language = document.querySelector("#language");
const channel = document.querySelector("#channel");
const version = document.querySelector("#version");
const sets = { bt: examples, ez };
// What the page knows about each version; versions.json is made when the page is built.
let versions = { nightly: { label: "this build", ezwrap: true } };
// The example text now in the box: a box that was changed by hand is never replaced by another example.
let shown = "";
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
  worker.postMessage({ source: code.value, name: language.value === "ez" ? "main.ez" : "main.bt", channel: channel.value });
}

function show() {
  code.value = sets[language.value][pick.value];
  shown = code.value;
}

function examplesOfThisLanguage() {
  pick.replaceChildren(...Object.keys(sets[language.value]).map((name) => new Option(name)));
  if (code.value === "" || code.value === shown) show();
}

// A version that is not there, or is too old for EZwrap, cannot be picked.
function refresh() {
  channel.querySelector("[value=stable]").disabled = !versions.stable;
  if (!versions[channel.value]) channel.value = "nightly";
  language.querySelector("[value=ez]").disabled = !versions[channel.value].ezwrap;
  if (language.selectedOptions[0].disabled) language.value = "bt";
  const v = versions[channel.value];
  version.textContent = `Running ${channel.value === "stable" ? "Stable" : "Nightly"} ${v.label}.`;
  examplesOfThisLanguage();
}

pick.onchange = show;
language.onchange = channel.onchange = refresh;
document.querySelector("#run").onclick = start;
stop.onclick = () => { end(); finish("Stopped."); };
code.onkeydown = (e) => {
  if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
    e.preventDefault();
    start();
  }
};
refresh();
fetch("versions.json").then((r) => (r.ok ? r.json() : null)).then((v) => {
  if (v) versions = v;
  refresh();
}).catch(() => {});
