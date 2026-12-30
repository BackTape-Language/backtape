#!/usr/bin/env python3
"""BackTape Bot. One employee, several departments, no lunch break.

    bot.py watch RUN_ID     restart a workflow run if GitHub merely had no machine; ping if it really failed.
                            Out of restarts, it has CircleCI run the Mac tests
    bot.py mac PR COMMIT RESULT  say on a pull request what CircleCI thought of it
    bot.py tidy             report merged branches and old nightlies; delete them too if BOT_DELETE=true
    bot.py ping RUN_ID      Restless Ping Spamming: say which jobs of a run failed, and why
    bot.py remind           Restless Ping Spamming: what a release three days away still lacks
    bot.py ask RUN_ID       Releases Yeeting: a stable release is ready and waits for the owner's yes
    bot.py yeet VERSION     Releases Yeeting: what is left to do once a stable release is out
    bot.py shops            Product Testing By Seniors: does every shop sell the newest release, and does it install?
    bot.py fast STABLE NEW  "Is it fast?": compare two bt programs, and the bt-feature-hypo beside each
    bot.py reply RUN_ID TASK ISSUE  answer a command the owner commented (heard by dist/bot-worker)
    bot.py test             check the rules below, offline

It never merges, never releases a stable version without the owner's yes, and never retries a test that ran and failed.
It needs `gh` and GH_TOKEN; .github/workflows/bot.yml and channels.yml run it.
A department with bad news prints `::error::` lines and fails; Restless Ping Spamming passes them on.
"""
import base64, datetime, json, os, re, subprocess, sys, tempfile, time, urllib.request
from urllib.parse import quote

REPO = os.environ.get("GITHUB_REPOSITORY", "BackTape-Language/backtape")
OWNER = "turtle170"  # who to tell when it is stuck
KEEP_BRANCHES = {"main", "stable", "beta", "nightly", "gh-pages"}
KEEP_NIGHTLIES = 14
RESTARTS = 2
TITLE = "BackTape Bot report"
NIGHTLY = re.compile(r"v\d+\.\d+\.\d+-nightly\.\d{8}\.\d+")
NO_MACHINE = "was not acquired by Runner"
SLOWER = 1.25  # how much slower counts, if it is also 2 ms or more
QUIET_DAYS = 7  # the same complaint is not repeated for this long
CIRCLECI = "https://circleci.com/api/v2/"
CIRCLECI_PROJECT = "project/circleci/UKZEMjA8B4je2oqGjyfq2o/RwgkKxgYETu45oEUpwNXSf"
CIRCLECI_ACCOUNT = "omvgxxtzz@mozmail.com"  # its public pages show who starts a run, so only this one may
CIRCLECI_TESTS = "5bfdf10b-2350-4e2f-b837-4b7ba7538ac8"  # its name for .circleci/config.yml
HYPO = "deep+simd+cpu"  # the parts whose programs still do the work when they run, so that there is something to time


def verdict(attempt, jobs):
    """What to do about a finished run. jobs: [(conclusion, steps run, GitHub's notes)]."""
    bad = [j for j in jobs if j[0] not in ("success", "skipped", "neutral")]
    if any(c in ("failure", "timed_out") for c, _, _ in bad):
        return "failed"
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


def slower(old, new):
    """Names that take clearly longer in new. old, new: {name: seconds}"""
    return {n for n in old if n in new and new[n] > old[n] * SLOWER and new[n] - old[n] >= 0.002}


def is_repeat(text, comments):
    """Whether a comment already says this, give or take numbers (run ids, seeds, times)."""
    plain = lambda t: re.sub(r"\d+", "", t).strip()
    return plain(text) in map(plain, comments)


def release_due(today):
    """The channel that releases in three days, if any."""
    return {1: "stable", 15: "beta"}.get((today + datetime.timedelta(days=3)).day)


def changelog_gap(channel, text, last):
    """What is wrong with the newest section of the changelog for a release after `last`, if anything."""
    major, minor, patch = map(int, last.removeprefix("v").split("."))
    head = re.search(r"^## (.*)", text, re.M)
    found = re.match(r"(\d+)\.(\d+)\.(\d+)\b", head[1]) if head else None
    if not found or tuple(map(int, found.groups())) not in ((major, minor + 1, 0), (major, minor, patch + 1)):
        return f"the newest section of `CHANGELOGS.md` is not about {major}.{minor + 1}.0"
    if channel == "stable" and "not released" in head[1]:
        return "`CHANGELOGS.md` still says \"not released yet\""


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


def ping(text, always=False):
    issue = report_issue()
    since = (datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=QUIET_DAYS)).strftime("%Y-%m-%dT%H:%M:%SZ")
    text = f"@{OWNER} {text}"
    if not always and is_repeat(text, [c["body"] for c in pages(f"repos/{REPO}/issues/{issue}/comments?since={since}&per_page=100")]):
        return print("already said this week:", text)
    api(f"repos/{REPO}/issues/{issue}/comments", "-f", f"body={text}")


def jobs_of(run_id):
    """[(name, conclusion, steps run, GitHub's notes)]"""
    jobs = []
    for page in api(f"repos/{REPO}/actions/runs/{run_id}/jobs?per_page=100", "--paginate", "--slurp"):
        for j in page["jobs"]:
            notes = []
            if j["conclusion"] in ("cancelled", "failure", "timed_out"):
                notes = [a["message"] or "" for a in pages(f"repos/{REPO}/check-runs/{j['id']}/annotations") if a["annotation_level"] == "failure"]
            jobs.append((j["name"], j["conclusion"], len(j["steps"]), notes))
    return jobs


def complaint(run, jobs):
    lines = [f"[{run['name']}]({run['html_url']}) ({run['event']}) failed:", ""]
    for name, conclusion, _, notes in jobs:
        if conclusion in ("failure", "timed_out"):
            lines.append(f"- **{name}**")
            why = [n for n in notes if not n.startswith("Process completed with exit code")]
            # In a code block nothing in the text can mention anybody or become a link.
            lines += ["  ```", *["  " + x for n in why for x in n.replace("`", "'")[:600].splitlines()], "  ```"] if why else []
    return "\n".join(lines)


def alarm(run_id):
    run = api(f"repos/{REPO}/actions/runs/{run_id}")
    ping(complaint(run, jobs_of(run_id)))


HELP = """I take orders from one person, in a comment with nothing else in it:

- `/fuzz` runs 800 random programs, and more with Hyper-O. On a pull request it uses that pull request's code.
- `/fast` compares speed with the last stable release. Same rule.
- `/shops` checks that every shop sells the newest release.
- `/help` is this. You found it."""
GOOD = {
    "fuzz": "All 800 random programs behaved, and so did the ones for Hyper-O. Pest Control has gone home early.",
    "fast": "Is it fast? Yes.",
    "shops": "Every shop has the newest release. The Seniors asked for a chair.",
}


def answer(task, run, jobs):
    if task == "help":
        return HELP
    ran = [j for j in jobs if j[1] not in (None, "skipped")]  # None: the job that is writing this
    if any(j[1] in ("failure", "timed_out") for j in ran):
        return complaint(run, ran)
    if not ran or any(j[1] != "success" for j in ran):
        return f"`/{task}` did not finish, so I have no opinion. [The run]({run['html_url']})"
    return f"{GOOD[task]} [The run]({run['html_url']})"


def reply(run_id, task, issue):
    text = answer(task, api(f"repos/{REPO}/actions/runs/{run_id}"), jobs_of(run_id))
    api(f"repos/{REPO}/issues/{issue}/comments", "-f", f"body={text}")


def circleci(sha, send=None):
    """Starts the Mac tests of this commit on CircleCI. Gives whether it agreed."""
    headers = {"Circle-Token": os.environ.get("CIRCLECI_TOKEN", ""), "Content-Type": "application/json", "User-Agent": "backtape-bot"}

    def ask(path, body=None):
        data = json.dumps(body).encode() if body else None
        with urllib.request.urlopen(urllib.request.Request(CIRCLECI + path, data, headers), timeout=60) as r:
            return json.load(r)

    send = send or ask
    try:
        me = send("me")
        if CIRCLECI_ACCOUNT not in (me.get("login"), me.get("name")):
            print("::error::CIRCLECI_TOKEN belongs to another account, so nothing was started")
            return False
        body = {"definition_id": CIRCLECI_TESTS, "config": {"branch": "main"}, "checkout": {"branch": "main"}, "parameters": {"commit": sha}}
        run = send(f"{CIRCLECI_PROJECT}/pipeline/run", body)
        print("CircleCI started run", run.get("number"))
        return "id" in run
    except (OSError, ValueError) as e:
        print("CircleCI said no:", e)
        return False


def mac(pr, sha, result):
    if result == "success":
        text = f"GitHub had no Mac, so CircleCI ran the Mac tests on {sha}. They **passed**. `test (macos-latest)` stays red: it is a matter of principle."
    else:
        text = f"@{OWNER} GitHub had no Mac, so I asked CircleCI to run the Mac tests on {sha}. They did not pass, or did not finish."
    api(f"repos/{REPO}/issues/{pr}/comments", "-f", f"body={text}")


def elsewhere(run, ours):
    """Has the Mac tests of a run that never got a Mac done by CircleCI. Gives whether that is under way."""
    if ours and run["event"] == "pull_request" and run["pull_requests"]:
        if not circleci(run["head_sha"]):
            return False
        with open(os.environ["GITHUB_OUTPUT"], "a") as f:
            f.write(f"commit={run['head_sha']}\npr={run['pull_requests'][0]['number']}\n")
        return True
    channel = scheduled_channel(run)
    if not channel:
        return False
    if not circleci(api(f"repos/{REPO}/branches/{channel}")["commit"]["sha"]):
        return False
    api(f"repos/{REPO}/actions/workflows/channels.yml/dispatches", "-f", "ref=main", "-f", f"inputs[channel]={channel}", "-f", "inputs[mac_tests]=circleci")
    return True


def scheduled_channel(run):
    """The channel that a scheduled run of Channels releases. The crons are in channels.yml."""
    if run["name"] == "Channels" and run["event"] == "schedule":
        return {"01": "stable", "15": "beta"}.get(run["created_at"][8:10])


def watch(run_id):
    run = api(f"repos/{REPO}/actions/runs/{run_id}")
    if run["status"] != "completed":
        return print("already running again")
    jobs = jobs_of(run_id)
    do = verdict(run["run_attempt"], [j[1:] for j in jobs])
    print(f"{run['name']} {run['html_url']} attempt {run['run_attempt']}: {do}")
    if do == "leave":
        return
    if do == "failed":  # a pull request shows its own failures
        return None if run["event"] == "pull_request" else ping(complaint(run, jobs))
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
    if elsewhere(run, source == REPO):
        return print("CircleCI is on it")
    text = f"GitHub had no machine for [{run['name']}]({run['html_url']}) {run['run_attempt']} times, so I stopped trying."
    if source == REPO and run["event"] == "pull_request" and re.fullmatch(r"[\w./-]+", run["head_branch"]):
        text += f" To test it on another Mac: `mac-backup {run['head_branch']}`"
    ping(text)


def exists(path):
    try:
        return api(path)
    except subprocess.CalledProcessError:
        return None


def remind(today=None):
    today = today or datetime.datetime.now(datetime.timezone.utc).date()
    channel = release_due(today)
    if not channel:
        return print("no release in three days")
    missing = []
    branch = exists(f"repos/{REPO}/branches/{channel}")
    if not branch:
        missing.append(f"there is no `{channel}` branch, so nothing will be released")
    else:
        sha = branch["commit"]["sha"]
        last = api(f"repos/{REPO}/releases/latest")["tag_name"]
        if not api(f"repos/{REPO}/compare/{last}...{sha}")["ahead_by"]:
            missing.append(f"`{channel}` has nothing newer than {last}")
        checks = api(f"repos/{REPO}/commits/{sha}/check-runs?per_page=100")["check_runs"]
        good = {c["name"] for c in checks if c["conclusion"] == "success"}
        tests = {c["name"] for c in checks if c["name"].startswith("test (")}
        if not tests or tests - good:
            missing.append("not every test has passed on its newest commit" + "".join(f", `{t}`" for t in sorted(tests - good)))
        if channel == "beta" and not exists(f"repos/{REPO}/contents/NEWLOG.md?ref={sha}"):
            missing.append("`NEWLOG.md` is missing, and a beta is not released without one")
        changes = exists(f"repos/{REPO}/contents/CHANGELOGS.md?ref={sha}")
        gap = changelog_gap(channel, base64.b64decode(changes["content"]).decode() if changes else "", last)
        missing += [gap] if gap else []
    day = today + datetime.timedelta(days=3)
    lines = [f"The {channel} release is due on {day:%d %B}.", ""] + ([f"- {m}" for m in missing] or ["Nothing is missing. I checked twice, which is once more than planned."])
    waiting = [f"#{p['number']}" for p in pages(f"repos/{REPO}/pulls?state=open&per_page=100") if not p["draft"]]
    lines += ["", f"Pull requests still open: {', '.join(waiting)}."] if waiting else []
    ping("\n".join(lines))


def ask(run_id):
    ping(f"A stable release is built from sources, tested, and waiting by the door. It leaves when you approve it: https://github.com/{REPO}/actions/runs/{run_id}", always=True)


def yeet(version):
    api(f"repos/{REPO}/actions/workflows/pages.yml/dispatches", "-f", "ref=main")  # a release made by a workflow does not start it
    ping("\n".join([
        f"{version} has been yeeted. The playground is being rebuilt, and Homebrew and Scoop restock themselves within three hours.",
        "",
        "Left for human hands:",
        "",
        "- [ ] crates.io",
        "- [ ] PyPI",
        "",
        "Once every shop has it, the Seniors will try to install it.",
    ]), always=True)


def fetch(url):
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "backtape-bot"}), timeout=60) as r:
        return r.read().decode()


def shops():
    release = api(f"repos/{REPO}/releases/latest")
    want = release["tag_name"].removeprefix("v")
    raw = "https://raw.githubusercontent.com/BackTape-Language"
    sells = {
        "Homebrew": lambda: re.search(r'version "([^"]+)"', fetch(f"{raw}/homebrew-tap/HEAD/Formula/backtape.rb"))[1],
        "Scoop": lambda: json.loads(fetch(f"{raw}/scoop-bucket/HEAD/bucket/backtape.json"))["version"],
        "PyPI": lambda: json.loads(fetch("https://pypi.org/pypi/backtape/json"))["info"]["version"],
        "crates.io": lambda: json.loads(fetch("https://crates.io/api/v1/crates/backtape"))["crate"]["max_stable_version"],
    }
    wrong = []
    for shop, version in sells.items():
        try:
            got = version()
        except Exception as e:  # a shop that is down is also news
            got = f"no answer ({e})"
        print(f"{shop}: {got}")
        if got != want:
            wrong.append(f"{shop}: {got}, not {want}")
    age = datetime.datetime.now(datetime.timezone.utc) - datetime.datetime.fromisoformat(release["published_at"])
    if wrong:
        if age < datetime.timedelta(days=1):
            return print("the release is under a day old; the shelves are still being stocked")
        for w in wrong:
            print(f"::error::{w}")
        sys.exit(1)
    if not api(f"repos/{REPO}/actions/workflows/smoke.yml/runs?created=>{release['published_at']}&per_page=1")["total_count"]:
        api(f"repos/{REPO}/actions/workflows/smoke.yml/dispatches", "-f", "ref=main")
        print("started the install check")


def many_functions():
    """A program of 1,000 functions, to time the compiler rather than its start-up."""
    fs = [f"fn work{i}(a: int, b: int) -> int {{\n    x := a\n    for k in 0..5 {{ x = (x * {3 + i % 97} + b + k) % 1000003 }}\n    x\n}}\n" for i in range(1000)]
    return "".join(fs) + "s := 1\n" + "".join(f"s = work{i}(s, {i})\n" for i in range(1000)) + "print! s\n"


def fast(stable, new):
    here = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "benches", "compare")
    bts = {"stable": os.path.abspath(stable), "new": os.path.abspath(new)}
    hypos = {who: h for who, bt in bts.items() if os.path.exists(h := os.path.join(os.path.dirname(bt), "bt-feature-hypo"))}

    def seconds(cmd):
        t = time.perf_counter()
        subprocess.run(cmd, check=True, cwd=work, stdout=subprocess.DEVNULL)
        return time.perf_counter() - t

    def measure(names):
        """Best of 7, the two taking turns, so a slow moment on the machine hits both."""
        best = {w: {} for w in bts}
        for _ in range(7):
            for name in names:
                for who, bt in bts.items():
                    exe = os.path.join(work, f"{name}-{who}")
                    jobs = [("compile", [bt, "build", f"{name}.bt", "-o", exe]), ("run", [exe])]
                    if who in hypos and name != "many":
                        if not os.path.exists(exe + "-hypo"):
                            subprocess.run([hypos[who], "build", "--hypo", HYPO, f"{name}.bt", "-o", exe + "-hypo"], check=True, cwd=work, stdout=subprocess.DEVNULL)
                        jobs.append(("hypo", [exe + "-hypo"]))
                    for what, cmd in jobs:
                        key = f"{what} {name}"
                        best[who][key] = min(best[who].get(key, 1e9), seconds(cmd))
        # Without a Hyper-O in the last stable, the new one must at least not be slower than doing nothing.
        for key in [k for k in best["new"] if k.startswith("hypo ")]:
            best["stable"].setdefault(key, best["new"][key.replace("hypo", "run", 1)])
        return best["stable"], best["new"]

    with tempfile.TemporaryDirectory() as work:
        names = ["many"] + sorted(f[:-3] for f in os.listdir(here) if f.endswith(".bt") and f != "lines.bt")  # lines needs a big file
        for name in names:
            text = many_functions() if name == "many" else open(os.path.join(here, f"{name}.bt")).read()
            with open(os.path.join(work, f"{name}.bt"), "w") as f:
                f.write(text)
        old, now = measure(names)
        for key in old:
            print(f"{key:18} stable {old[key] * 1000:8.1f} ms   new {now[key] * 1000:8.1f} ms   {now[key] / old[key]:.2f}x")
        slow = slower(old, now)
        if slow:  # once is a coincidence
            old, now = measure(sorted({k.split()[1] for k in slow}))
            slow &= slower(old, now)
        for key in sorted(slow):
            print(f"::error::{key}: {old[key] * 1000:.1f} ms in the last stable, {now[key] * 1000:.1f} ms now")
    print("Is it fast? " + ("Not as fast as it was." if slow else "Yes."))
    sys.exit(1 if slow else 0)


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
    lines = [
        "BackTape Bot's departments:",
        "",
        "- **Pest Control Department** releases 4,000 random programs every night, and thousands more with Hyper-O, and is disappointed when they all behave.",
        "- **Releases Yeeting Department** releases beta on the 15th and stable on the 1st. Stable needs a signature from upstairs. crates.io and PyPI are carried over by hand.",
        "- **Restless Ping Spamming** reports failures and upcoming releases. It repeats itself at most once a week, following feedback.",
        "- **Product Testing By Seniors** installs each release the way the README says. They read the whole README first.",
        "- **\"Is it fast?\"** asks one question a night and does not accept \"it depends\".",
        "",
        f"{did} at the last tidy-up:",
        "",
    ]
    for what, names in [("merged branches", branches), (f"nightlies older than the newest {KEEP_NIGHTLIES}", nightlies)]:
        lines += [f"**{len(names)} {what}**", "", *[f"- `{n}`" for n in names], ""]
    lines.append("I never touch `main`, `stable`, `beta`, `nightly`, unmerged branches, or published stable and beta releases. Bad news arrives as a comment.")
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
    assert verdict(1, [lost, failed]) == "failed", "a real failure is never retried"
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

    assert slower({"a": 0.100, "b": 0.100, "c": 0.004, "d": 1}, {"a": 0.130, "b": 0.120, "c": 0.0055}) == {"a"}
    assert is_repeat("seed 12 differs", ["seed 9034 differs\n"]) and not is_repeat("a differs", ["b differs"])
    day = datetime.date
    assert [release_due(d) for d in (day(2026, 12, 29), day(2027, 2, 26), day(2027, 1, 12), day(2027, 1, 13))] == ["stable", "stable", "beta", None]
    log = "# Changelogs\n\ntext\n\n## 2.2.0{}\n\n## 2.1.0 (2026-12-27)\n"
    assert changelog_gap("stable", log.format(" (2027-02-01)"), "v2.1.0") is None
    assert "not released" in changelog_gap("stable", log.format(" (not released yet)"), "v2.1.0")
    assert changelog_gap("beta", log.format(" (not released yet)"), "v2.1.0") is None
    assert "not about 2.3.0" in changelog_gap("stable", log.format(""), "v2.2.0") and changelog_gap("beta", "", "v2.1.0")
    assert changelog_gap("stable", "## 2.1.1 (2027-01-05)", "v2.1.0") is None
    due = {"name": "Channels", "event": "schedule", "created_at": "2027-02-01T03:20:00Z"}
    assert scheduled_channel(due) == "stable" and scheduled_channel({**due, "created_at": "2027-01-15T05:17:00Z"}) == "beta"
    assert not scheduled_channel({**due, "event": "push"}) and not scheduled_channel({**due, "name": "CI"})
    sent = []
    def pretend(who):
        return lambda path, body=None: sent.append(path) or ({"login": who} if path == "me" else {"id": "x", "number": 1})
    assert circleci("a", pretend(CIRCLECI_ACCOUNT)) and sent == ["me", f"{CIRCLECI_PROJECT}/pipeline/run"]
    sent.clear()
    assert not circleci("a", pretend("somebody else")) and sent == ["me"], "nothing may start in another name"
    said = complaint({"name": "CI", "html_url": "u", "event": "push"}, [("x", "failure", 3, ["Process completed with exit code 1.", "bad ``` @someone"]), ("y", "success", 3, [])])
    assert "@someone" in said and said.count("```") == 2 and "y" not in said.split("failed:")[1].replace("someone", ""), said
    run = {"name": "BackTape Bot", "html_url": "u", "event": "workflow_dispatch"}
    good, me = ("Pest Control Department (x)", "success", 5, []), ("reply", None, 2, [])
    assert answer("fuzz", run, [good, me, ("fast", "skipped", 0, [])]).startswith(GOOD["fuzz"])
    assert "seed 5" in answer("fuzz", run, [good, ("b", "failure", 5, ["seed 5 differs"]), me])
    assert "did not finish" in answer("fuzz", run, [good, ("b", "cancelled", 0, []), me])
    assert "did not finish" in answer("fast", run, [me])
    assert all(f"`/{t}`" in HELP for t in [*GOOD, "help"])
    print("ok")


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["watch", run_id] if run_id.isdigit(): watch(run_id)
        case ["ping", run_id] if run_id.isdigit(): alarm(run_id)
        case ["reply", run_id, task, issue] if run_id.isdigit() and issue.isdigit() and task in [*GOOD, "help"]: reply(run_id, task, issue)
        case ["remind"]: remind()
        case ["mac", pr, sha, result] if pr.isdigit() and re.fullmatch(r"[0-9a-f]{40}", sha): mac(pr, sha, result)
        case ["ask", run_id] if run_id.isdigit(): ask(run_id)
        case ["yeet", version] if re.fullmatch(r"\d+\.\d+\.\d+", version): yeet(version)
        case ["shops"]: shops()
        case ["fast", stable, new]: fast(stable, new)
        case ["tidy"]: tidy()
        case ["test"]: test()
        case _: sys.exit(__doc__)
