# How it works

## Where things are

```
~/kept/                     your notes, or the folder you chose at `kept init`
  kept.db                   the whole memory, one SQLite file only you can read
  backups/                  a copy per day of writing, the last fourteen
  <family>/<project>/MEMORY.md   a short index per project, generated, for the agents that load one
~/.kept/models/             the search model
~/.kept/lib/                ONNX Runtime, which runs it
```

## The notes

Everything you write is recorded as an event that never changes: this note was created, this
paragraph added, this one replaced by that one. The note you read is built from its events. That
is why `kept history` can show every version, and why nothing is lost when two agents write to
the same note at the same time.

A write is on the disk entirely or not at all. After the first write of each day, Kept makes a
dated copy of the database.

When a fact changes, `kept supersede` writes the new note and keeps the old one, marked as
replaced. It no longer shows up in searches, but a question about it leads to the new note.

## Finding a note

The model reads a new note once, in the background or at the next search. It reads it in
passages of about 1,350 characters and again in pieces of about 500. The long ones carry the
subject, the short ones the details. From each, it takes two things:

- a **vector**, 384 numbers that place the text by its meaning;
- the **terms** it could have been written with, whether or not they appear in it. A French note
  gets English terms as well, which is how a question in one language finds a note in the other.

A question goes through the same model, and the score of a note adds up its closeness on both.
Two smaller things count too: exact words, for the error codes and names no model knows, and the
project you are in, whose notes come first when it is close.

What you get is always the long passage, even when a short piece found it. If it has to be cut,
it is cut at the end of a sentence or between two commands, and the line that introduces a
command stays with it. A `…` shows where something is missing.

## Knowing when to stay quiet

There is always a closest note, even for a question about the weather. A fixed limit does not
work: what is close in one memory is far in another. I tried, and a limit set on some memories
spoke for 99 % of the questions that had no answer in others.

So each memory sets its own. Your notes carry the questions they answer. Kept asks up to 300 of
them again, each without its own note, and looks at how close the best remaining note is. That
is what a question without an answer looks like in your memory. A result has to do better than
most of those. If fewer than fifteen of your notes carry questions, the descriptions are used
instead. With fewer than fifteen notes in all, a fixed limit has to do.

When you send a message, the agent gets the passage and the description of its note if the
result is clear, with the names of up to two more notes. If it is less clear, only names and
descriptions. If there is nothing, nothing.

## The process

The first search starts a small process that keeps the model in memory, and it stops after a
minute without a request. Searches from every agent go through it. New notes are read there too,
in the background, one reader at a time however many agents are open. Meanwhile a search answers
from what has already been read.

On my MacBook Pro M1 Pro, with 523 notes, a search takes 17 ms and the process uses 115 MB. On a
Debian machine it was 9 ms and 132 MB. Reading 1,000 notes for the first time takes between ten
and fifteen minutes.

## What goes over the network

`kept init` downloads the model from Hugging Face and ONNX Runtime from GitHub, and checks both
against hashes written in the source. `kept models use` does the same for another model. Nothing
else in Kept opens a connection. ONNX Runtime comes with a telemetry client from Microsoft: Kept
turns it off before loading the library, and a test watches the process after a search and fails
if it opens one.

What an agent reads from your notes goes to the model of that agent. If it runs in the cloud, so
do those passages.

## In the source

Each file in `src/` starts with what it does. Good places to begin:

| | |
|---|---|
| `src/store/` | the database, its events and its copies. All the SQL is there |
| `src/engine.rs` | from a question to an answer |
| `src/silence.rs` | whether a result is worth showing |
| `src/chunking.rs` | how a note is cut |
| `src/excerpt.rs` | what is shown of it |
| `src/main.rs` | the commands, the hook, the MCP server and the process |
