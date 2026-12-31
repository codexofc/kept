# Commands

`kept --help` prints the same list with every option.

## Find

| command | |
|---|---|
| `kept search <words>` | the five closest notes. `--archives` includes the ones that were replaced |
| `kept answer <question>` | the passages that answer. `-n 5` for more, `--json` for scripts |
| `kept read <name>` | a whole note |
| `kept context <topic>` | a brief on a subject, to paste into a prompt or save with `--out brief.md` |

## Write

A note has a place (`family/project`), a name, a type (`project`, `reference`, `feedback` or
`user`) and a one-line description. The body comes from standard input.

| command | |
|---|---|
| `kept write <place> <name> --type <t> --description <d>` | a new note |
| `kept append <name>` | one more paragraph |
| `kept edit <name>` | rewrite it in `$EDITOR` |
| `kept supersede <old> <new> --type <t> --description <d>` | the fact changed: write the new note, archive the old one behind it |
| `kept verify <name>` | still true today |
| `kept move <name> <place>[/<new name>]` | put it elsewhere, links follow |
| `kept link <a> <b>` | these two go together |
| `kept asks <name> "<question>" "<question>"` | the questions somebody who forgot this note would ask, one in each language. They replace the previous ones |
| `kept delete <name>` | hide it. Its history stays, unless you add `--erase` |

Kept refuses a note that contains something that looks like a secret, or that repeats an
existing note. `--force` overrides the second check only.

## Keep an eye on it

| command | |
|---|---|
| `kept check` | broken links, missing fields, paragraphs too long for the model, duplicates |
| `kept curation` | what deserves another look: old, long or nearly identical notes |
| `kept since 7` | what was written in the last seven days |
| `kept history <name>`, `kept why <name>` | how a note came to be what it is, and what cites it |
| `kept status` | which model is in use, how many notes have been read |
| `kept learn "<question>" <name>` | this note is the right answer to this question |

## Move in, move out

| command | |
|---|---|
| `kept import <folder>` | take in a folder of markdown notes |
| `kept export <folder>` | write every note as a markdown file |
| `kept restore` | list the daily copies. With a date, put one back |

## Set up

| command | |
|---|---|
| `kept init` | everything, step by step |
| `kept setup <agent>` | connect one agent, see [INTEGRATIONS.md](INTEGRATIONS.md) |
| `kept config` | the settings, see [CONFIGURATION.md](CONFIGURATION.md) |
| `kept models` | the models that work, and the one in use |
| `kept tray install` | an icon in the menu bar |
