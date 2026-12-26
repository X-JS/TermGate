# TermGate

A lightweight, offline, cross-platform SSH workspace that keeps your data on your own machine — terminal, tunnels and SFTP, all in one window.

A standalone SSH workspace built with Rust + egui. Real SSH connections, an interactive terminal, local port-forwarding tunnels, SFTP file management and remote resource monitoring all work today.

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

**Settings** — right-side settings sidebar: language, theme, font sizes, scrollback, connection parameters, monitor refresh interval, auto reconnect and download directory:

![Settings](screenshot/setting.png)

## Run

```sh
cargo run
```

The primary target platform is Windows. The UI loads Microsoft YaHei (CJK) and Consolas (terminal monospace) first; macOS / Linux fall back to system fonts automatically.

## Packaging

The project is configured with `cargo-packager` and GitHub Actions: `.github/workflows/release.yml` for stable releases and `.github/workflows/dev.yml` for dev beta builds.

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

GitHub Actions release flows:

- **Stable release (`Release`, `.github/workflows/release.yml`)**: triggered by pushing a `v*` tag, or manually via `workflow_dispatch` in GitHub Actions. The workflow builds installers for Windows (nsis), macOS (dmg) and Linux (deb + AppImage), generates `SHA256SUMS.txt`, and creates a GitHub Release. Windows/macOS code signing is not configured yet; Windows may trigger a SmartScreen prompt and macOS users may need to allow the unsigned app in System Settings on first launch. Confirm the download comes from the GitHub Release before continuing.
- **Dev beta (`Dev Beta`, `.github/workflows/dev.yml`)**: triggered by pushing to the `dev` branch or manually via `workflow_dispatch`. During the build the version in `Cargo.toml` is automatically set to `<current version>-beta.<run number>` (for example `0.1.8-beta.42`). It builds the same three-platform packages, uploads them as Actions Artifacts (named like `termgate-0.1.8-beta.42-windows`, kept for 14 days), and also publishes a GitHub Pre-release (tag like `v0.1.8-beta.42`, including `SHA256SUMS.txt`). Pre-releases never overwrite stable builds or appear in the stable update check; the `Release` workflow ignores beta tags containing `-`; a newer build on the same branch cancels an in-progress older run.

Manual trigger commands:

```sh
# Stable release:
# 1. On the dev branch, bump [workspace.package] version in Cargo.toml to 0.1.8 (without -beta), verify and merge into main
# 2. On main, create and push a tag matching Cargo.toml to trigger the Release workflow (example version — replace with the actual version)
git tag v0.1.8
git push origin v0.1.8

# Dev beta: keep the stable version 0.1.8 in Cargo.toml and push the dev branch; CI generates 0.1.8-beta.<run number> automatically
git push origin dev
```

## In-app updates

- **Check**: silent in-app update checks run at startup (at most once per 24 hours, can be disabled in Settings); Settings → General → "Check for updates" ignores the cache and checks on demand. When a newer version is available, a badge appears in the top bar and a toast is shown; clicking the badge opens the update dialog.
- **Update channel isolation**: stable builds only check stable Releases and ignore all prereleases; beta builds only check `-beta.*` prerelease Releases and never offer stable upgrades or other prerelease types. Versions, cached update info and in-app updates never cross channels: stable builds never receive beta updates, and beta builds never receive stable updates.
- **Windows**: downloads the installer and requires SHA-256 verification against `SHA256SUMS.txt`; after confirmation the app exits normally and then launches the NSIS installer as a detached process. Cancelling UAC leaves the app closed and the version unchanged on the next launch.
- **macOS / Linux**: checks, downloads and verifies, then opens the installer or its folder for manual installation (drag the dmg to Applications; install the deb or replace the AppImage manually). One-click in-place replacement is not promised.
- A missing checksum file or a mismatch refuses to launch the installer. Installers are unsigned and may trigger OS security warnings.

## Implemented

- **SSH connections**: password, private key (with passphrase) and SSH agent (Windows OpenSSH named pipe / Unix `SSH_AUTH_SOCK`); ProxyJump single-hop and multi-hop chains are supported (aliases reuse configured hosts, or enter `user@host:port` directly).
- **Host keys**: recorded in `known_hosts` on first connect; a changed key is a hard failure that blocks the connection.
- **Interactive terminal**: real PTY, input/output, window resize, ANSI/256-color/true color and scrollback; parsed with `vt100`. Hover the terminal and use the mouse wheel to browse history; when focused, `Shift+PageUp/PageDown` pages, `Shift+Home/End` jumps to the top/bottom, and new input scrolls back to the bottom. The cursor only blinks while connected and not hidden by the remote side; no cursor is drawn when disconnected.
- **Host management**: create/edit/delete, search, groups, tags, connection status. Single-clicking a host loads that host's content in the session panel (SFTP / tunnels / logs / info) without connecting, and switches to its open terminal tab if one exists; double-clicking a host starts an SSH connection; the right-click menu keeps "Connect / Close / Edit / Delete", and the hover hint follows connection state.
- **UI language**: switch between English and 中文 in the settings sidebar, English by default; the choice is stored in SQLite.
- **Group management**: the top-bar "Groups" button or `Ctrl+G` opens the right-side group sidebar to create, edit names and order, and delete groups; groups that still contain hosts cannot be deleted, only empty groups can be deleted; close it with the close button or by clicking outside the sidebar.
- **Settings sidebar**: the top-bar "Settings" button opens the right-side settings sidebar, grouped into General, Terminal, Connection and Files & security, covering language, theme, font sizes, scrollback, connect timeout, keepalive, monitor refresh interval, auto reconnect, default download directory and OSC 52; actions are "Done" (apply and close), "Apply" (apply without closing), "Cancel" and "Restore defaults".
- **Local port forwarding**: `127.0.0.1:<local> → remote:port`, with tunnel naming, editing, start/stop, live status and real data forwarding; port input is validated as 1–65535 and a blank remote host defaults to `127.0.0.1`; a running tunnel must be stopped before it can be edited or deleted.
- **Auto reconnect**: when enabled in Settings, an unexpected disconnect retries with 2/5/10/30 s backoff; manual "Close", a clean shell exit or closing the tab does not trigger it.
- **Closing tabs**: clicking "×" on a Connecting/Connected tab asks for confirmation, then closes the tab and sends an explicit SSH DISCONNECT (graceful disconnect); disconnected/error tabs close immediately.
- **SFTP**: browse remote directories, upload files/directories, download, create directory, delete and rename; the direction icon on a folder expands/collapses its direct children inline (lazy-loaded and cached per `(host_id, path)` for 60 seconds), double-clicking a folder still navigates into it, and double-clicking a file opens a read-only text preview (truncated to the first 256 KB, with a notice for binary files, and syntax highlighting for `.sh` and `.yaml`/`.yml`); long file names are truncated in the middle while keeping the extension; transfer progress and cancellation, native file dialogs. SFTP never connects automatically — click "Connect SFTP" in the session panel.
- **Session panel**: tabs are Info, Logs, Tunnels and SFTP, with Info shown by default; switching hosts resets SFTP to disconnected. The log records session events such as connect, disconnect, auto reconnect, tunnels and SFTP.
- **Resource monitoring**: the Info tab of the session panel shows CPU, memory, swap and storage usage for the current host, Linux remotes only; sampling starts automatically when the host has a connected terminal tab and reuses that connection, refreshing every 10 seconds by default (configurable from 2 to 300 seconds in Settings); sampling stops when leaving the Info tab, switching hosts, or hiding/minimizing the window, and errors show a "Retry" action.
- **New tab dialog**: the terminal "＋" always opens the host form with an "Existing host" dropdown that loads the selected host; choosing an existing host offers "Connect" (one-shot connection with the current form values, not persisted) and "Save changes" (explicit persistence); new hosts only offer "Save".
- **In-app updates**: silent startup check (enabled by default, at most once per 24 hours) plus manual "Check for updates" in Settings; a manual check shows a cancellable progress modal, and an available update shows release notes with "Upgrade now" / "Later"; Windows downloads, verifies SHA-256, exits and launches the NSIS installer; macOS/Linux download, verify and open the installer/folder for manual installation.
- **Tray and single instance (Windows)**: only one TermGate instance runs per user session; launching again brings the existing main window to the foreground and exits the new process. Closing the main window hides to the system tray while keeping SSH/SFTP/tunnel connections and background event handling alive; left-clicking or double-clicking the tray icon restores the window, and the right-click menu offers "Show main window" and "Exit"; exiting gracefully disconnects all connections. Platforms without tray support exit normally when the window is closed.
- **Tunnel persistence**: definitions are stored in SQLite; tunnels always start manually and are never re-established at launch.
- **Credential storage**: passwords and key passphrases are encrypted with AES-256-GCM before being stored in SQLite; the master key lives in the OS keychain (Windows Credential Manager / macOS Keychain / Secret Service), so reconnects need no retyping. Passwords/passphrases entered for a one-shot connection in the new tab dialog are session-only and never persisted.
- **Host/tunnel persistence**: SQLite (`%APPDATA%\TermGate\data\termgate.db` on Windows); a legacy `state.json` is migrated on first launch.
- New-host form, settings and group sidebars, three-pane layout, dark/light theme toggle, `Ctrl+N` for a new host and `Ctrl+G` for group management.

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
- UI settings: the `settings` table in the same database (language, theme, interface font size, terminal font size, auto reconnect, default download directory, OSC52, scrollback, monitor refresh interval, startup update check, last check time and cached update info, etc.)
- Encrypted credentials: the `secrets` table in the same database (AES-256-GCM ciphertext), with the master key in the OS keychain
- Known host keys: `%APPDATA%\TermGate\data\known_hosts`

Plaintext passwords and key passphrases are never written to disk or logs. Automated tests can set `TERMGATE_DATA_DIR` to an isolated data directory so they never touch real data.

## Current limitations

- ProxyCommand is not implemented yet (ProxyJump is supported).
- Resource monitoring supports Linux remotes only; the system tray and single-instance lock are Windows-only.
- Agent forwarding, session restore and cluster execution are not implemented.
- Some settings (connect timeout, keepalive) are not yet fully applied to real connections.
- On macOS / Linux the in-app updater only checks, downloads, verifies and opens the installer/folder; it does not replace the running app automatically. Unsigned installers may trigger OS security warnings.

## Verification

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Test coverage: password auth + PTY echo, wrong password, graceful disconnect and tab-close cleanup, ProxyJump resolution, local tunnel forwarding, SFTP path validation, SFTP text preview decoding, directory cache/TTL/invalidation and expanded rendering, long file name truncation, resource monitor parsing and end-to-end sampling, SQLite persistence (including update check cache), tab/group state, host form prefill and one-shot connect semantics, cursor gating, scrollback, close confirmation decision, update version comparison/asset selection/checksum parsing, and persisted data containing no passwords.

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
