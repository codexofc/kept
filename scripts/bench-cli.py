#!/usr/bin/env python3
"""Replays the blind queries of a corpus through the real binary.

    scripts/bench-cli.py [--kept <binary>] --root <memory> [--queries <file>]

The other benchmarks call the library; this one runs `kept search` the way an agent does,
so it measures what is delivered: every signal, and the time of the call. The
memory is a copy of a corpus after `kept import`, which moves its files. The queries come
from `<root>/bench-queries.json` or `<root>/.kept/bench-queries.json`. Families are
reported apart, with the expected note first and among the five shown.
"""
import argparse
import json
import os
import statistics
import subprocess
import time

args = argparse.ArgumentParser(description=__doc__.split("\n")[0])
args.add_argument("--kept", default="kept")
args.add_argument("--root", required=True)
args.add_argument("--queries")
args = args.parse_args()

root = os.path.abspath(args.root)
queries = args.queries or next(p for p in (f"{root}/bench-queries.json", f"{root}/.kept/bench-queries.json") if os.path.exists(p))
# Without what earlier runs of the same questions taught it.
env = {**os.environ, "KEPT_ROOT": root, "KEPT_LEARN": "0"}
subprocess.run([args.kept, "stop"], env=env, capture_output=True)


def search(query):
    started = time.perf_counter()
    out = subprocess.run([args.kept, "search", "--archives", query], env=env, capture_output=True, text=True, check=True).stdout
    took = time.perf_counter() - started
    # A result line is a score, two spaces and a path.
    return [line.split("  ")[1].split(".md")[0] + ".md" for line in out.splitlines() if line[:2] in ("0.", "1.") and ".md" in line], took


search("warm up")
print(f"{'family':<14}{'cases':>6}{'first':>8}{'in five':>9}")
first, five, times = [], [], []
for family, cases in json.load(open(queries)).items():
    ranks = []
    for case in cases:
        paths, took = search(case["query"])
        times.append(took)
        ranks.append(min((paths.index(p) for p in [case["path"], *case.get("also", [])] if p in paths), default=99))
    first += [r < 1 for r in ranks]
    five += [r < 5 for r in ranks]
    print(f"{family:<14}{len(ranks):>6}{100 * sum(r < 1 for r in ranks) / len(ranks):>7.0f}%{100 * sum(r < 5 for r in ranks) / len(ranks):>8.0f}%")
print(f"{'all':<14}{len(five):>6}{100 * sum(first) / len(first):>7.0f}%{100 * sum(five) / len(five):>8.0f}%")
print(f"median {1000 * statistics.median(times):.0f} ms, slowest in twenty {1000 * statistics.quantiles(times, n=20)[-1]:.0f} ms")
