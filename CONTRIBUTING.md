# Contributing

Bug reports help the most. Tell me the command, what you got, and the output of `kept version`
and `kept status`. If a search missed the right note, a made-up note and question that show the
same thing are worth more than a description. Please do not paste your real notes.

## Build and test

```sh
git clone https://github.com/codexofc/kept
cd kept
cargo build --release
cargo test
```

Tests that need the model skip themselves when it is not there. `kept init` downloads it.

Before a pull request:

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

## What I look at

- **Notes are never lost.** A change that writes to the database comes with a test that
  interrupts it.
- **Nothing goes over the network** except the downloads of `kept init` and `kept models use`.
- **Errors say what to do next.** If something falls back to another way, it says so.
- **Changes to the search are measured.** Run `scripts/bench-corpus.sh large` and
  `scripts/bench-corpus.sh small` before and after, and give me both.
- **No real data** in tests or examples: no notes, no names, no hosts.
- A new dependency needs a reason.

Code, comments and messages are in English. Commit subjects look like `fix(hook): …`. One change
per pull request, against `main`.

Contributions are under the same terms as the project, MIT or Apache-2.0.
