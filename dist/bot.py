#!/usr/bin/env python3
"""BackTape Bot: restarts tests that never got a machine, and tidies old branches and nightlies.

    bot.py restart RUN_ID   restart a workflow run if all that went wrong is that GitHub had no machine
    bot.py tidy             report merged branches and old nightlies; delete them too if BOT_DELETE=true
    bot.py test             check the rules below, offline

It never merges, releases, or retries a test that ran and failed. It needs `gh` and GH_TOKEN; .github/workflows/bot.yml runs it.
"""
import json, os, re, subprocess, sys
from urllib.parse import quote

REPO = os.environ.get("GITHUB_REPOSITORY", "BackTape-Language/backtape")
OWNER = "turtle170"  # who to tell when it is stuck
KEEP_BRANCHES = {"main", "stable", "beta", "nightly", "gh-pages"}
KEEP_NIGHTLIES = 14
RESTARTS = 2
TITLE = "BackTape Bot report"
NIGHTLY = re.compile(r"v\d+\.\d+\.\d+-nightly\.\d{8}\.\d+")
NO_MACHINE = "was not acquired by Runner"


def verdict(attempt, jobs):
    """What to do about a finished run. jobs: [(conclusion, steps run, GitHub's notes)]."""
    bad = [j for j in jobs if j[0] not in ("success", "skipped", "neutral")]
    if not bad or not all(c == "cancelled" and steps == 0 and any(NO_MACHINE in n for n in notes) for c, steps, notes in bad):
        return "leave"
    return "restart" if attempt <= RESTARTS else "stuck"


def old_branches(branches, merged, in_use):
    """Branches whose newest commit is what a merged pull request merged. merged: {(name, commit)}"""
    return sorted(n for n, sha in branches if n not in KEEP_BRANCHES and n not in in_use and (n, sha) in merged)


def old_nightlies(releases):
    """Tags of all nightlies but the newest. releases: [(tag, is a pre-release, when published)]"""
    nightlies = [(when, tag) for tag, pre, when in releases if pre and NIGHTLY.fullmatch(tag)]
    return [tag for _, tag in sorted(nightlies, reverse=True)[KEEP_NIGHTLIES:]]


def api(path, *args):
    out = subprocess.run(["gh", "api", path, *args], check=True, capture_output=True, text=True).stdout
    return json.loads(out) if out.strip() else None


def pages(path):
    return [x for page in api(path, "--paginate", "--slurp") for x in page]


def report_issue():
    """The bot's own issue; one with the same title from anybody else does not count."""
    for i in pages(f"repos/{REPO}/issues?creator=app/github-actions&state=open&per_page=100"):
        if i["title"] == TITLE and i["user"]["login"] == "github-actions[bot]":
            return i["number"]
    return api(f"repos/{REPO}/issues", "-f", f"title={TITLE}", "-f", "body=Starting.")["number"]


def restart(run_id):
    run = api(f"repos/{REPO}/actions/runs/{run_id}")
    if run["status"] != "completed":
        return print("already running again")
    jobs = []
    for page in api(f"repos/{REPO}/actions/runs/{run_id}/jobs?per_page=100", "--paginate", "--slurp"):
        for j in page["jobs"]:
            notes = [] if j["conclusion"] != "cancelled" else [a["message"] or "" for a in pages(f"repos/{REPO}/check-runs/{j['id']}/annotations")]
            jobs.append((j["conclusion"], len(j["steps"]), notes))
    do = verdict(run["run_attempt"], jobs)
    print(f"{run['name']} {run['html_url']} attempt {run['run_attempt']}: {do}")
    if do == "leave":
        return
    source = (run["head_repository"] or {}).get("full_name")
    if run["event"] != "schedule":  # a newer commit has a run of its own
        try:
            tip = api(f"repos/{source}/branches/{quote(run['head_branch'], safe='')}")["commit"]["sha"]
        except subprocess.CalledProcessError:
            tip = None
        if tip != run["head_sha"]:
            return print("its branch has moved on or is gone")
    if do == "restart":
        api(f"repos/{REPO}/actions/runs/{run_id}/rerun-failed-jobs", "-X", "POST")
        return
    text = f"@{OWNER} GitHub had no machine for [{run['name']}]({run['html_url']}) {run['run_attempt']} times, so I stopped trying."
    if source == REPO and run["event"] == "pull_request" and re.fullmatch(r"[\w./-]+", run["head_branch"]):
        text += f" To test it on another Mac: `mac-backup {run['head_branch']}`"
    api(f"repos/{REPO}/issues/{report_issue()}/comments", "-f", f"body={text}")


def tidy():
    delete = os.environ.get("BOT_DELETE") == "true"
    pulls = pages(f"repos/{REPO}/pulls?state=all&per_page=100")
    ours = [p for p in pulls if (p["head"]["repo"] or {}).get("full_name") == REPO]
    merged = {(p["head"]["ref"], p["head"]["sha"]) for p in ours if p["merged_at"]}
    in_use = {p["head"]["ref"] for p in ours if p["state"] == "open"} | {p["base"]["ref"] for p in pulls if p["state"] == "open"}
    branches = old_branches([(b["name"], b["commit"]["sha"]) for b in pages(f"repos/{REPO}/branches?per_page=100")], merged, in_use)
    nightlies = old_nightlies([(r["tag_name"], r["prerelease"], r["published_at"]) for r in pages(f"repos/{REPO}/releases?per_page=100") if not r["draft"]])
    if delete:
        for b in branches:
            api(f"repos/{REPO}/git/refs/heads/{quote(b)}", "-X", "DELETE")
        for t in nightlies:
            subprocess.run(["gh", "release", "delete", t, "--repo", REPO, "--yes", "--cleanup-tag"], check=True)
    did = "Deleted" if delete else "Would delete (deleting is off)"
    lines = [f"{did} at the last tidy-up:", ""]
    for what, names in [("merged branches", branches), (f"nightlies older than the newest {KEEP_NIGHTLIES}", nightlies)]:
        lines += [f"**{len(names)} {what}**", "", *[f"- `{n}`" for n in names], ""]
    lines.append("I never touch `main`, `stable`, `beta`, `nightly`, unmerged branches, or stable and beta releases. If I get stuck, I comment here.")
    body = "\n".join(lines)
    print(body)
    api(f"repos/{REPO}/issues/{report_issue()}", "-X", "PATCH", "-f", f"body={body}")


def test():
    lost = ("cancelled", 0, ["The job was not acquired by Runner of type hosted even after multiple attempts"])
    ok, failed = ("success", 9, []), ("failure", 9, [])
    superseded = ("cancelled", 0, ["Canceling since a higher priority waiting request for ci exists"])
    assert verdict(1, [ok, lost, ("skipped", 0, [])]) == "restart"
    assert verdict(2, [lost, lost]) == "restart"
    assert verdict(3, [ok, lost]) == "stuck"
    assert verdict(1, [lost, failed]) == "leave", "a real failure is never retried"
    assert verdict(1, [superseded]) == "leave"
    assert verdict(1, [("cancelled", 4, [])]) == "leave", "somebody stopped it"
    assert verdict(1, [ok]) == "leave"

    merged = {("a", "1"), ("b", "1"), ("c", "1"), ("stable", "1"), ("main", "1")}
    here = [("a", "1"), ("b", "2"), ("c", "1"), ("d", "1"), ("stable", "1"), ("main", "1")]
    assert old_branches(here, merged, {"c"}) == ["a"], "not b (new commits), c (in use), d (not merged) or a channel"

    night = [(f"v2.1.0-nightly.202612{d:02}.{d}", True, f"2026-12-{d:02}T00:00:00Z") for d in range(1, 17)]
    others = [("v2.0.1", False, "2026-01-01"), ("v2.1.0-beta.1", True, "2026-01-01"), ("v2.0.0-nightly.20260101.1", False, "2026-01-01")]
    assert old_nightlies(others + night) == ["v2.1.0-nightly.20261202.2", "v2.1.0-nightly.20261201.1"]
    assert old_nightlies(night[:14]) == []
    print("ok")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["restart", run_id] if run_id.isdigit(): restart(run_id)
        case ["tidy"]: tidy()
        case ["test"]: test()
        case _: sys.exit(__doc__)
