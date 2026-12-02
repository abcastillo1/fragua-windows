# Remote workspace (SSH) — plan

Goal: work on a server's folder the way VS Code Remote-SSH does. Connect to a host, browse
the server's folders, open one, and get the explorer, editor, terminal and Claude chat
working on that folder.

## User flow

1. **Remote button** (bottom-left of the status bar, plus the command palette entry
   "Conectar a host…") opens the host picker:
   - hosts from `~/.ssh/config` (`Host` entries without wildcards) and the saved servers
   - a typed `usuario@host[:puerto]`
   - "Agregar nuevo host SSH…" (the existing server form)
   - "Configurar hosts SSH…" (opens `~/.ssh/config` in a tab)
2. **Connecting:** one persistent connection per server (below). If the server asks for a
   password, Fragua shows a password dialog. It is never stored.
3. **"Abrir carpeta" while connected:** a remote folder browser with a path box, a list
   (`..` and folders first), Enter or double-click to go in, and Aceptar. It starts in the
   server's home folder.
4. The folder opens as a **remote project** in the project list
   (`<host>: /home/dev/app`), and it is remembered for next time.
   - **Explorer:** the server's tree, loaded lazily one folder at a time. "Refrescar" reloads
     it, and Fragua's own writes update it (D8, no polling).
   - **Editor:** opening reads the file over the connection into a local cache; saving writes it
     back. This reuses `remote_files`.
   - **Terminal:** ssh plus tmux (D16), started in the project folder.
   - **Claude chat:** `Target::Remote { dir }` (D18), already built.
   - Not in v1: git panel, project search, LSP and code-quality tools on remote projects.
     They show "no disponible en proyectos remotos".

## Engine: `ssh_remote::Connection` (UI-agnostic, tested)

The current `list_dir` starts a new `sftp` process for each call. On Windows there is no
ControlMaster, so every folder costs a full SSH handshake (~0.5–1.5 s). Instead:

- **One `ssh -T <server> sh` process per server**, kept open. Requests go one at a time over
  its stdin with an end marker (`printf '\n\x1e%d\n' $?`).
  - list: `LC_ALL=C ls -1Ap --` style listing parsed to `RemoteEntry`. It is the POSIX form:
    no GNU-only flags, so BusyBox servers work too.
  - read: `base64 < file`. Write: `base64 -d > tmp && mv tmp file`, so saves are atomic.
  - stat, mkdir, rename and remove come later.
- Paths always go through `shell_quote`.
- The process runs on a background thread with a channel; the UI never blocks.
- Reconnect on EOF with the D16 backoff.
- **Passwords:** first try BatchMode (key or agent). If that fails with
  "Permission denied", ask once in the GUI and reconnect with `SSH_ASKPASS` set to Fragua's
  own exe in askpass mode (`fragua --askpass`) and `SSH_ASKPASS_REQUIRE=force` (OpenSSH ≥ 8.4;
  Windows ships 9.5).
  - The helper gets the password from the parent through an inherited pipe or handle, not an
    environment variable.
- **Host list:** parse `~/.ssh/config` for `Host`, `HostName`, `User`, `Port` and
  `IdentityFile`, skipping `*` and `?` patterns. An `Include` is followed one level deep.

## State

`Project.remote: Option<RemoteRoot { server: SshServer, path: String }>`. When it is set,
`root` is None and the tree, editor and terminal take the remote path.

## Commits (branch `remote-workspace`, from `remote-ssh`)

1. `ssh_remote`: ssh-config host parsing, plus tests.
2. `ssh_remote::Connection`: persistent shell protocol, list/read/write, plus tests (protocol
   parsing against fixtures, and an ignored real round-trip).
3. Askpass: password dialog and `fragua --askpass` helper.
4. Host picker and remote folder browser (palette-style pickers), plus the status-bar remote
   button.
5. Remote project: state, explorer tree, open/save, terminal cwd, Claude chat, and disabled
   panels.
6. DECISIONS D-entry, README and ARCHITECTURE.

Verification: unit tests for each engine piece, a real round-trip against VpsRJunior
(ignored test, run by hand), and screenshots from the user.
