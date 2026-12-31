#!/usr/bin/env python3
"""What the prompt hook adds to a message, when it should and when it should not.

    scripts/bench-hook.py [--kept <binary>] --root <copy of bench/corpora/large after `kept import`>

Two kinds of messages: the 60 blind questions of the large corpus, which its notes answer,
and 45 messages they have nothing to do with, the questions of the small corpus and
ordinary requests to an agent. Counts how often passages are given, how often the expected
note is among them, and their size in tokens (2.7 characters each, measured on Claude).
"""
import argparse
import json
import os
import statistics
import subprocess

here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
args = argparse.ArgumentParser(description=__doc__.split("\n")[0])
args.add_argument("--kept", default="kept")
args.add_argument("--root", required=True)
args = args.parse_args()
ORDINARY = [
    "ok vas-y continue sur la suite du plan que tu as proposé",
    "peux-tu relire ce texte et corriger les fautes d'orthographe",
    "refactor this function so that it returns early instead of nesting",
    "lance les tests et dis-moi ce qui échoue",
    "fais un commit avec un message clair",
    "explain what this regular expression matches please",
    "ajoute un bouton pour changer de thème clair ou sombre",
    "why does cargo complain about a borrowed value here",
    "améliore le design de cette page, elle est trop chargée",
    "merge the branch once the pipeline is green",
    "quelle est la différence entre un mutex et un rwlock",
    "write a haiku about databases and coffee in the morning",
    "renomme cette variable partout dans le fichier",
    "the screenshot shows the menu overlapping the title",
    "combien de temps va prendre la compilation complète",
]


def cases(corpus):
    return [c for family in json.load(open(f"{here}/bench/corpora/{corpus}/bench-queries.json")).values() for c in family]


# Without what earlier runs of the same questions taught it.
env = {**os.environ, "KEPT_ROOT": args.root, "KEPT_LEARN": "0"}


def hook(prompt):
    # Shorter than thirty characters, a prompt is not looked at.
    message = json.dumps({"prompt": prompt.ljust(31, ".")})
    return subprocess.run([args.kept, "hook"], input=message, env=env, capture_output=True, text=True).stdout


def report(name, given, expected=None):
    tokens = statistics.mean(len(g) for g in given) / 2.7
    # A mention only gives the name of the note, which is the one of its file.
    named = lambda note, text: os.path.basename(note)[:-3] in text
    found = "" if expected is None else f", the expected note {sum(any(named(note, g) for note in notes) for notes, g in zip(expected, given))} times"
    passages = sum("## " in g for g in given)
    print(f"{name}: passages for {passages} of {len(given)}, a mention for {sum(map(bool, given)) - passages}{found}, {tokens:.0f} tokens a message")


subprocess.run([args.kept, "stop"], env=env, capture_output=True)
subprocess.run([args.kept, "index"], env=env, check=True, capture_output=True)
answered = cases("large")
report("questions the notes answer", [hook(c["query"]) for c in answered], [[c["path"], *c.get("also", [])] for c in answered])
report("messages without any link ", [hook(q) for q in [c["query"] for c in cases("small")] + ORDINARY])
