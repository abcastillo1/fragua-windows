# Claude chat (graphical) — plan

Status: proposed. Branch `claude-chat` (on top of `claude-accounts`).

## Goal

A Claude Code conversation as a native chat page, like the VS Code extension: streamed answers
with markdown, collapsible tool rows, permission prompts with Allow/Deny, pasted images, model
and effort in the input, a list of conversations, and the same chat against a server over SSH.
The Claude terminal stays: both are views of the same sessions (`~/.claude/projects`), so a
conversation can be opened in either one.

## How it talks to Claude Code

Same protocol the VS Code extension and the Agent SDK use (checked in extension 2.1.333):

```
claude --output-format stream-json --verbose --input-format stream-json
       --include-partial-messages --permission-prompt-tool=stdio
       [--resume <id>] [--model <m>]
```

* stdin, one JSON per line: `{"type":"user","message":{"role":"user","content":[text, image…]}}`
  (images as base64 `image` blocks) and `control_request`s from us: `initialize`, `interrupt`,
  `set_model`, `set_permission_mode`, `set_max_thinking_tokens`.
* stdout: `system/init` (session id, model, tools), `stream_event` (text deltas),
  `assistant` / `user` (tool_use / tool_result blocks), `result` (cost, usage, error), and
  `control_request` `can_use_tool` from Claude, answered with `control_response`
  `{behavior:"allow", updatedInput}` or `{behavior:"deny", message}`.
* Local: the process gets the active account's `CLAUDE_CONFIG_DIR` (D16) like the terminals.
* SSH: the same command through `ssh <base_options> host -- cd <dir> && claude …`; stdin and
  stdout are the ssh pipes, so the protocol does not change. Images travel inline (base64).
  The server needs Claude Code installed and logged in; accounts there are the server's own.

## Pieces

1. **Crate `claude_chat`** (UI-agnostic, tested, no new deps besides `serde_json`):
   * `protocol`: parse stdout lines into `Event`s; build stdin lines (user message, control
     requests, permission replies). Fixture tests with captured lines.
   * `transcript`: fold events into a list of items (user msg, assistant text, tool call with
     its result, permission request, error, turn summary). Also loads a saved session's
     `.jsonl` so `--resume` shows the earlier conversation.
   * `session`: spawns the process (local `Command` via `platform::command`, or ssh), a reader
     thread feeding an event channel, a writer; `interrupt`, `send`, `answer_permission`,
     `kill` on drop. No polling (D8): events arrive on the channel.
2. **`app/chat_view.rs`**: the page (opened with `editor_view::Page`, like plugin pages):
   message list with markdown (reusing Fragua's markdown renderer), tool rows (Edit/Write show
   a diff with the existing diff view, Bash shows command + output), permission card,
   input with image paste (clipboard), model / effort / account chips, stop button.
3. **Conversation list**: the board's history (already built) opens a session as chat; a
   "New chat" button. Chats show in the Claude sessions board like terminals.
4. **Settings**: `startup_terminals` gains `chat`; the + menu of the terminals gets "Claude
   (chat)"; a server row gets "Chat with Claude here".
5. **Docs**: D18 in DECISIONS (protocol, coexistence with the terminal, SSH), README,
   ARCHITECTURE.

## Order of work (each step builds, tests and is committed)

1. `claude_chat::protocol` + fixtures (capture real lines from one short local run).
2. `transcript` (+ loading a `.jsonl`).
3. `session` local process; integration test behind `#[ignore]` (needs a logged-in claude).
4. Chat page: messages, streaming, tool rows, stop, send.
5. Permissions (`can_use_tool` card).
6. Images (paste → base64 block).
7. Model / effort / account chips; resume from history; "New chat".
8. SSH transport; "Chat with Claude here" on servers.
9. Settings, docs, D18.

## Out of scope for this version

Slash-command menu, plan mode UI, checkpoints/rewind, MCP management UI, @-file mentions
(text works; a picker can come later), remote account switching.

## Risks

* The stream-json protocol is not a stable public API: pin behaviour with fixture tests and
  keep unknown event types harmless (shown as nothing, logged).
* Permissions: an unanswered `can_use_tool` blocks the turn — the card must always be visible
  and survive scrolling; closing the page denies pending requests.
* SSH: a dropped connection ends the process; the chat offers "Reconnect" which resumes the
  session (`--resume`) — nothing is lost because the session is saved on the server.
* Size: this is the largest feature so far; each step above lands separately.
