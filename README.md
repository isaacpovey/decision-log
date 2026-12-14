# decision-log

A live feed of the decisions [T3 Code](https://github.com/pingdotgg/t3code) agents make that the ticket or your instructions didn't cover. It lets you check what an agent is doing while it runs, without reading the whole thread.

## Reading the feed

The app uses the first portrait display it finds. **Aa** cycles through three text sizes. New entries wait behind **↑ new** while you read. **Return** takes you back to your original position, even after several jumps to new entries. The top decision, scroll offset, expanded entries, filters and text size survive a restart.

- Click a summary to resolve it. Click again to reopen it. **Last checked** marks the most recently resolved entry that is still resolved.
- **Details** expands the full reason, instruction, decision, context and alternatives without changing review status. **Resolve this & older matches** applies only to rows matching the current filters.
- Use **Open** and **Resolved** to separate outstanding decisions from reviewed ones. Filter further by instructions, action, undo cost, checkout or thread. **Hide easy** is under **Undo cost**.
- A decision can be within the brief, rely on an assumption, expand the brief or conflict with an instruction. The agent reports the planned action, its scope and how to reverse it. These are the agent’s assessments, not evidence that an action ran. Older entries retain their original undo cost and show **Scope unreported**.

## How it works

- `decision-log-mcp`: a stdio MCP server with one tool, `record_decision`. Its server instructions tell agents when they must call it. It tags each decision with the agent's T3 thread (`T3CODE_THREAD_ID`, which T3 sets on every agent process), working directory and git branch.
- `decision-log`: a native macOS window built with [gpui](https://gpui.rs). It checks for new decisions every 750ms and shows the newest first. Click a thread id to filter to that thread. "Open thread in T3" opens `t3code://threads/<environmentId>/<threadId>`.

Both use one SQLite file at `~/Library/Application Support/decision-log/decisions.sqlite`. Set `DECISION_LOG_DB` to use a different file.

## Setup

Needs macOS, Xcode (for the Metal shader compiler) and a recent stable Rust.

```bash
./build-app.sh
open "target/release/Decision Log.app"
```

In T3 Code, add a stdio MCP server named `decision-log`. Its command is the absolute path to `target/release/decision-log-mcp`, with no arguments. After upgrading, newly started MCP processes advertise the new fields. Existing processes can keep writing the old format until they restart.

Agents may treat MCP server instructions as optional, so it helps to add the rule to your `AGENTS.md` as well:

```markdown
When the `record_decision` tool is available, you must call it for every decision the ticket,
my instructions or the repo's conventions didn't already settle. Call it at the moment you
decide, before acting on it, once per decision.
```

## Limitations

- "Open thread" only works for threads on this machine. It reads the environment id from `~/.t3/userdata/environment-id`.
- There is no interrupt button. T3 only offers interrupt as the `t3_thread_interrupt` tool on its `/mcp` endpoint, and that needs an MCP client credential obtained through OAuth.

## Development

```bash
cargo test
cargo clippy --all-targets
```

## License

MIT. See [LICENSE](LICENSE).
