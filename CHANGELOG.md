# Changelog

## [0.8.0] - 2026-12-31

**If you use 0.7.0, please update.** ONNX Runtime, the library that runs the model, contains a
telemetry client from Microsoft. I had turned it off, but too late: it had already started. It
sent the model of the machine, its processor and system version, the kind of network, the name
of the program and a device identifier. No note, no question and no path was in the event I
read. It is now turned off before the library is loaded, and a test fails if Kept opens a
connection. If you cannot update, set `ORT_DISABLE_TELEMETRY=1`.

This version changes where the notes are and what searches them:

- **One file.** Notes live in an SQLite database, `kept.db`, with a dated copy per day of
  writing. After the update, run `kept import` once: it takes in your notes, checks them, and
  puts the original files aside. `kept export` writes them out as markdown at any time.
- **A model made for this.**
  [kept-embedding-v1](https://huggingface.co/codexofc/kept-embedding-v1) is trained on developer
  notes in English and French. It finds the right note more often, a search takes 17 ms, and the
  process uses half the memory it did. `kept init` downloads it.
- **It knows when to stay quiet.** Each memory sets its own limit, from its own notes.
- **The project you are in comes first** when two notes are close.
- **New commands**: `edit`, `move`, `delete`, `history`, `import`, `export`, `restore`, `asks`.
- **opencode, Codex CLI and Gemini CLI** get the hook and the skill, Cursor the skill. I have
  only run the first one for real.

This repository starts here. Earlier versions are no longer supported.
