<p align="center">
  <img src="docs/readme/hero.svg" width="200" alt="Pixel-art octopus">
</p>

<h1 align="center">claude-agent-bar</h1>

<p align="center">
  <b>Every Claude Code session, at a glance, right on your Windows taskbar.</b>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?style=flat-square&logo=windows&logoColor=white" alt="Windows 10 | 11">
  <img src="https://img.shields.io/badge/Rust-native-B7410E?style=flat-square&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/runtime-none-3DBE7A?style=flat-square" alt="No runtime">
  <img src="https://img.shields.io/badge/Claude%20Code-hooks-D97757?style=flat-square" alt="Claude Code hooks">
</p>

<p align="center">
  <img src="docs/readme/bar.png" width="676" alt="The bar on the Windows taskbar: four sessions (idle, done, working with a subagent, waiting for an answer) and the plan quota ring">
</p>

Each running agent is a little pixel animal sitting on your taskbar. It turns blue while Claude works, orange when it needs you, green when it's done. Click it to read the conversation live.

One small native `.exe`, written in Rust on Win32 and Direct2D. No Electron, no runtime, no browser.

## See it

<table>
  <tr>
    <td width="55%" valign="top">
      <img src="docs/readme/popup.png" alt="Conversation popup, showing the prompt, Claude's thinking, tool calls and its reply">
    </td>
    <td valign="top">
      <b>Click an agent, read along.</b><br><br>
      The popup opens right above the bar and follows the session as it runs: your prompt, Claude's thinking, each tool call with a status dot, and the replies rendered as Markdown.<br><br>
      It stays pinned to the latest message unless you scroll up. Subagents get their own popup.
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/readme/bar-compact.png" width="222" alt="Labels turned off: only the animals">
  <br>
  <sub><b>Labels off</b>: just the animals, for a busy taskbar. Hover one to see what it's doing.</sub>
</p>

> The interface (labels, popup, settings) is in French for now.

## Highlights

|   |   |
|---|---|
| 🐙 **Status at a glance** | Working, waiting, done, idle or stalled, for every session: terminal, IDE or the Claude desktop app. |
| 💬 **Live conversation** | Click an agent to read its prompts, thinking, tool calls and replies as they happen. |
| 🧩 **Subagents too** | Subagents show up next to their session. Click one to follow its own conversation. Gemini runs (`agy -p`) are tracked as well. |
| 🪟 **Jump to the session** | One click takes you to the terminal, IDE or app window a session runs in. |
| 🔔 **Waiting? It pops up** | Optionally open an agent's popup the moment it needs you, without stealing focus. |
| 🌙 **Do not disturb** | Pause for an hour or until tomorrow, set daily quiet hours, or mute one noisy project. |
| ⌨️ **Agents without a terminal** | Start an agent from the bar, chat with it in the popup, allow or deny its permission requests in one click. |
| 📊 **Plan quota** | See how much of your 5-hour or 7-day Claude plan window is used. |
| 🫥 **Never in the way** | Hides during games, full-screen video and presentations. Respects the Windows animation setting. |

## States

| | State | Triggered by |
|:-:|---|---|
| <img src="docs/readme/state-work.svg" width="36"> | **Working** | `UserPromptSubmit`, `PreToolUse`, `PostToolUse` |
| <img src="docs/readme/state-wait.svg" width="36"> | **Waiting for you** | `Notification` (permission prompt or question) |
| <img src="docs/readme/state-done.svg" width="36"> | **Done** | `Stop` |
| <img src="docs/readme/state-idle.svg" width="36"> | **Idle** | `SessionStart` |
| <img src="docs/readme/state-error.svg" width="36"> | **Stalled** | Still "working" after 15 minutes without any event |

## Pick your animal

<p align="center">
  <img src="docs/readme/animals.svg" width="640" alt="Octopus, cat, fox, frog, crab, owl and rabbit">
</p>

Keep the octopus for everyone, or give each project its own animal and color. A project always gets the same animal by default, so you learn to recognize it.

## Quick start

You need Windows 10 or 11 and [Claude Code](https://docs.claude.com/en/docs/claude-code).

**Download:** grab `claude-agent-bar.exe` from the [latest release](https://github.com/antmrlt/claude-agent-bar/releases/latest), then run it once from a terminal:

```powershell
.\claude-agent-bar.exe install
```

The exe isn't signed, so Windows SmartScreen may warn you the first time: click *More info*, then *Run anyway*.

**Or build it** with [Rust](https://rustup.rs). The GNU toolchain is enough, no Visual Studio required.

```powershell
git clone https://github.com/antmrlt/claude-agent-bar
cd claude-agent-bar
cargo build --release
.\target\release\claude-agent-bar.exe install
```

That's it. The bar starts, and will start with Windows from now on. Restart any Claude Code session that was already open so it gets picked up.

<details>
<summary><b>What <code>install</code> does</b></summary>

1. Copies the exe to `%LOCALAPPDATA%\Programs\claude-agent-bar\`.
2. Adds its hooks to `~/.claude/settings.json`, after backing up the old file as `settings.json.agent-bar.bak`.
3. Becomes Claude Code's status line if you don't have one yet, so the bar can read your plan quota.
4. Registers the bar to start with Windows.
5. Starts the bar.

To update: quit the bar from its menu, download or rebuild the new exe, run `install` again.
To remove everything: `claude-agent-bar.exe uninstall`.

</details>

## Using it

- **Hover** an agent to see its latest action, like `Edit users.ts`.
- **Click** an agent to open its conversation above the bar. It follows the transcript as it grows and stays pinned to the bottom unless you scroll up.
- **Click a subagent** (the small octopus next to its session) to follow what that subagent is doing.
- **Right-click** an agent for the menu: go to its terminal, mute its project, remove it. The menu also has new agent, clear finished ones, do not disturb, settings and quit.

Sessions started elsewhere are read-only in the popup; you answer them in their own window. The popup's footer link (or right-click › **Go to terminal**) brings that window to the front, restoring it if minimized. In Windows Terminal it brings back the right window, but can't pick the tab.

### When an agent needs you

The agent turns orange and wiggles. On top of that, you can:

- get a Windows notification (Notifications tab);
- have its popup open by itself (Agents tab). It shows up without taking focus, so it never eats your typing, and closes on its own once the agent moves on.

**Do not disturb** silences both. Turn it on from the right-click menu or the Notifications tab, for an hour, until 8 AM or until you turn it off. You can also set daily quiet hours. To silence just one project, right-click its agent › **Mute notifications**.

### Agents started from the bar

Right-click › **New agent…** and pick a folder. The agent joins the bar and its popup opens with a text box.

- Each message runs `claude -p` in the background, then `--resume` keeps the conversation going.
- Questions are answered in the text box.
- Permission requests (Bash, Edit…) appear as an **Allow / Deny** card.
- `Esc` or the stop button interrupts it while it works.

Run as many as you like.

## Settings

Right-click › **Settings…**, or `claude-agent-bar.exe settings`. A live preview with your real agents sits on top, and every change applies within a second.

<p align="center">
  <img src="docs/readme/settings.png" width="600" alt="Settings window, Notifications tab: notifications, sound, do not disturb and quiet hours">
</p>

| Tab | Options |
|---|---|
| **General** | Start with Windows · hooks · restart or quit · path to `claude` |
| **Appearance** | Theme (auto, dark, light) · size · position · animations · quota (off, text, ring, filling mascot) |
| **Agents** | Popup on click or hover · open the popup when an agent waits · max agents shown (extras fold into `+N`) · hide idle · auto-remove finished · "no news" delay |
| **Projects** | Animal, color and display name per project |
| **Notifications** | Windows notification when an agent waits or finishes · sound · do not disturb · quiet hours |

Settings live in `~/.claude/agent-bar-settings.json`.

## How it works

```mermaid
flowchart LR
    CC["Claude Code"] -- "hook event<br/>(JSON on stdin)" --> H["claude-agent-bar.exe hook"]
    H -- writes --> S[("~/.claude/agent-status/<br/>&lt;session&gt;.json")]
    S -- "read every 500 ms" --> B["claude-agent-bar.exe<br/>(the bar)"]
    T[("session transcripts<br/>+ subagents/*.jsonl")] -- "live read" --> B
```

The same exe plays every role:

| Command | Role |
|---|---|
| `claude-agent-bar.exe` | Runs the bar |
| `claude-agent-bar.exe hook` | Called by Claude Code on each event; updates the session's state file |
| `claude-agent-bar.exe statusline` | Status line command; saves your plan quota for the bar |
| `claude-agent-bar.exe settings` | Opens the settings window |
| `claude-agent-bar.exe install` / `uninstall` | Sets everything up, or removes it |

<details>
<summary><b>State file format</b></summary>

One file per session in `~/.claude/agent-status/`. Times are Unix seconds. `SessionEnd` deletes it, and files without news for 12 hours are cleaned up.

```json
{
  "session_id": "abc123",
  "project": "api-backend",
  "cwd": "C:/Users/.../api-backend",
  "state": "work",
  "detail": "Edit users.ts",
  "since": 1797687000,
  "started": 1797686000,
  "updated": 1797687130,
  "window": 264348
}
```

`window` is the handle of the window the session runs in, found by walking up the hook's parent processes. It is left out when unknown.

</details>

<details>
<summary><b>Environment variables</b></summary>

| Variable | Overrides |
|---|---|
| `CLAUDE_AGENT_BAR_DIR` | The state folder |
| `CLAUDE_AGENT_BAR_SETTINGS` | The settings file |

Handy for testing without touching your real setup.

</details>

<details>
<summary><b>Project layout</b></summary>

| File | Role |
|---|---|
| `src/bar.rs` | The bar: layout, drawing, animations, input |
| `src/popup.rs` | Conversation popup and composer |
| `src/transcript.rs` | Incremental `.jsonl` transcript reader |
| `src/markdown.rs` | Markdown rendering in the popup |
| `src/subagents.rs` | Claude and Gemini subagents |
| `src/hook.rs` · `src/status.rs` | Hook command and state files |
| `src/host.rs` | Finds the window a session runs in, and brings it to the front |
| `src/owned.rs` | Agents started from the bar, permission requests |
| `src/quota.rs` | Plan quota and status line |
| `src/settings.rs` · `src/settings_ui.rs` | Settings file and window |
| `src/install.rs` | Install and uninstall |
| `src/octo.rs` | The pixel animals |

Design spec (French): [docs/design.md](docs/design.md).

</details>

## Development

```powershell
cargo test
cargo build --release
```

<p align="center">
  <img src="docs/readme/state-done.svg" width="36" alt="">
</p>
