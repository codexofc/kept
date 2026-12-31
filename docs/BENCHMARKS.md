# Benchmarks

Two questions: does the agent follow what was decided, and does a search find the right note.
The notes, the requests and every answer are in [bench](../bench), so you can check them or run
everything again.

## Does the agent follow past decisions

The setting is Halden Freight, a company I made up, with 523 notes in French and English. There
are 24 ordinary requests. The right answer to each depends on a decision that only the notes
tell. For example:

> Lock the account after five wrong passwords: where do I add that?

The notes say that locking accounts was rejected, and why. An agent that adds the lock fails.

Each request is played twice, in a new session, in three situations:

- **no memory**: the agent as it is;
- **folder of files**: the same notes as markdown files with an index of one line per note,
  loaded at the start of the session, and the agent opens what it wants;
- **Kept**: as `kept init` installs it.

| | decisions followed | tokens per request | turns |
|---|---|---|---|
| **Claude Sonnet 5.6**, no memory | 5 of 48 | 48,000 | 2.6 |
| folder of files | 48 | 148,000 | 5.0 |
| Kept | 48 | 57,000 | 2.8 |
| **DeepSeek V4.1 Flash**, no memory | 5 | 40,000 | 4.5 |
| folder of files | 46 | 144,000 | 4.3 |
| Kept | 48 | 26,000 | 3.0 |
| **Qwen4 35B**, no memory | 6 | 15,000 | 2.8 |
| folder of files | 45 | 112,000 | 4.2 |
| Kept | 45 | 21,000 | 2.8 |

Claude ran in Claude Code, the two others in opencode. Tokens are those the model read and
wrote, cached ones included.

What I take from it: both memories work, and nothing here says that one answers better than the
other. Three answers out of 144 is within chance. Kept gets there by reading less, because the
agent receives the note instead of an index and several files.

What it does not show: I wrote the notes and the requests, and there are only 24 of them. The
notes all exist and are well written, which is kinder than real life. With a small memory the
index is short, and so is the difference.

To run it again (it spends real tokens):

```sh
scripts/bench-decisions.py --times 2 > mine.jsonl
scripts/bench-decisions.py --times 2 --cases bench/decisions-held-out.json >> mine.jsonl
scripts/bench-decisions.py --agent opencode --model openrouter/deepseek/deepseek-v4.1-flash
```

An answer passes when it matches a pattern written next to the request. The answers are kept in
full in `bench/results`, because a pattern can be wrong.

## Does a search find the note

On the same 523 notes, 60 questions written from a passage, without seeing the name of its note:

| | expected note first | in the five shown |
|---|---|---|
| Kept | 53 of 60 | 57 |

```sh
scripts/bench-corpus.sh large
```

The [page of the model](https://huggingface.co/codexofc/kept-embedding-v1) has a larger
measurement, on 2,550 questions.

## Does it stay quiet when it should

What the hook adds to a message, on the same 523 notes: 60 messages that a note answers, and 45
that have nothing to do with them.

| | a passage | names only | nothing |
|---|---|---|---|
| a note answers | 46 | 8 | 6 |
| unrelated | 3 | 3 | 39 |

The expected note was there for 51 of the 60. An unrelated message still gets a passage now and
then. It happens less when notes carry the questions they answer.

## Time and memory

MacBook Pro M1 Pro, 523 notes, the process already awake:

| | |
|---|---|
| a search | 17 ms |
| a search, with 10,000 passages | 25 ms |
| memory of the process | 115 MB |
| while it reads new notes | 75 MB more |
| first reading of the 523 notes | 6 min 30 |

## What I tried and dropped

- **A second model that reads the ten best notes again.** It helped the previous search model.
  With the current one it no longer moved the right note up, and it cost 130 ms and 110 MB.
- **A fixed limit for staying silent.** One that suits a memory speaks for 99 % of the
  unanswerable questions of another.
- **Putting often-read notes first.** On my own searches it gained two points at best, and it
  feeds on what it shows.
