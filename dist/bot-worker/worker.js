// BackTape Bot's ears: the owner comments a command on GitHub, this starts the bot's workflow.
// It does no work itself, which it considers a promotion.
const REPO = "BackTape-Language/backtape";
const OWNER_ID = 203826381; // a name can change hands, an id cannot
const COMMANDS = ["fuzz", "fast", "shops", "help"];
const MAX_BODY = 1_000_000;

/** Whether GitHub signed this body with our secret. */
export async function signed(secret, body, header) {
  const hex = /^sha256=([0-9a-f]{64})$/.exec(header ?? "")?.[1];
  if (!secret || !hex) return false;
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["verify"]);
  return crypto.subtle.verify("HMAC", key, Uint8Array.from(hex.match(/../g), (h) => parseInt(h, 16)), body);
}

/** The workflow inputs a comment asks for, or null. Only a new comment by the owner that is nothing but a command counts. */
export function wanted(event, p) {
  if (event !== "issue_comment" || p.action !== "created" || p.repository?.full_name !== REPO) return null;
  if (p.sender?.id !== OWNER_ID || p.comment?.user?.id !== OWNER_ID) return null;
  const task = /^\/([a-z]+)$/.exec((p.comment.body ?? "").trim())?.[1];
  if (!COMMANDS.includes(task) || !Number.isInteger(p.issue?.number)) return null;
  const issue = String(p.issue.number);
  return { task, issue, pr: p.issue.pull_request ? issue : "" };
}

export default {
  async fetch(request, env) {
    if (request.method !== "POST") return new Response("BackTape Bot is listening. Not to you, specifically.\n", { status: 405, headers: { Allow: "POST" } });
    if (Number(request.headers.get("Content-Length")) > MAX_BODY) return new Response("too long\n", { status: 413 });
    const body = await request.arrayBuffer();
    if (!(await signed(env.WEBHOOK_SECRET, body, request.headers.get("X-Hub-Signature-256")))) return new Response("bad signature\n", { status: 401 });

    let payload;
    try {
      payload = JSON.parse(new TextDecoder().decode(body));
    } catch {
      return new Response("not JSON\n", { status: 400 });
    }
    const inputs = wanted(request.headers.get("X-GitHub-Event"), payload);
    if (!inputs) return new Response("nothing to do\n");

    const r = await fetch(`https://api.github.com/repos/${REPO}/actions/workflows/bot.yml/dispatches`, {
      method: "POST",
      headers: { Authorization: `Bearer ${env.GITHUB_TOKEN}`, Accept: "application/vnd.github+json", "User-Agent": "backtape-bot" },
      body: JSON.stringify({ ref: "main", inputs }),
    });
    // The answer shows up under the webhook's "Recent deliveries" on GitHub.
    return r.ok ? new Response(`started ${inputs.task}\n`) : new Response(`GitHub said ${r.status}\n`, { status: 502 });
  },
};
