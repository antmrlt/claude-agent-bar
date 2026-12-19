# claude-agent-bar

A tiny, transparent bar that sits on the Windows taskbar and shows what every running Claude Code session is doing. Each agent gets a pixel-art octopus, colored by its state.

![The bar tracking a session](docs/capture.png)

It is plain Rust on Win32 and Direct2D: no runtime, no embedded browser. One small `.exe` is both the bar and the hook command Claude Code calls.

## Features

- **Live status at a glance.** Working, waiting for you, done, idle or stalled, for every session, whether it runs in a terminal, an IDE or the Claude desktop app.
- **Live conversation popup.** Click an agent to read its conversation as it happens: your prompts, Claude's thinking, tool calls and replies.
- **Subagents included.** Subagents started with the Agent tool show up next to their session. Click one to follow its own conversation. Gemini runs started with `agy -p` are tracked too.
- **Agents without a terminal.** Start a new agent from the bar, chat with it in the popup, and approve or deny its permission requests from there.
- **Plan quota.** Optionally shows how much of your 5-hour or 7-day Claude plan window is used.
- **Stays out of the way.** Hides itself during games, full-screen video and presentations, and respects the Windows "animation effects" setting.

## States

| State | Color | Set by (Claude Code hook) |
|---|---|---|
| Working | blue `#4C8DF6` | `UserPromptSubmit`, `PreToolUse`, `PostToolUse` |
| Waiting | orange `#F5A524` | `Notification` (permission prompt or question) |
| Done | green `#3DBE7A` | `Stop` |
| Idle | gray `#8A8F98` | `SessionStart` |
| Stalled | red `#E5484D` | "working" with no event for 15 minutes |

The visual design is called **Mica Pill**. The full spec (in French) is in [docs/design.md](docs/design.md).

## Requirements

- Windows 10 or 11
- [Claude Code](https://docs.claude.com/en/docs/claude-code)
- Rust, through [rustup](https://rustup.rs), to build it

## Build

The GNU toolchain is enough, so the Visual Studio build tools are not needed:

```powershell
rustup default stable-x86_64-pc-windows-gnu
cargo build --release
cargo test
```

The binary ends up in `target\release\claude-agent-bar.exe`.

## Install

```powershell
.\target\release\claude-agent-bar.exe install
```

This command:

1. copies the exe to `%LOCALAPPDATA%\Programs\claude-agent-bar\`;
2. adds the hooks to `~/.claude/settings.json`, after saving the old file as `settings.json.agent-bar.bak`;
3. sets itself as Claude Code's status line, if you don't already have one, so the bar can read your plan quota;
4. registers the bar to start with Windows;
5. starts the bar.

Sessions that were already open must be restarted before they show up.

To update, quit the bar from its right-click menu and run `install` again. To remove the hooks, the status line and the startup entry:

```powershell
claude-agent-bar.exe uninstall
```

## Usage

The bar is pinned to the taskbar (left, center or right, set in the settings) and cannot be dragged.

- **Hover** an agent to see its latest action, for example `Edit users.ts`.
- **Left-click** an agent to open the conversation popup above the bar. It reads the session transcript as it grows and stays scrolled to the bottom unless you scroll up. Tool calls get a green, red or orange dot for success, error or still running. Sessions started elsewhere (terminal, IDE, desktop app) are read-only; you reply in their own window.
- **Left-click a subagent** (the smaller octopus next to its session) to follow that subagent's own conversation, read-only.
- **Right-click** for the menu: new agent, remove an agent, clear finished agents, settings, quit.

### Agents started from the bar

Right-click › **New agent…**, then pick a folder. The agent appears in the bar and its popup opens with a text box.

- Each message runs `claude -p` in the background (`--session-id` the first time, `--resume` after that).
- When Claude asks a question, answer in the text box.
- When it asks for permission (Bash, Edit…), an **Allow / Deny** card appears in the popup, through the `PermissionRequest` hook.
- While it works, `Esc` or the stop button stops it. Otherwise `Esc` closes the popup.

You can run several of them at once.

## Settings

Right-click › **Settings…**, or run `claude-agent-bar.exe settings`. A live preview of the bar, with your real agents, sits at the top. Changes are saved right away to `~/.claude/agent-bar-settings.json`, and the bar picks them up within a second.

| Tab | What you can change |
|---|---|
| General | Start with Windows, install or remove the hooks, restart or quit the bar, path to the `claude` executable, version |
| Appearance | Theme (Auto follows the taskbar, Dark, Light), size (24 or 36 px avatars), position, animations, quota display (off, text, ring or a filling mascot) |
| Agents | Open the popup on click or on hover, maximum number of agents shown (extras collapse into `+N`; waiting agents always stay visible), hide idle sessions, auto-remove finished agents, delay before "no news" |
| Projects | One octopus for everyone, or one animal per project (octopus, cat, fox, frog, crab, owl, rabbit), plus each project's display name, animal and color |
| Notifications | A Windows notification when an agent is waiting or done, with a choice of sound |

Without a settings file, the bar uses its defaults: an orange octopus for everyone, auto theme, compact size, centered. A tray icon appears only when notifications are on: click it for settings, right-click for the menu.

## How it works

```
Claude Code ──hook (JSON on stdin)──▶ claude-agent-bar.exe hook
                                              │
                                              ▼
                              ~/.claude/agent-status/<session_id>.json
                                              │
                               read every 500 ms
                                              ▼
                                   claude-agent-bar.exe (the bar)
```

- `claude-agent-bar.exe hook` is called by Claude Code on every event, with a JSON payload on stdin. It updates the session's state file and prints nothing.
- `claude-agent-bar.exe` with no argument runs the bar, which reads that folder every 500 ms.
- `claude-agent-bar.exe statusline` is the status line command. It copies your plan quota to `agent-status/quota.json` and prints a short line in the terminal.
- `SessionEnd` deletes the state file. Files with no update for 12 hours are deleted too.
- Subagents are found in Claude Code's own `<session>/subagents/agent-*.jsonl` files, next to the session transcript.

A state file looks like this (times are Unix seconds):

```json
{
  "session_id": "abc123",
  "project": "api-backend",
  "cwd": "C:/Users/.../api-backend",
  "state": "work",
  "detail": "Edit users.ts",
  "since": 1797687000,
  "started": 1797686000,
  "updated": 1797687130
}
```

### Environment variables

| Variable | Overrides |
|---|---|
| `CLAUDE_AGENT_BAR_DIR` | The state folder (`~/.claude/agent-status`) |
| `CLAUDE_AGENT_BAR_SETTINGS` | The settings file (`~/.claude/agent-bar-settings.json`) |

Both are handy for testing without touching your real setup.

## Project layout

| File | Role |
|---|---|
| `src/main.rs` | Entry point, dispatches the subcommands |
| `src/bar.rs` | The bar window: layout, drawing, animations, input |
| `src/popup.rs` | The conversation popup and the composer for owned agents |
| `src/transcript.rs` | Incremental reader for Claude Code `.jsonl` transcripts |
| `src/markdown.rs` | Markdown rendering inside the popup |
| `src/subagents.rs` | Claude and Gemini subagent detection |
| `src/hook.rs` | The `hook` subcommand |
| `src/status.rs` | Session state files |
| `src/owned.rs` | Agents started from the bar and their permission requests |
| `src/quota.rs` | Plan quota and the `statusline` subcommand |
| `src/settings.rs`, `src/settings_ui.rs` | Settings file and settings window |
| `src/install.rs` | `install` and `uninstall` |
| `src/octo.rs` | Pixel-art avatars |
