# TermGate

A lightweight, offline, cross-platform SSH workspace that keeps your data on your own machine — terminal, tunnels and SFTP, all in one window.

A standalone SSH workspace built with Rust + egui. Real SSH connections, an interactive terminal, local port-forwarding tunnels and SFTP file management all work today.

[中文](README.md) · English

## Screenshots

The screenshots below show the Chinese UI; English can be selected in Settings.

**New host** — alias, address, port, authentication and group in one form:

![New host](screenshot/server_add.png)

**Interactive terminal** — real SSH sessions with multiple tabs and a per-host session panel:

![Interactive terminal](screenshot/server_connect.png)

**SFTP file manager** — browse remote directories, upload, download, create, rename and delete:

![SFTP file manager](screenshot/sftp.png)

**Local port forwarding** — add and manage local tunnels for services such as MySQL:

![Local port forwarding](screenshot/tunnels.png)

**Session logs** — connections, disconnects, auto reconnect, tunnels and transfers in one place:

![Session logs](screenshot/logs.png)

**Settings** — language, font sizes, scrollback, connection parameters, auto reconnect and download directory:

![Settings](screenshot/setting.png)

## Run

```sh
cargo run
```

The primary target platform is Windows. The UI loads Microsoft YaHei (CJK) and Consolas (terminal monospace) first; macOS / Linux fall back to system fonts automatically.

## Packaging

The project is configured with `cargo-packager` and GitHub Actions (`.github/workflows/release.yml`).

Build locally on the target OS:

```sh
cargo install cargo-packager --version 0.11.8 --locked

# Windows (NSIS installer, output: dist/*.exe)
cargo packager --release --formats nsis

# macOS (DMG, output: dist/*.dmg)
cargo packager --release --formats dmg

# Linux (deb + AppImage, output: dist/*.deb and dist/*.AppImage)
cargo packager --release --formats deb,appimage
```

Pushing a `v*` tag triggers the workflow to build installers for all three platforms and create a GitHub Release. The workflow can also be started manually via `workflow_dispatch`. Windows/macOS code signing is not configured yet; macOS users may need to allow the unsigned app in System Settings on first launch.

## Implemented

- **SSH connections**: password, private key (with passphrase) and SSH agent (Windows OpenSSH named pipe / Unix `SSH_AUTH_SOCK`).
- **Host keys**: recorded in `known_hosts` on first connect; a changed key is a hard failure that blocks the connection.
- **Interactive terminal**: real PTY, input/output, window resize, ANSI/256-color/true color, cursor and scrollback; parsed with `vt100`.
- **Host management**: create/edit/delete, search, groups, tags, connection status.
- **UI language**: switch between English and 中文 in Settings, English by default; the choice is stored in SQLite.
- **Group management**: the "Groups" entry in the top right can create, rename, reorder and delete groups; groups that still contain hosts cannot be deleted, only empty groups can be deleted.
- **Local port forwarding**: `127.0.0.1:<local> → remote:port`, with tunnel naming, editing, start/stop, live status and real data forwarding; a running tunnel must be stopped before it can be edited or deleted.
- **Auto reconnect**: when enabled in Settings, an unexpected disconnect retries with 2/5/10/30 s backoff; manual "Close", a clean shell exit or closing the tab does not trigger it.
- **SFTP**: browse remote directories, upload files/directories, download, create directory, delete and rename; transfer progress and cancellation, native file dialogs. SFTP never connects automatically — click "Connect SFTP" in the session panel.
- **Session panel**: tabs are Info, Logs, Tunnels and SFTP, with Info shown by default; switching hosts resets SFTP to disconnected. The log records session events such as connect, disconnect, auto reconnect, tunnels and SFTP.
- **Tunnel persistence**: definitions are stored in SQLite; tunnels always start manually and are never re-established at launch.
- **Credential storage**: passwords and key passphrases are encrypted with AES-256-GCM before being stored in SQLite; the master key lives in the OS keychain (Windows Credential Manager / macOS Keychain / Secret Service), so reconnects need no retyping.
- **Host/tunnel persistence**: SQLite (`%APPDATA%\TermGate\data\termgate.db` on Windows); a legacy `state.json` is migrated on first launch.
- New-host form, settings dialog, three-pane layout, dark theme, `Ctrl+N` for a new host and `Ctrl+G` for group management.

## Local testing

The repository ships a test SSH server:

```sh
cargo run -p termgate-core --example local_sshd
```

Then create a host:

- Address: `127.0.0.1`
- Port: `2222`
- User: any (for example `tester`)
- Auth: Password
- Password: `pw`

After connecting, the terminal shows `local-sshd$` and echoes what you type. The SFTP root is `%TEMP%\termgate-sftp`, which you can browse, upload to and download from in the SFTP panel on the right; `direct-tcpip` echoes data as well, so you can use it to verify tunnels.

## Data locations

- Host and tunnel definitions: `%APPDATA%\TermGate\data\termgate.db` (SQLite)
- Automatic backup: written to `termgate.db.bak` after every save; if the main database is missing, it is restored at launch
- UI settings: the `settings` table in the same database (language, interface font size, terminal font size, auto reconnect, default download directory, OSC52, scrollback, etc.)
- Encrypted credentials: the `secrets` table in the same database (AES-256-GCM ciphertext), with the master key in the OS keychain
- Known host keys: `%APPDATA%\TermGate\data\known_hosts`

Plaintext passwords and key passphrases are never written to disk or logs. Automated tests can set `TERMGATE_DATA_DIR` to an isolated data directory so they never touch real data.

## Current limitations

- ProxyJump / ProxyCommand is not wired into the connection path yet; the related UI has been removed for now.
- Agent forwarding, session restore and cluster execution are not implemented.
- Some settings (connect timeout, keepalive) are not yet fully applied to real connections.

## Verification

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Test coverage: password auth + PTY echo, wrong password, local tunnel forwarding, SFTP path validation, SQLite persistence, tab/group state, and persisted data containing no passwords.

The full SFTP path can be checked with a standalone probe (start `local_sshd` first):

```sh
cargo run -p termgate-core --example sftp_probe
```

The probe lists, uploads, downloads, creates, renames and deletes.

## Project layout

```text
TermGate/
├── crates/
│   ├── termgate-core/   # SSH, PTY, tunnels, runtime, domain model
│   └── termgate-gui/    # egui UI, terminal rendering, host/tunnel panels
├── doc/                 # requirements, design and implementation plans
└── src/main.rs          # eframe entry point
```
