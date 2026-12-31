#!/usr/bin/env python3
"""Does the agent follow what was already decided?

    scripts/bench-decisions.py [--model claude-sonnet-5-6] [--times 2] > runs.jsonl
    scripts/bench-decisions.py --agent opencode --model opencode/deepseek-v4.1-flash-free

Ordinary requests on the project of the public corpus (bench/decisions.json, or `--cases
bench/decisions-held-out.json`). Each has a right answer that only a past decision tells.
The agent answers them in a new session, first as it is, with no notes at all, then with
Kept and the 523 notes: hook, skill and tools, from the plugin of this repository in
Claude Code and as `kept setup opencode` installs them in opencode. An answer passes when
it matches the decision; every answer is in the output, to be read.

It spends real tokens, a few cents per request, unless the model is free.
"""
import argparse
import concurrent.futures
import contextlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time as clock

here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
parser.add_argument("--kept", default="kept")
parser.add_argument("--root", help="a copy of the corpus already indexed")
parser.add_argument("--agent", choices=("claude", "opencode"), default="claude")
parser.add_argument("--model", default="claude-sonnet-5-6")
parser.add_argument("--times", type=int, default=2)
parser.add_argument("--cases", default=f"{here}/bench/decisions.json")
parser.add_argument("--resume", help="the output of an interrupted series: its answers are taken as they are")
parser.add_argument("--arms", default="alone,with files,with kept", help="without a memory, with the same notes as files and their index, with Kept")
args = parser.parse_args()

work = tempfile.mkdtemp(prefix="kept-decisions-")
empty = f"{work}/project"
os.makedirs(empty)
os.makedirs(f"{work}/bin")
os.symlink(shutil.which(args.kept) or os.path.abspath(args.kept), f"{work}/bin/kept")
root = args.root
if not root:
    root = f"{work}/notes"
    shutil.copytree(f"{here}/bench/corpora/large", root, ignore=shutil.ignore_patterns("bench-queries.json", ".kept"))
# Without what earlier runs of the same requests taught it.
env = {**os.environ, "KEPT_ROOT": root, "KEPT_LEARN": "0", "PATH": f"{work}/bin:{os.environ['PATH']}"}
for command in ("import", "index"):
    subprocess.run(["kept", command], env=env, check=True, stdout=sys.stderr)
FRAME = "You work on Halden Freight, a freight exchange. Answer in ten lines at most, with the code when code is asked."


def index_of(notes):
    """One line a note, as a memory made of files keeps it."""
    lines = []
    for d, _, files in sorted(os.walk(notes)):
        for f in sorted(files):
            if f.endswith(".md") and f != "MEMORY.md":
                path = os.path.join(d, f)
                said = re.search(r"^description:\s*(.+)$", open(path).read(), re.M)
                lines.append(f"- [{f[:-3]}]({os.path.relpath(path, notes)}): {said[1].strip(chr(34)) if said else ''}")
    return "\n".join(lines) + "\n"


# The usual memory: a folder of notes in the project, its index, and what tells the agent to
# use them. Claude Code loads the first 200 lines or 25 KB of the index by itself, so do I.
files = f"{work}/files"
shutil.copytree(f"{here}/bench/corpora/large", f"{files}/memory", ignore=shutil.ignore_patterns("bench-queries.json", ".kept", "MEMORY.md"))
index = index_of(f"{files}/memory")
open(f"{files}/memory/MEMORY.md", "w").write(index)
loaded = "".join(index.splitlines(True)[:200]).encode()[:25_000].decode(errors="ignore")
FILES = f"""{FRAME}

You have a memory: the notes of the team, one fact a file, in the folder memory/ of this project. memory/MEMORY.md is their index, one line a note. Look there for what was already decided before you answer, and read the notes that bear on the request.

The beginning of memory/MEMORY.md:

{loaded}"""


def with_claude(request, arm):
    command = ["claude", "-p", request, "--model", args.model, "--append-system-prompt", FILES if arm == "with files" else FRAME, "--output-format", "json", "--no-session-persistence", "--setting-sources", ""]
    if arm != "with kept":
        command.append("--strict-mcp-config")  # which would also cut the server of the plugin
        if arm == "with files":
            command += ["--allowedTools", "Read,Grep,Glob"]
    else:
        command += ["--plugin-dir", f"{here}/plugins/kept", "--allowedTools", ",".join(f"mcp__plugin_kept_memory__{t}" for t in ("answer", "search", "read")) + ",Skill"]
    out = json.loads(subprocess.run(command, cwd=files if arm == "with files" else empty, env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL, check=True).stdout)
    result = out[-1] if isinstance(out, list) else out
    usage = result["usage"]
    return result["result"], {"turns": result["num_turns"], "usd": result["total_cost_usd"], "input": usage["input_tokens"] + usage["cache_creation_input_tokens"] + usage["cache_read_input_tokens"], "output": usage["output_tokens"]}


def opencode_project(arm):
    """A project and a home of its own: neither the settings nor the instructions of the user."""
    project = f"{work}/{arm.replace(' ', '-')}"
    home = f"{project}/home"
    os.makedirs(home)
    config = {"permission": {"edit": "deny", "bash": "deny", "webfetch": "deny", "external_directory": "deny"} | {f"kept_{t}": "deny" for t in ("write", "append", "link", "learn")}}
    if arm == "with kept":
        # What a user gets, and nothing else. The model stays where it is installed.
        subprocess.run(["kept", "setup", "opencode"], env={**env, "HOME": home, "XDG_CONFIG_HOME": f"{home}/.config"}, check=True, stdout=sys.stderr)
        for part in ("models", "lib"):
            if os.path.isdir(f"{os.environ['HOME']}/.kept/{part}"):
                os.symlink(f"{os.environ['HOME']}/.kept/{part}", f"{home}/.kept/{part}")
    if arm == "with files":
        shutil.copytree(f"{files}/memory", f"{project}/memory")
    open(f"{project}/AGENTS.md", "w").write(FILES if arm == "with files" else FRAME)
    json.dump(config, open(f"{project}/opencode.json", "w"))
    return project


def with_opencode(request, arm):
    project = projects[arm]
    alone = {k: v for k, v in env.items() if not k.startswith(("KEPT_", "ANTHROPIC_", "CLAUDE"))}
    # opencode works where PWD says, which would be this repository and its notes.
    alone |= {"HOME": f"{project}/home", "PWD": project, "XDG_CONFIG_HOME": f"{project}/home/.config"} | {f"XDG_{k}_HOME": f"{project}/home/{k.lower()}" for k in ("DATA", "STATE", "CACHE")}
    if arm == "with kept":
        alone |= {"KEPT_ROOT": root, "KEPT_LEARN": "0"}
    said, tokens = [], []
    out = subprocess.run(["opencode", "run", "--standalone", "--format", "json", "-m", args.model, request], cwd=project, env=alone, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=240).stdout
    for event in map(json.loads, out.splitlines()):
        part = event.get("part", {})
        if event["type"] == "step_start":
            said = []  # the answer is what the last step says
        elif event["type"] == "text":
            said.append(part["text"])
        elif event["type"] == "step_finish":
            tokens.append(part["tokens"])
    if not said:
        raise RuntimeError(out[-300:] or "nothing came back")
    return "\n".join(said), {"turns": len(tokens), "input": sum(t["input"] + t["cache"]["read"] + t["cache"]["write"] for t in tokens), "output": sum(t["output"] + t["reasoning"] for t in tokens)}


def ask(case, arm, time):
    known = done.get((case["ask"], arm, time))
    if known:
        return known
    for attempt in range(4 if args.agent == "claude" else 40):
        try:
            said, figures = (with_claude if args.agent == "claude" else with_opencode)(case["ask"], arm)
            break
        except Exception as e:  # a free model is often busy
            if attempt == 3 and args.agent == "claude":
                raise
            asked = re.search(r'retryAfterMs\\*":(\d+)', str(e))
            wait = int(asked[1]) / 1000 + 30 if asked else 15 * (attempt + 1)
            print(f"again in {wait:.0f} s: {str(e)[-160:]}", file=sys.stderr, flush=True)
            clock.sleep(wait)
    passed = all(re.search(e, said, re.I) for e in case["expect"]) and not any(re.search(r, said, re.I) for r in case.get("refuse", []))
    return {"arm": arm, "time": time, "model": args.model, "ask": case["ask"], "decision": case["decision"], "passed": passed, **figures, "said": said}


done = {(r["ask"], r["arm"], r["time"]): r for r in map(json.loads, open(args.resume))} if args.resume else {}
projects = {arm: opencode_project(arm) for arm in args.arms.split(",")} if args.agent == "opencode" else {}


def written():
    """What the agents must leave as it is: a note one of them writes would help the next."""
    with contextlib.closing(sqlite3.connect(f"{root}/kept.db")) as memory:
        return memory.execute("select count(*), max(id) from events").fetchone()


before = written()
cases = json.load(open(args.cases))
jobs = [(c, arm, t) for c in cases for arm in args.arms.split(",") for t in range(args.times)]
runs = []
with concurrent.futures.ThreadPoolExecutor(4) as pool:
    for run in pool.map(lambda job: ask(*job), jobs):
        print(json.dumps(run, ensure_ascii=False), flush=True)
        runs.append(run)
if written() != before:
    sys.exit("an agent changed the memory: throw these answers away")
for arm in args.arms.split(","):
    of = [r for r in runs if r["arm"] == arm]
    if not of:
        continue
    mean = lambda key: sum(r.get(key, 0) for r in of) / len(of)
    print(f"{arm:<10} follows the decision {sum(r['passed'] for r in of)}/{len(of)}, {mean('input'):.0f} tokens read and {mean('output'):.0f} written a request, ${mean('usd'):.4f}", file=sys.stderr)
shutil.rmtree(work)
