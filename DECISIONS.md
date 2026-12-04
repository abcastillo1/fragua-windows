# Decisions

## D1 — GPUI from crates.io (`gpui = "=0.2.2"`), not the Zed git repository
Zed publishes GPUI to crates.io. Using the published crate avoids cloning the Zed monorepo
(>1 GB), gives reproducible pinned builds, and keeps download size small. Revisit if a needed
fix only exists on Zed `main`. License: Apache-2.0.

## D2 — `runtime_shaders` feature
The Xcode Metal Toolchain (~700 MB) is not installed and bandwidth was limited. GPUI compiles
its Metal shaders at startup instead. Cost: part of the ~0.9 s cold start. To switch to
precompiled shaders later: `xcodebuild -downloadComponent MetalToolchain` and remove the
feature in `Cargo.toml`.

## D3 — `alacritty_terminal = "=0.26.0"` for VT emulation and PTY
Mature, maintained, used by Alacritty and Zed's terminal. Provides PTY spawning (openpty,
setsid, controlling tty), a kqueue-based reader thread, VT parser (vte), grid with bounded
scrollback, selection, alt screen, bracketed paste, OSC 52. Apache-2.0. We only write the
GPUI rendering and input mapping.

## D4 — Shell launched as `$SHELL -l`
Not through `/usr/bin/login` (Alacritty's default). Same login-shell semantics (`.zprofile`),
and the child pid is the shell itself. Env inherited from the launching terminal plus
`TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=juan-terminal` and project env.

## D5 — Option key produces characters, not Meta
Spanish and other layouts need Option for `@ # [ ] { } \ |`. Text goes through the macOS input
method (IME), so dead keys (´ + e = é) and Option characters work like Terminal.app.
Exceptions: Option+←/→ send `ESC b` / `ESC f` (word jump), Option+Backspace deletes a word.

## D6 — Single global state file
Project config lives in the app's state file instead of writing `.workspace/config.toml` into
user folders (would show up as untracked files in repositories). Reading/writing a project-local
`.workspace/config.toml` can be added later as an opt-in.

## D7 — Transparent title bar, closing the window quits
Unified title bar with traffic lights over the sidebar. Single-window app for now; closing the
window quits after saving state. Multiple windows are a later milestone.

## D8 — No file watchers, no polling
Branch labels refresh on activation events only. Future Git status uses explicit refresh +
FSEvents on `.git` only when a Git panel is visible.

## D9 — Format on save through stdin
`oxfmt --stdin-filepath` output is applied to the buffer as one undoable edit before writing,
instead of formatting the file on disk and reloading (which would wipe undo history). Unsupported
file types (oxfmt exit 1 "Unsupported file type") are saved untouched; syntax errors keep the
user's text and the lint pass reports them.

## D10 — Assets
Images render with GPUI's `img` (PNG/JPEG/GIF/WebP/BMP/TIFF). GPUI has no video/audio playback,
so media and PDFs show a file card and open in the macOS default app. Anything over 100 MB is
refused, text or not.

## D11 — Markdown live editing
The buffer is always plain Markdown. Rendering hides markers on lines not being edited (Obsidian
style). Files with ≥ 5000 lines open in Source mode to keep layout cost bounded.

## D12 — Stay awake
`IOPMAssertionCreateWithName(PreventUserIdleDisplaySleep)` while the window is key; released on
deactivation and on quit. Same mechanism as `caffeinate -d`.

## D13 — Project schedules and blocked websites live in the app (replaces focus-time)
`settings.toml` is separate from `state.toml` because the user edits it while the app keeps
rewriting the state file. Schedules only lock projects inside Fragua: no root daemon, no
moving or hiding folders. Website blocking needs root, so the managed `/etc/hosts` block is
written through `osascript … with administrator privileges`, only at launch or on save and only
when it differs; no timed (per-schedule) website blocking, which would need a privileged daemon.
Friction is asymmetric on purpose: a site removed from the list stays blocked for 24 h
(`unblock-pending.json` records when the removal was first seen), while a locked project can be
opened at once for 1 or 4 hours, or extended by an hour (`unlocked_until` in state.toml).

## D14 — Music, podcasts and videos (YouTube via yt-dlp)
Search uses `yt-dlp --flat-playlist -J` (gives view counts for the automatic filters: music ≥ 1M
views, podcasts ≥ 5k and ≥ 10 min, videos unfiltered). Playback favors instant start over
quality: `yt-dlp -g` (visionos client, ~1.5 s, fallback default clients) resolves 128 kb/s AAC, already done in
the background for the top results and the next track, and plays in a native `AVPlayer` that
doesn't wait for a buffer. googlevideo refuses ranges over 1 MiB, so AVPlayer reads through a
loopback proxy (`music_proxy.rs`) that fetches chunks on demand (256 KiB first): streaming,
nothing written to disk. Video (≤480p) is only resolved and streamed when asked, in a second
muted `AVPlayer` synced to the audio clock. No browser cookies or scraping (anonymous, so the
user's account is never at risk). With the default clients YouTube only enables a stream URL
~2 s after issuing it (visionos URLs work at once), so playback probes the URL until it answers
(≤ 6 s) instead of a fixed sleep. Songs ≤ 15 min
are kept in `music/cache/` and replayed offline; unplayed for 30 days → deleted.
Suggestions come from `music/preferences.json` (search topics per mode, `avoid`, `used`): a few
topics a day, searched in parallel; each result shows its topic with ✕ to drop it (→ `avoid`).
A LaunchAgent (`com.juan-terminal.music-preferences`, Mondays 09:00) runs
`update-preferences.sh`, where `claude -p` rewrites the topics from history/progress without
repeating `used`. Podcasts/videos keep progress (`progress.json`): finished ones are never
suggested again, unfinished ones resume. Media keys / Now Playing via MediaPlayer.framework;
global ⌃⌥Space / ⌃⌥←→ / ⌃⌥⇧←→ via Carbon hotkeys. `ureq` is reused from the WhatsApp crate's tree.

## D15 — Site blocking in Brave instead of DNS (except adult/gambling)
DNS blocking breaks everything on the Mac: YouTube in /etc/hosts would kill Fragua's
music (yt-dlp), and work.example would break work tools. So only `blocked_websites` (adult,
gambling) stays in /etc/hosts; schedules, `brave_blocked_websites` and project `websites` are
enforced only in Brave: a `brave-guard` thread lists Brave's tabs through AppleScript (1 s while
Brave is frontmost, 3 s otherwise, nothing while it isn't running, checked in-process) and sets
blocked tabs to `about:blank`. A guard script injected into each window's active tab blanks pages
with ≥ 6 adult-keyword hits of ≥ 3 different words (or an adult rating meta) and hides videos on
`brave_no_video_websites`. Trade-offs: a page can show for up to ~1 s, it only works while
Fragua runs, and Brave tab ids overflow AppleScript integers, so tabs are matched by id
as text. Moving a host from /etc/hosts to Brave releases it from the hosts file at once (it stays
blocked); Brave lists have no 24 h removal delay.

## D16 — SSH terminals survive network changes (tmux + reconnect)
A dropped connection (Wi-Fi change, sleep, VPN) used to kill the SSH tab and whatever ran in
it. Now the remote shell runs in a tmux session named after the tab (`fragua-…`, created or
reattached with `tmux new-session -A`), so builds, servers and `claude` keep running on the
server. When `ssh` exits with 255 (connection lost) the tab says "Reconnecting…" and runs the
same command again after 1, 2, 4, 8, 16, then every 30 s, reattaching to the session; "Retry
now" skips the wait. Keepalives (5 s × 3) notice a dead link in ~15 s. Guards: only after the
session had been up ≥ 10 s (a wrong password or changed host key also exits 255 and must not
loop), never for the shell's own exit (`exit`, detaching tmux), and it gives up after 30 min
down. The retry is a timer that exists only while the tab is down: no polling (D8). Closing the
tab on purpose ends its tmux session; a tab that ends by itself keeps it. Without tmux on the
server the tab is a plain shell (with a one-line note) that still reconnects, losing its state.
No mosh: it would need a second binary on both ends; tmux is usually there already.

## D17 — Claude accounts as `CLAUDE_CONFIG_DIR` slots
Switching accounts by `/logout` + `/login` every time one runs out of usage is slow. A slot is
a `CLAUDE_CONFIG_DIR` of its own under `<state dir>/claude-accounts/<name>/` (crate
`claude_accounts`), so each keeps its own login: `.credentials.json` / the Keychain entry and
`.claude.json`. Fragua never reads or copies credentials; the account menu only reads
`oauthAccount.emailAddress`. Everything else is linked to `~/.claude`: `projects/` (history, so
`claude --resume <id>` continues a conversation on another account), `ide/` (Fragua's lockfile),
plugins, skills, agents, commands, file-history, `settings.json` and `CLAUDE.md`. Links are
symlinks on Unix; on Windows folders are junctions and files hard links, because symlinks need
admin rights or Developer Mode there. A program that replaces a linked file instead of writing
it in place splits it from `~/.claude` again. The slot `default` is plain `~/.claude`.
The active account is global to the app (like the theme), saved in `state.toml`, and injected
into every terminal Fragua starts. A running shell keeps the account it started with. When a
session's statusLine reports a spent window (5 h or week at 100 %), its bar offers to continue
on the next logged-in account. That closes the tab and resumes the session in a new one; it
only happens on its own with `claude_auto_switch = true` in `settings.toml`.
Not yet verified on macOS: there Claude Code keeps the login in the Keychain, not in the
config folder, so slots only stay apart if it uses a separate Keychain entry per
`CLAUDE_CONFIG_DIR`. Check: log a second account in and confirm `default` keeps its email.

## D18 — Claude as a chat page (stream-json), next to the Claude terminal
A chat reads better than a TUI for long conversations, and pasted images and permission prompts
fit it naturally. The chat runs the real `claude` in the mode the VS Code extension and the Agent
SDK use: `-p --input-format stream-json --output-format stream-json --verbose
--include-partial-messages --permission-prompt-tool=stdio`. Crate `claude_chat` parses its
events (text deltas, assistant blocks, tool results, `can_use_tool` requests, rate limits,
result) and writes user messages (text + base64 images), `interrupt`, `set_model` and permission
replies; `app/claude_chat_view.rs` draws them as an editor-area page. The terminal stays: both
open the same sessions (`--resume`, shared `projects/`), the board's history opens them as chat.
Over SSH the same command runs through `ssh -o BatchMode=yes … "$SHELL" -lc 'cd dir && exec
claude …'`, so the protocol is unchanged; it needs a key or agent (no password prompt without a
TTY) and Claude Code installed and logged in on the server. The protocol is not a public API:
fixtures in its current shape pin it, and unknown events are ignored.

## D19 — Remote projects over one persistent SSH connection

**Context.** Working on a server folder needs more than the Servers panel: the explorer,
editor and terminals have to act on that folder, the way VS Code's Remote-SSH does. The SFTP
helpers start one `sftp` process per call. On Windows, where OpenSSH has no ControlMaster,
that means a full login every time: about 3.6 s per folder against a real VPS.

**Decision.**
- **Connection.** A remote project keeps one `ssh … sh` process per server and sends requests
  through it one at a time, with end markers (`ssh_remote::connection`). File contents travel
  as base64. Writes decode into a temp file first and then copy over the file, which keeps its
  permissions. Each request runs in a subshell. Every operation is one round trip: about
  300 ms on the same VPS, which equals its ping.
- **Paths.** The project's `root` is a local mirror path (`state/remote/<id>`) that maps 1:1
  to the server folder. The tree, open files and saves use mirror paths. Listings and file
  contents come from the server, and only opened files are cached locally. No other code
  needed a "remote path" type.
- **Hosts.** Hosts come from `~/.ssh/config` (aliases; ssh applies the rest of the entry), from
  saved servers, or as a typed `user@host[:port]`.
- **Passwords.** ssh asks through `SSH_ASKPASS`, which points to Fragua's own exe. It fetches
  the password from the running Fragua over a one-time loopback socket with a random token.
  The password is never in an environment variable, argument or file, and it is never saved.
  It is answered once, so a wrong password fails instead of looping.
- **Terminals.** They are the D16 tmux terminals, started in the project folder. Claude chats
  run on the server (D18).

**Not in v1.** No git panel, project-wide search, LSP or code-quality tools on remote projects.
The tree refreshes when a folder is expanded (D8: no polling).
## D20 — Disk space: rules first, Claude only for what the rules don't know
The "Espacio en disco" plugin finds what can go with fixed rules in `crates/disk_space`:
build output recognised by name *and* a project marker next to it (`target` + `Cargo.toml` or
`CACHEDIR.TAG`, `node_modules` + `package.json`, `build` + Gradle files, `bin`/`obj` + a
`.csproj`, …) and package caches at their known locations (pip, npm, Yarn, Gradle, Maven,
NuGet, Cargo, the temp folder, Android system images, editor and Spotify caches, the Recycle
Bin, Windows upgrade leftovers, synced folders). Each kind has one action: delete, Trash, empty
the Recycle Bin (`SHEmptyRecycleBinW`), or a written instruction where an app can't (or
shouldn't) do it: `$WINDOWS.~BT` / `Windows.old` belong to the system and go through Disk
Cleanup; a Nextcloud / OneDrive folder is moved from its sync client. The search covers every drive, skipping OS folders, so the
view is the whole machine, not only the projects open in Fragua. A rule match is certain and instant; an LLM guess is neither,
so Claude is only asked on demand, per folder, and only sees metadata (path, sizes, file counts,
dates, extensions) through `claude -p --max-turns 1 --strict-mcp-config`: no tools, no file
contents. Regenerable folders are deleted for good (moved to the Trash they would free nothing
until it is emptied, and they come back anyway); everything else goes to the Trash.
`remove::refuse` blocks drive roots, the home folder and what contains it, the user's standard
folders and OS folders whatever the UI asks. Walks never follow symlinks or Windows junctions
(profiles are full of junctions that loop back) and stop at a recognised folder. One scan per
click, no watchers (D8); the page streams results through a channel and cancels on close.

## D21 — Disk space also shows memory, installed programs and startup items
The page has tabs: Disco, Memoria, Programas, Arranque and Opinión de Claude. Each reads its data
when first shown or on "Actualizar" (one process snapshot, one registry walk), never on a timer.
The registry is read through the Win32 API in `platform` (not `reg.exe`, whose output is in the
console code page and mangles accents). Startup items are switched off the way Task Manager
does it, with the `Explorer\StartupApproved` flag (first byte `03`), so the program's own entry
is untouched and switching back on restores it; items for every user need admin rights and
are sent to Task Manager instead of elevating. "Desinstalar" runs the program's registered
uninstaller (two clicks). The opinion sends Claude names, sizes, memory figures and the disk
findings (no file contents) and shows its Markdown plan.

## D22 — WhatsApp messages become a Claude task in a chosen project
"Tarea para Claude" in a chat lets the user mark the first and last message of what a client
asked and pick the project (those linked to the chat by a label come first). Everything in
between goes to a task folder: `TAREA.md` with every message as text (voice notes with their
whisper transcription) and the media copied to `archivos/` with numbered, readable names. The
range is explicit because only the user knows where a request starts and ends; guessing it
from the chat would mix unrelated messages into the task. A Claude Code session then opens in
the project (switching to it first) with the folder added and the task as its first prompt,
told to read every file, state its understanding and ask before editing, and never commit or
push on its own. In a remote project the folder is uploaded to `~/.fragua/tareas/` on the
server, where that project's Claude runs; files over 20 MB stay on this computer and the task
says where. The selection logic and the Markdown are pure functions in `whatsapp::task`.

## D23 — Voice transcription comes set up: Fragua fetches whisper itself
Transcribing voice notes must work without the user installing anything. Bundling whisper and
a model in the installer would make Fragua ~200 MB heavier for everyone, so when WhatsApp
starts and nothing usable is found, a background thread fetches, once, into
`<data>/whatsapp/whisper/`: a pinned whisper.cpp Windows build (only `whisper-cli.exe` and its
DLLs are kept, ~11 MB, unpacked with Windows' own `tar`) and `ggml-small-q5_1.bin` (~190 MB,
good Spanish, ~400 MB RAM only while a note is transcribed). Downloads go through a `.part`
file so an interrupted one is retried next start. A Homebrew whisper or a model already on
disk is used instead when present. ffmpeg is no longer needed for voice notes: Ogg/Opus is
decoded in-process with the libopus already linked for recording (`whatsapp::audio`), downmixed
and averaged from 48 to 16 kHz. whisper runs at below-normal priority on Windows (background
QoS on macOS).

## D24 — Client requests on WhatsApp become tasks Claude works on its own, in a separate branch
In chats whose label is linked to a project (and only there), a new client message arms a
3-minute quiet timer; one scheduler thread waits on a condition variable for the earliest
deadline (no polling, D8). When it fires, the messages since the chat's cursor (voice notes
transcribed first) go to a headless Claude Haiku with no tools, which answers JSON: is this a
development request, from which message to which, title and summary (`whatsapp::autotask`,
pure and tested). The cursor always advances, so nothing is classified twice.

A request is worked at once, one task at a time: `git worktree add -b fragua/wa-<stamp>-<slug>`
next to the repository (on the server for a remote project, `~/.fragua/worktrees/`), the task
folder from `wa_task::gather`, and `claude -p --tools Read,Grep,Glob,Edit,Write
--disallowedTools Bash,WebFetch,WebSearch --strict-mcp-config --permission-mode acceptEdits`.
Client messages are untrusted input to a model with write access, so the working Claude has
no tool that runs code, reaches the network or talks to MCP servers: a manipulated message can
at worst produce a bad edit in a throwaway branch. Tests and builds run when the user continues
the same session (`claude --resume`) in a terminal from the "Tareas de clientes" page, under
their normal permissions. Nothing is committed, pushed, deployed or sent to the client; the
report ends with a suggested reply. "Descartar" removes the worktree and deletes the branch
(only `fragua/wa-…` branches). The feature is a WhatsApp plugin setting, on by default.

## D25 — Several WhatsApp accounts, all connected at once
Personal and business numbers are linked as separate devices, each with its own service
(`WhatsApp::of(account)`: its own folder, cache, session and connection), created on first use
and kept for the process. All linked accounts connect at launch, so notifications (titled with
the account's name when there is more than one) and automatic tasks (D24) work for every
account, not only the one on screen. The WhatsApp tab shows one account at a time
(`WhatsApp::global()` is the selected one, cached in memory because it is called on every
render); chips on top of the panel switch accounts, "+ Cuenta" adds one and shows its QR,
right-click renames or removes (logging it out; two clicks). An open chat keeps the account it
was opened in. The first account keeps the original folder, so existing installs move nothing;
others live in `whatsapp/accounts/<id>`. Claude's WhatsApp tools read the selected account.

## D26 — Every WhatsApp task is a worktree with its own evidence folder
Manual tasks (D22) work like the automatic ones (D24): a git worktree on a new `fragua/wa-…`
branch, next to the repository (or under `~/.fragua/worktrees` on a project's server), listed in
"Tareas de clientes" so its changes can be seen, continued or discarded. Inside it,
`.fragua-tarea/` holds `TAREA.md`, the client's files, Claude's report and the evidence it
leaves (`evidencia/`); the repository's `info/exclude` keeps it out of every commit. A project
that isn't a git repository falls back to working in place. The unattended worker is stopped
after 45 minutes (the classifier after 2), cannot edit `.claude/`, `.mcp.json`, `.git/`,
`.github/` or `.vscode/` (`Edit(...)` deny rules, checked with a real run), and the task card
warns when it changed files that run code (build and package scripts, CI), so the diff is read
before anything is built or run. A task is queued once; one discarded while waiting never runs.
A reply to an older message brings the exchange it belongs to, not just the quoted message:
two messages before it and the ones that followed while that conversation went on (no pause
over 15 minutes, at most 15), merged and tagged `#C1…` so the reply says which one it answers.
The detector sees those exchanges too.

## D27 — Suggested replies write like me, measured from my own messages
"Imita mi estilo" alone gave generic, assistant-like replies. The prompt now carries how I
actually write: my messages to this person (the tone with them: formal, friendly, slang) and
a sample from other chats (at most 25 per chat, so one busy chat doesn't set it), plus numbers
measured from them (`whatsapp::style`): how often I use emojis, "!", opening "¿", capitals and
full stops, average length, how I laugh and my usual first words. Habits I rarely use become
explicit "don't" rules. The client reply proposed by WhatsApp tasks (D22, D24) uses the same
block. Measured locally from the cache; nothing extra leaves the machine beyond the prompt.

## Dependency policy
Only crates that are already pulled by GPUI or are essential: `alacritty_terminal`, `ropey`,
`tree-sitter` + grammars, `serde`, `serde_json`, `toml`, `anyhow`, `futures`, `libc`,
`core-foundation`, `log`. All pinned in `Cargo.lock`.
