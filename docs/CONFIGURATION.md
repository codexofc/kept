# Configuration

Kept works without any of this. Settings are environment variables. `kept config set` keeps them
in `~/.kept/env`, which every agent then uses. A variable set in the environment wins.

```sh
kept config set KEPT_IDLE 600
kept config unset KEPT_IDLE
```

| setting | default | |
|---|---|---|
| `KEPT_ROOT` | chosen at `kept init`, else `~/kept` | where your notes are |
| `KEPT_MODEL` | `~/.kept/models/kept-embedding-v1` | the search model |
| `KEPT_IDLE` | `60` | seconds before the process stops by itself, or `never` |
| `KEPT_NO_DAEMON` | | never keep a process running. Each search then loads the model |
| `ORT_DYLIB_PATH` | `~/.kept/lib` | another copy of ONNX Runtime |

## What the agent receives

| setting | default | |
|---|---|---|
| `KEPT_NO_HOOK` | | add nothing to your messages |
| `KEPT_HOOK_CHARS` | `700` | the longest passage added to a message, in characters. The line that introduces a command comes on top |
| `KEPT_HOOK_LEN` | `30` | shorter messages are ignored |

## Search

| setting | default | |
|---|---|---|
| `KEPT_OPEN_PROJECT` | `1` | put the notes of the project you are in first. `0` turns it off |
| `KEPT_LEARN` | `1` | put a little higher the notes you opened for similar questions. `0` ignores that |
| `KEPT_WORDS` | `0.05`, `0.15` with another model | how much exact words count next to the meaning |
| `KEPT_DUP` | `0.86`, `0.90` with another model | above this closeness, a new note is refused as a duplicate |

## Questions written by a model of yours

A note is easier to find when it carries the questions it answers. Agents write them with the
note. For older notes, Kept can ask a command of your choice, for example a local model:

```sh
kept config set KEPT_QUESTIONS_CMD "ollama run qwen2.5:3b"
kept index
```

The command gets a prompt with the paragraph on standard input, and prints one question a line.
Each paragraph goes through it once. This is the only place where Kept runs a language model,
and only if you set it.
