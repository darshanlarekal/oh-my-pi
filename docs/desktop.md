# Native desktop workspace

`omp desktop` opens the same agent session in a native [Rune](https://github.com/anomalyco/rune) window instead of the terminal. The Bun main thread runs the window; the agent runs in a worker in the same process and publishes through a private N-API bridge. OMP does not use OpenCode or its background service.

Current platform: **Linux x64** (Wayland or X11).

## Build

Prerequisites on Arch Linux:

```bash
sudo pacman -S --needed base-devel cmake ninja clang wayland libxkbcommon libxkbcommon-x11 vulkan-icd-loader
```

Build the desktop addon and the CLI addon once:

```bash
bun install
bun run build:desktop        # debug addon for local iteration
bun run build:native
```

Use `OMP_DESKTOP_PROFILE=release bun run build:desktop` for the shipping addon. Check the crate with `bun run check:desktop` and its tests with `bun run test:desktop`.

`build:desktop` builds `crates/desktop` in its own Cargo workspace (with its own `Cargo.lock`) and copies the addon to `packages/coding-agent/dist/omp-desktop.linux-x64.node`. The CLI addon stays independent, so ordinary terminal and headless launches never load the graphics stack.

## Run from the checkout

```bash
bun run dev:desktop
# or, with launch flags:
bun --cwd=packages/coding-agent src/cli.ts desktop --continue
bun --cwd=packages/coding-agent src/cli.ts --mode desktop --model anthropic/claude-sonnet-4-5
```

The window starts in the launch directory. `--continue` and `--resume <id>` reopen persisted sessions. Bare `--resume` opens Home, where you can search saved chats across all of the current profile's project directories.

## Desktop-enabled binary

```bash
bun run build:desktop-binary
./packages/coding-agent/dist/omp desktop
```

This builds the release desktop addon, then the normal standalone `omp` binary with that addon embedded compressed. The first `omp desktop` extracts it under the agent directory and both the window and agent worker open that same file. A regular `bun run build:native`/binary build without `OMP_DESKTOP_BINARY=1` remains CLI-only.

## What the workspace does

- **Side tabs** group saved chats by folder; **Top tabs** keep recent chats along the top; **Inbox** separates current work, pinned chats, and archived chats. Open Home to browse **All projects** in the current profile. **Search sessions** (Ctrl+K) searches local chats and any configured SSH session servers.
- **Inbox → Drafts** lists unsent text and attachments, including drafts from recently closed tabs in this window. Select a draft to continue editing it. Drafts stay in memory when you close a tab, not when you quit the app.
- Use **Open Project** (Ctrl+O) to add a directory, even before it has a chat. If the Linux folder chooser is unavailable, enter the path in the window. Select a folder on Home to filter its chats and start a new session there.
- Use a saved chat's action menu to rename, pin, or archive it. Restore archived chats from the Inbox. Open a saved chat to fork it or export it to HTML.
- Open **Settings** from the sidebar, Home, app menu, or Ctrl+,. Use **Open in separate window** at the top of Settings, or run **Open Settings in New Window** from Commands. Settings changes apply to the main window without closing the chat.
- In **Settings → Models**, use **Show all** or **Hide all** beside a provider to change its entire model list, even during search. This only changes what appears in the picker, not the chat's selected model.
- New chats start in the selected folder by default. **New session in a worktree** starts in a separate checkout of committed Git `HEAD` without moving local edits. Preferences can make this the default for primary Git checkouts.
- The composer moves to the bottom when the conversation starts. Attach files or images; Enter sends, Shift+Enter adds a line break, and Ctrl+Enter switches between queueing and steering a running turn. Stop interrupts the turn; Retry continues a failed or interrupted turn.
- **Files** browses and previews files in the active directory; **Review** shows Git changes. The integrated terminal opens in that directory and closes when the active directory changes. Toggle it with Ctrl+J.
- Ctrl+Shift+P opens **Commands**. Ctrl+F finds text in the transcript, including collapsed tool results. Assistant replies render as Markdown; tool calls keep their arguments and results separate.
- Click the token meter in the chat header for **Context**: current context usage, session token totals, and expandable raw messages. **Export session** in that panel saves the current branch as JSONL. The session menu still exports HTML.
- Open **Extensions** beside the token meter to see the active project's MCP servers, plugins, and skills. Toggle MCP servers there or select a skill to insert its invocation in the composer.
- In **Automations**, schedule a prompt in any open local chat. Set the first run and, optionally, a repeat interval such as `2h` or `1d` (24 hours). Pause, resume, or cancel from the dashboard even when the chat is closed. The dashboard shows the next run and the outcome of the last run.
- Agent questions and tool approvals appear in place of the composer. Escape dismisses the request without approving it. Only the visible request can answer, and edits reset its deadline.
- Switching tabs leaves open chats running. Use Ctrl+Tab and Ctrl+Shift+Tab to cycle, or Ctrl+Shift+T to reopen the last closed recoverable chat in this window. Closing the window asks all its chats to settle and exit.
- A startup failure stays visible in the window and makes `omp desktop` exit nonzero once the window is closed.

### Search and open sessions over SSH

In **Settings → Server → Session servers**, save the SSH aliases you want to search. Connect to each host with `ssh` once to verify its host key and confirm that a compatible `omp` is on the non-interactive PATH (`omp session list --json` must work there). OMP doesn't use OpenCode's service.

Search results show their source. Opening a remote result resumes that conversation on the SSH host, in its own tab. Prompts and agent tools run on that host; local attachments, file panes, and pairing aren't available in SSH chats.

Use **Copy → Session link** in a saved chat's action menu (or the link button in a remote chat). Paste the link into **Search sessions**, or pass it to the binary: `omp desktop 'omp://session/<id>?server=<alias>'`. Leave off `?server=` for a local chat. To open these links from other Linux apps, run `omp desktop --register-session-links` with the installed desktop-enabled binary.

## Limits

- Linux x64 only. Other platforms report an actionable error instead of silently launching the terminal UI.
- The window needs a display connection; a missing or refused display fails the launch rather than starting the agent without a surface.
- The desktop renders Markdown with Rune, not the terminal's custom Mermaid, SVG, or table painters.
- Desktop automations run through OMP's local daemon while the machine and daemon are running, even with the window closed. After restarting the machine or stopping the daemon, reopen Desktop to restart scheduling. Missed occurrences are combined into one run; recurring schedules advance to their next interval. Unattended runs can't grant approvals or answer questions. Existing `/schedule` prompts still need their chat open. OMP does not use OpenCode's managed server.
- The Rust crate is a separate Cargo workspace so its Rune graph and lockfile never enter the CLI/native addon build. Third-party attribution is in `crates/desktop/THIRD_PARTY_NOTICES.md`.
