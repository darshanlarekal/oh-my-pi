# Native desktop workspace

`omp desktop` opens the same agent session in a native [Rune](https://github.com/anomalyco/rune) window instead of the terminal. The Bun main thread runs the window; the agent runs in a worker in the same process and publishes through a private N-API bridge. There is no HTTP server, RPC transport, SDK client or webview.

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

The window starts in the launch directory. `--continue` and `--resume <id>` reopen persisted sessions. Bare `--resume` opens Home, where you can search saved sessions in the current project.

## Desktop-enabled binary

```bash
bun run build:desktop-binary
./packages/coding-agent/dist/omp desktop
```

This builds the release desktop addon, then the normal standalone `omp` binary with that addon embedded compressed. The first `omp desktop` extracts it under the agent directory and both the window and agent worker open that same file. A regular `bun run build:native`/binary build without `OMP_DESKTOP_BINARY=1` remains CLI-only.

## What the workspace does

- Use Home to find saved sessions, or start a new session from the tab bar. The composer opens below the wordmark in a new session and moves to the bottom once the conversation starts.
- The composer opens a searchable model picker grouped by provider. Use the effort control when the selected model supports more than one level.
- Enter sends; Shift+Enter inserts a line break. Stop aborts the current turn; Retry resumes the last failed or interrupted turn without duplicating the prompt.
- Assistant replies render as Markdown. Expand a tool row to inspect its arguments and result; parallel calls stay in separate rows.
- Agent questions and tool approvals appear in place of the composer. Escape dismisses the request without approving it. Only the visible request can answer, and edits reset its deadline.
- Closing the window asks the worker to cancel work and dispose the session before the process exits; a worker that does not answer is force-closed after five seconds.
- A startup failure stays visible in the window and makes `omp desktop` exit nonzero once the window is closed.

## Limits

- Linux x64 only. Other platforms report an actionable error instead of silently launching the terminal UI.
- The window needs a display connection; a missing or refused display fails the launch rather than starting the agent without a surface.
- The desktop renders Markdown with Rune, not the terminal's custom Mermaid, SVG, or table painters.
- The Rust crate is a separate Cargo workspace so its Rune graph and lockfile never enter the CLI/native addon build. Third-party attribution is in `crates/desktop/THIRD_PARTY_NOTICES.md`.
