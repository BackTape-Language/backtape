// node --test dist/bot-worker/worker.test.mjs
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import { test } from "node:test";
import worker, { wanted } from "./worker.js";

const env = { WEBHOOK_SECRET: "test-only", GITHUB_TOKEN: "test-only-token" };
const owner = { id: 203826381 };
const comment = (body, more = {}) => ({ action: "created", repository: { full_name: "BackTape-Language/backtape" }, sender: owner, comment: { body, user: owner }, issue: { number: 7, pull_request: {} }, ...more });
const sign = (body, secret = env.WEBHOOK_SECRET) => "sha256=" + createHmac("sha256", secret).update(body).digest("hex");

/** Sends a webhook; returns the status and what was sent on to GitHub. */
async function send(payload, { signature, e = env, event = "issue_comment", status = 204 } = {}) {
  const body = typeof payload === "string" ? payload : JSON.stringify(payload);
  const calls = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (url, init) => (calls.push({ url, init }), new Response(null, { status }));
  try {
    const r = await worker.fetch(new Request("https://bot.test/", { method: "POST", body, headers: { "X-GitHub-Event": event, "X-Hub-Signature-256": signature ?? sign(body) } }), e);
    return { status: r.status, calls };
  } finally {
    globalThis.fetch = real;
  }
}

test("the owner's command starts the workflow", async () => {
  const { status, calls } = await send(comment(" /fuzz\n"));
  assert.equal(status, 200);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://api.github.com/repos/BackTape-Language/backtape/actions/workflows/bot.yml/dispatches");
  assert.deepEqual(JSON.parse(calls[0].init.body), { ref: "main", inputs: { task: "fuzz", issue: "7", pr: "7" } });
});

test("unsigned, wrongly signed or unconfigured: refused, GitHub is not called", async () => {
  const body = JSON.stringify(comment("/fuzz"));
  for (const o of [{ signature: "" }, { signature: sign(body, "other") }, { signature: "sha256=zz" }, { signature: sign(body + " ") }, { signature: sign(body), e: {} }]) {
    const { status, calls } = await send(body, o);
    assert.equal(status, 401);
    assert.equal(calls.length, 0);
  }
});

test("everything else is ignored", () => {
  const other = { id: 1, login: "turtle170" };
  const no = [
    comment("/fuzz", { sender: other }),
    comment("/fuzz", { comment: { body: "/fuzz", user: other } }),
    comment("/fuzz", { action: "edited" }),
    comment("/fuzz", { repository: { full_name: "someone/fork" } }),
    comment("/fuzz", { issue: { number: "7; rm" } }),
    comment("/release"),
    comment("/all"),
    comment("/fuzz now"),
    comment("please /fuzz"),
    comment(null),
    {},
  ];
  for (const p of no) assert.equal(wanted("issue_comment", p), null);
  assert.equal(wanted("push", comment("/fuzz")), null);
  assert.deepEqual(wanted("issue_comment", comment("/fast", { issue: { number: 64 } })), { task: "fast", issue: "64", pr: "" });
});

test("GitHub's greeting, broken JSON, GitHub refusing, and visitors", async () => {
  assert.equal((await send({ zen: "x" }, { event: "ping" })).status, 200);
  assert.equal((await send("{")).status, 400);
  assert.equal((await send(comment("/help"), { status: 401 })).status, 502);
  assert.equal((await worker.fetch(new Request("https://bot.test/"), env)).status, 405);
});
