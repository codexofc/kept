// The hook of kept in opencode 2: each message gets the passages of the user's notes that
// answer it. Installed by `kept setup opencode`, with the `kept.sh` that finds the program.
import { spawn } from "node:child_process"
import { homedir } from "node:os"

function hook(sessionID, input) {
  return new Promise((done) => {
    const child = spawn("/bin/sh", [`${homedir()}/.kept/kept.sh`, "hook", "--tools"], { stdio: ["pipe", "pipe", "ignore"] })
    let out = ""
    const end = (text) => {
      clearTimeout(late)
      child.kill()
      child.stdout.destroy()
      done(text)
    }
    // The program gives up after 5 s: past that something else is wrong, and a person waits.
    const late = setTimeout(end, 6000, "")
    child.on("error", () => end(""))
    child.on("close", (code) => end(code === 0 ? out.trim() : ""))
    child.stdout.setEncoding("utf8").on("data", (data) => (out += data))
    child.stdin.on("error", () => {})
    // kept takes letters, digits and dashes, and `ses_…` has an underscore.
    child.stdin.end(JSON.stringify({ session_id: sessionID.replace(/[^a-z0-9]/gi, "-"), cwd: process.cwd(), ...input }))
  })
}

// A plain object is what `Plugin.define` returns: no package to install.
export default {
  id: "kept",
  async setup(ctx) {
    // Kept aside from the text of the message, which is what the user sees.
    await ctx.session.hook("prompt", async (event) => {
      const passages = await hook(event.sessionID, { prompt: event.prompt.text })
      if (passages) event.metadata = { ...event.metadata, kept: passages }
    })
    // And given to the model with its message, at every request: nothing of it is saved.
    await ctx.session.hook("context", (event) => {
      for (const message of event.messages) if (message.metadata?.kept) message.content.push({ type: "text", text: message.metadata.kept })
    })
    // A compaction drops what was shown: it may be shown again.
    await ctx.session.hook("compaction", async (event) => {
      await hook(event.sessionID, { hook_event_name: "SessionStart" })
    })
  },
}
