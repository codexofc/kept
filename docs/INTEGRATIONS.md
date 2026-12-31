# Agents

`kept init` connects the agents it finds. To do it later:

```sh
kept setup claude-code   # or opencode, codex, gemini, cursor, windsurf
```

Running it twice changes nothing. Before a file is modified, a copy is left next to it.

| agent | tools | notes added to your message | I have run it |
|---|---|---|---|
| Claude Code | yes | yes | yes |
| opencode 2 | yes | yes | yes |
| Codex CLI | yes | yes, after you trust the hook with `/hooks` | no |
| Gemini CLI | yes | yes | no |
| Cursor | yes | no, its hook cannot add text | no |
| Windsurf | yes | no | no |

For the others, the setup follows their documentation and tests check the files it writes,
except for Windsurf. If one of them does not work for you, please tell me.

## What they get

**Tools**, through MCP: `search`, `answer`, `read`, `write`, `append`, `link` and `learn`.

**A hook**, where the agent has one. It adds the note that answers to your message, not twice in
the same session (in Gemini CLI it can come back). `KEPT_NO_HOOK=1` turns it off.

**A skill**, which tells the agent when the memory is worth a look and what deserves to be kept.

In Claude Code all three come as a plugin. You can also install it from a session:

```
/plugin install kept --marketplace codexofc/kept
```

To let Claude read your notes without asking each time, allow `mcp__plugin_kept_memory` in
`/permissions`.

## Agents without a hook

They look in the memory only when they think of it. A few lines in their instructions file
(`AGENTS.md` for most of them) help:

```markdown
Durable facts about this project are in kept. Before a task, look there with the `search` tool,
and read a note before relying on it. Keep what will still be true next month with `write`, one
fact per note, no secrets.
```

## Anything else

`kept mcp` is a standard MCP server on standard input and output. `kept answer --json` gives the
passages to a script.
