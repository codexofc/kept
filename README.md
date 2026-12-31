<p align="center">
  <img src="docs/logo.svg" alt="Kept, local memory for coding agents" width="520">
</p>

<p align="center">
  <a href="https://github.com/codexofc/kept/actions/workflows/ci.yml"><img src="https://github.com/codexofc/kept/actions/workflows/ci.yml/badge.svg" alt="ci"></a>
  <a href="https://github.com/codexofc/kept/releases/latest"><img src="https://img.shields.io/github/v/release/codexofc/kept?color=b7410e" alt="release"></a>
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue.svg" alt="license"></a>
</p>

Kept is a memory for coding agents that runs on your machine. You and your agents write short
notes, one fact each: a decision, a pitfall, how something is set up. When you send a message
that one of them answers, Kept hands it to the agent, without anyone asking.

I used to keep these notes in a folder of markdown files with an index. It worked well, until
there were about a thousand of them. It had become big, and keeping it tidy was a job of its
own. Many of the tools I looked at wanted a separate database, an API key or a subscription. I
wanted something small that stays on my laptop.

## What it changes

I wrote 24 ordinary requests whose right answer depends on something decided earlier, for a
made-up company with 523 notes. "Lock the account after five wrong passwords: where do I add
that?" is one of them, and the notes explain why that was rejected. Each request was played
twice, with three models.

| decisions followed, out of 48 | no memory | folder of files | Kept |
|---|---|---|---|
| Claude Sonnet 5.6 | 5 | 48 | 48 |
| DeepSeek V4.1 Flash | 5 | 46 | 48 |
| Qwen4 35B | 6 | 45 | 45 |

This is what I like most with open-weight models. On their own, DeepSeek and Qwen gave 11 right
answers out of 96. With Kept they gave 93, and DeepSeek ended level with Claude. Qwen still
missed three.

A folder of files with a good index does the job as well as Kept does. The difference is in what
the agent has to read to get there:

| tokens per request | folder of files | Kept |
|---|---|---|
| Claude Sonnet 5.6 | 148,000 | 57,000 |
| DeepSeek V4.1 Flash | 144,000 | 26,000 |
| Qwen4 35B | 112,000 | 21,000 |

With Claude that is 4.5 cents a request instead of 8.8. I wrote the requests and the notes
myself, so take the numbers as an indication. They are all in [bench](bench), with every answer,
and [docs/BENCHMARKS.md](docs/BENCHMARKS.md) says how to run them again.

## Install

```sh
curl -sSfL https://raw.githubusercontent.com/codexofc/kept/main/install.sh | sh
kept init
```

You need a Mac with Apple silicon, or Linux on x86_64 or ARM. On Windows, use WSL. There is also
`brew install codexofc/tap/kept` and `cargo install kept`.

`kept init` asks where to put your notes, downloads the search model and what runs it (about 200
MB, once) and connects the agents it finds: Claude Code, opencode, Codex CLI, Gemini CLI, Cursor
and Windsurf. [docs/INTEGRATIONS.md](docs/INTEGRATIONS.md) says what each of them gets.

If you already have a folder of notes, `kept import <folder>` takes them in and leaves your
files where they are.

## Use its own model

I strongly recommend [kept-embedding-v1](https://huggingface.co/codexofc/kept-embedding-v1), the
search model I trained for Kept. `kept init` installs it, so there is nothing to do on a new
setup. Kept is built around it: it looks for meaning and for terms at once, and the other models
only do the first.

On 2,550 questions about projects it had never seen, the right note came first 82 % of the time,
against 74 % for Kept 0.7 with Granite and a second model to sort the results. It also needs
less memory. If you come from 0.7, Granite stays in use until you switch:

```sh
kept models                        # the one in use
kept models use kept-embedding-v1
```

## Use

Agents write and read by themselves, through MCP tools. You can do the same in a terminal:

```sh
echo 'The previous token keeps working for one hour, so that requests in flight finish.' |
  kept write work/backend token-rotation --type reference \
    --description "API tokens rotate every ninety days, the old one stays valid for one hour"

kept search "how long does an old token stay valid"
```

You can ask in French about a note written in English, and the other way round. When something
changes, `kept supersede` writes the new note and keeps the old one behind it, so that a
question about what you gave up leads to what replaced it. [docs/COMMANDS.md](docs/COMMANDS.md)
lists the rest.

## How it works

Your notes live in one SQLite file. A small model, trained on developer notes in English and
French, reads each note once. A search then takes about 20 ms on my M1 Pro and uses around 120
MB of memory. The process stops a minute after the last question.

Something is always the closest match, even when nothing answers. To know when to stay quiet,
Kept compares each result with what an unanswered question looks like in your own memory. When
it is sure, the agent gets the passage. When it is less sure, only the names of up to three
notes and what they are about. [docs/HOW-IT-WORKS.md](docs/HOW-IT-WORKS.md) has the details.

Kept makes no call to a language model and sends nothing anywhere. It uses the network to
download the model and ONNX Runtime, at setup. Your agent is another matter: what it reads goes
wherever its own model runs.

## Not there yet

- Sync between machines. It is the next thing I want for myself.
- Languages other than English and French work, but I have not tuned them.
- It has mostly been used by me. If something breaks, please [open an
  issue](https://github.com/codexofc/kept/issues).

## Thanks

The search model, [kept-embedding-v1](https://huggingface.co/codexofc/kept-embedding-v1), is
built on [bekko](https://huggingface.co/hotchpotch/bekko-embedding-v1-a25m) by Yuichi Tateno and
on the sparse encoder of the [OpenSearch](https://huggingface.co/opensearch-project) team. It
runs on [ONNX Runtime](https://github.com/microsoft/onnxruntime) through
[ort](https://github.com/pykeio/ort).

MIT or Apache-2.0, at your option.
