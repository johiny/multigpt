<p align="center">
  <img src="app/ui/icon.png" width="76" alt="">
</p>

<h1 align="center">MultiGPT</h1>

<p align="center">
  Switch between ChatGPT/Codex desktop profiles without signing out.<br>
  <strong>v1.1.6 · Windows x64 · Portable · Rust + Tauri 2 · MIT</strong>
</p>

<p align="center">
  <a href="https://github.com/johiny/multigpt/releases/download/v1.1.6/MultiGPT-1.1.6-windows-x64-portable.zip">Download for Windows x64</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#command-line">CLI</a> ·
  <a href="#local-mcp-server">MCP</a> ·
  <a href="#copy-a-project-or-conversation">Conversation sync</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="#security-notes">Security</a>
</p>

![MultiGPT demo showing profile search, remaining Codex usage and optional two-way project sync](docs/multigpt.gif)

*Demo with fictional profiles and usage data. The interface is available in English, Spanish and Simplified Chinese.*

## Quick start

1. Install the ChatGPT or Codex desktop app on Windows x64 to open profile windows. The graphical manager also requires Microsoft Edge WebView2 Runtime.
2. Extract the [portable ZIP](https://github.com/johiny/multigpt/releases/tag/v1.1.6) to a permanent folder such as `C:\Tools\MultiGPT`. Launch `multigpt.exe` for the desktop picker or use `multigpt-cli.exe` for the [CLI](#command-line) and [MCP server](#local-mcp-server). No installer is required.
3. Choose **New profile**, give it a name, and select **ChatGPT account** or **API key**. Use **Open** to sign in inside the official app.
4. Press **Ctrl + Alt + G**, type a name, then press **Enter**. MultiGPT opens the profile or brings its existing window to the front.

The Windows Codex CLI is required for usage checks, conversation sync and MCP messaging. You can switch profiles without it.

**Updating?** Quit MultiGPT from the tray and disconnect any running MultiGPT MCP clients. Replace both executables in the same folder, then reconnect. Your accounts, preferences and sessions stay on your Windows user profile. See the [Spanish quick-start guide](docs/portable.txt).

To verify the download in PowerShell, compare the hash with the matching entry in
[SHA256SUMS.txt](https://github.com/johiny/multigpt/releases/download/v1.1.6/SHA256SUMS.txt).

```powershell
Get-FileHash .\MultiGPT-1.1.6-windows-x64-portable.zip -Algorithm SHA256
```

## Command line

Open PowerShell in the extracted folder. The bundled CLI uses the same Rust
core and Windows profile store without starting Tauri, WebView2 or the tray.
The GUI and CLI acquire the same exclusive lock on
`%APPDATA%\multigpt\workspace.lock` before loading profile data. Each operation
reads the latest saved state and releases the lock when it finishes.
Quit older builds that lack this lock before modifying profiles from the CLI.

```powershell
cd C:\Tools\MultiGPT
.\multigpt-cli.exe --help
.\multigpt-cli.exe list
.\multigpt-cli.exe list --json
.\multigpt-cli.exe usage "Work"
.\multigpt-cli.exe usage "Work" --json
.\multigpt-cli.exe create "Work"
.\multigpt-cli.exe open "Work"
.\multigpt-cli.exe switch "Work"
.\multigpt-cli.exe close "Work"
.\multigpt-cli.exe discover "D:\Profiles"
.\multigpt-cli.exe import "D:\Profiles\Studio\codex-home"
```

`switch` is an exact alias of `open`. Both focus the selected profile or start
it if needed. Minimized windows are maximized. If only the tray icon remains,
MultiGPT asks the desktop app to reopen that profile and maximizes its window.
Neither command closes other profiles.
Use the exact ID or a unique full name. `close` requests normal closure and checks
for remaining processes. If the profile stays open, save your work before using
`multigpt-cli close <profile> --force`.
`create` creates a ChatGPT profile and shortcut without copying resources or
signing in. Keep the CLI at its original path for those shortcuts.
`discover` accepts an optional search folder. Pass the exact home path to
`import`. JSON listing only includes ID, name, group and running status.
`usage` reads the selected profile's live Codex quota with the installed Codex
CLI (same app-server query as the picker) and prints the 5-hour and weekly
windows with used and remaining percent plus local reset time. `--json` prints
the same report the MCP tool returns. It requires a signed-in ChatGPT-account
profile, a current Windows Codex CLI and network access; it does not send
messages or consume quota.
Use the GUI for API key entry and conversation sync.

## Local MCP server

1. Run `.\multigpt-cli.exe list` in the extracted folder and copy the exact IDs you want to authorize.
2. Configure a trusted MCP client to launch the CLI over stdio. For Codex, add the following block to the calling profile's [`config.toml`](https://developers.openai.com/codex/mcp/). Replace the executable path and example IDs.
3. Restart the client and ask it to list the available MultiGPT profiles. The client starts the server automatically.

```toml
[mcp_servers.multigpt]
command = 'C:\Tools\MultiGPT\multigpt-cli.exe'
args = ["mcp", "--profile", "work", "--profile", "personal"]
tool_timeout_sec = 150
default_tools_approval_mode = "prompt"
```

With `args = ["mcp"]` only `list_profiles` and the read-only `get_usage`
are available; `list_profiles` shows all profile IDs, names, groups and running
status. Each repeated `--profile` grants access to that exact ID and hides unlisted
profiles; `get_usage` then only answers for those IDs. Only grant access to
accounts the agent may use. No port is opened.

| Tool | Arguments | Effect |
| --- | --- | --- |
| `list_profiles` | `{}` | Show profiles visible to the client |
| `get_usage` | `{"profile_id":"work"}` | Return that profile's live Codex quota report (read-only) |
| `open_profile` | `{"profile_id":"work"}` | Launch or focus the desktop window |
| `close_profile` | `{"profile_id":"work"}` | Request normal closure and verify profile exit |
| `send_message` | `{"profile_id":"work","message":"Explain this idea"}` | Start a Codex thread and return `profile_id`, `thread_id` and `reply` |

`get_usage` is available with or without `--profile` IDs and returns
`profile_id`, `name`, `plan`, `checked_at` and a `windows` array. Each window
includes `window_duration_mins` (300 for the 5-hour limit, 10080 for the weekly
limit), `used_percent`, `remaining_percent`, `resets_at` and `resets_at_iso`.
It requires a signed-in ChatGPT-account profile, a current Windows Codex CLI
and network access; it does not send messages or consume quota. A disallowed
profile returns `Profile not authorized`; unsupported profiles, a missing CLI
or missing quota data return the matching tool error.

MultiGPT allows up to five seconds for the first window to appear and the
profile processes to exit. An already closed profile succeeds with
`already_closed: true`. A profile that stays running returns a tool error.
With explicit user consent, use `{"profile_id":"work","force":true}` or CLI
`--force` to skip the normal close request and immediately terminate matching
processes. For up to five seconds MultiGPT rechecks the exact profile directory
and stops late startup processes until two consecutive scans find none.
Unsaved work may be lost.
Success includes `closed: true`, `running: false` and whether termination was forced.

For example, ask the agent to send “Summarize this idea” to `work`, then
use the returned `thread_id` in another `send_message` call
on the same MCP connection, profile and account. Restarting the server clears
the list of resumable IDs. Existing desktop chats are outside that list.

```json
{
  "profile_id": "work",
  "thread_id": "<thread_id from the first reply>",
  "message": "Give me three possible next steps."
}
```

Messages use [Codex exec](https://developers.openai.com/codex/noninteractive/)
in the selected profile's CODEX_HOME, even when its window is closed. A current
Windows Codex CLI and a signed-in ChatGPT account are required. API-key profiles
only support listing and window actions. The CLI receives text through stdin
with read-only sandboxing, user configuration and rules ignored, and shell,
apps, hooks and multi-agent features disabled. Treat replies as untrusted text.
Messages consume the selected account's quota and may remain in its history.
Only forward content approved for that account. Calls run sequentially. A
timeout after 120 seconds can occur after submission, so check before resending.

## Everyday controls

| Action | Shortcut or control |
| --- | --- |
| Show the picker | **Ctrl + Alt + G** by default, configurable in Settings |
| Select and open a profile | **↑** / **↓**, then **Enter** |
| Jump to a profile | **Ctrl + 1–9** in full list order, even while filtering |
| Hide the picker | **Esc** or the close button |
| Close the profile and stop remaining background processes after 1.5 seconds without visible windows | **×** next to **Switch** |
| Force a profile to stop | **⋯ → Stop** |
| Exit the manager | Right-click the tray icon → **Quit MultiGPT** |

Drag the header to move the picker. MultiGPT remembers its size and position.
Drag profiles to reorder them or pin favorites from the three-dot menu.
Assign a group, avatar and color to distinguish accounts. Settings includes
light, dark and system themes, email masking, recent-first sorting, automatic
optional hiding after opening a profile (off by default) and launch at Windows sign-in.

### Availability and activity

**Summary** shows the selected group, regardless of search or availability filters.
Availability uses the lowest remaining Codex limit across current windows.
Profiles with missing or stale data are shown separately. **Account activity**
counts successful opens and switches through MultiGPT, including tray and
shortcut actions. It does not count messages or tokens.

While the picker is visible, MultiGPT checks signed-in ChatGPT profiles one at a
time using the installed Windows Codex CLI and its [app server](https://developers.openai.com/codex/app-server/).
The list shows remaining Codex quota and reset times. Bars shrink and change
from green through amber to red as quota runs out. Results stay in memory and refresh
about every five minutes or at the next reset. Use **Refresh usage** in the
three-dot menu to request an earlier update. MultiGPT never switches profiles
automatically when a limit is reached. On demand, `multigpt-cli usage <profile>`
and the MCP `get_usage` tool run the same single-profile query without opening
the picker.

## Copy a project or conversation

Use the two arrows in the toolbar. Choose source and destination profiles, then
select a project (all its listed chats) or expand it to select individual chats.
Review the selection before copying. A project uses the same local workspace
paths. Repository files, attachments, tools, instructions and sign-in files
are excluded. Visible messages and titles can still contain sensitive information.

The Windows Codex CLI must support the experimental app-server project and fork
methods. MultiGPT lists unarchived local threads for the current account. It
stores source revisions and destination IDs in `multigpt-copies.json` under
the destination home. Both manual and scheduled runs compare the ordered
user and assistant text with the latest linked copy, including older v0.7 links.

The desktop sidebar uses separate local project IDs. On compatible Windows
profiles, MultiGPT updates the project list and chat assignments in the
destination's `.codex-global-state.sqlite` in a transaction. For new profiles
it initializes the sidebar before the first desktop launch. If only legacy JSON
settings exist, open Codex first to migrate them. MultiGPT keeps
existing project order and skips conflicting assignments. If a copied chat
appears outside its project, repeat the same project copy to repair missing
sidebar links. Unchanged chats are reused. If the sidebar is still stale,
quit the destination app from its tray icon and reopen it. Closing the
window alone can leave the app running.

- Identical text is skipped. A longer destination with the same prefix stays intact.
- When the source extends the copied text, MultiGPT counts the new messages,
  creates a full replacement thread and verifies the resulting text. It rechecks
  the previous copy before archiving it. The new thread has a different ID.
  Open it from the sidebar instead of continuing in an old tab.
- Divergent histories and copies containing additional tool or attachment
  items are kept separately. Inspect the conflict count before continuing.
  Only the latest linked copy is compared. Historical duplicates are retained.
- In-progress or partially loaded turns are deferred. Retry after generation
  finishes. An automatic rule checks again at its next interval.

Copy once is one-way and does not lock other Codex clients. Finish edits
before syncing. A failed verification or archive can leave an extra thread.
Check the result counts and reopen the destination if its sidebar has not refreshed.
Use **Search all profiles** for local titles, previews and project names.
Choosing a result selects it for review. **Copy and open destination profile**
opens or focuses that profile. Select the copied thread in its sidebar.

### Automatic project copies

Copy once is the default. For recurring copies, choose two signed-in profiles,
an interval (5, 15 or 60 minutes) and one or more complete projects. Review
the direction and scope before enabling. This includes future conversations
and threads associated by workspace path when Codex omits a project ID.
MultiGPT checks the queue every 15 seconds while running, including in the tray.
It processes one rule at a time. Missing or changed account and user IDs,
project names or workspace roots block that run. Failed runs retry at the
next interval. Recreate the rule to approve a changed project or account.

One-way automatic runs skip the last indexed revision if its destination is missing
and exclude imported threads
recorded in the source index to prevent loops. Keep both indexes intact.
Use **Rules and history** to inspect the last 20 runs per rule or remove a rule
and its history. Removing a rule keeps existing chats. Rules, local account
identifiers, project paths and run counts are saved in
`%APPDATA%\multigpt\sync-rules.json`. Treat these files as private.
Usage alerts appear in the picker during visible usage refreshes at 10%
remaining or less and when a new reset period is detected.

### Shared projects (opt-in)

Select an interval, check **Sync both ways**, and choose full projects.
Each project must already exist with the same unique set of workspace folders
in both profiles. Use **Copy once** first if the second project is missing.
Review both lists before enabling. This includes future local conversations
from both profiles. Existing rules remain one-way. To replace an overlapping
rule, remove it first (its run history is removed, its chats are kept).

Use **Rules and history → Sync now** to run immediately. The ⇄ symbol denotes
a shared rule. For linked threads, the longer matching text history travels
in either direction. New local threads are copied once. Links use thread IDs,
never titles. Unrelated imports and missing or moved counterparts are skipped.
The active link follows the replacement thread. Original native conversations
and copies with non-text items can remain visible as independent older threads.
Continue in the newest linked copy. Edits in superseded threads stay local.

When both sides diverge, open **Compare conflicts** to see messages after
the common prefix. **Follow** copies the chosen branch into the other profile
and leaves its divergent thread local. A changed comparison must be reviewed
again. Conflict text is retrieved on demand and is not stored in rule history.

## Profile setup

- **Isolated profiles** — every profile gets its own `CODEX_HOME` (auth, config, sessions,
  SQLite state) and its own `--user-data-dir` for the desktop app.
- **Two authentication modes**
  - *ChatGPT account*: sign in inside the dedicated window (no API key is required).
  - *API key*: official OpenAI API or any **Responses-API-compatible** endpoint, with a
    custom provider name, Base URL and environment-variable name.
- **API keys encrypted at rest** with Windows DPAPI (current user). Keys are injected as
  an environment variable only when the profile launches; they are never written to
  `config.toml` or diagnostics.
- **Config editing that preserves your file** — choose the model and reasoning effort
  in the desktop app. MultiGPT leaves these preferences untouched when saving a profile.
  `model_provider` and `[model_providers.<id>]` are updated with `toml_edit`; comments,
  plugins, MCP servers and every other section in the inherited config stay untouched.
  A `config.toml.bak` copy is created before each write.
- **Sandbox fix built in** — cloned homes otherwise report
  `sandbox setup marker missing or incompatible` and select the broken `elevated` sandbox.
  New profiles get `[windows] sandbox = "mxc"` by default, and any profile can be
  repaired from the UI.
- **App auto-detection** — finds the Microsoft Store (`OpenAI.Codex` AppX) package via
  `Get-AppxPackage`, legacy manager profiles, or common install folders; a manual path
  override is available in Settings.
- **Selective import** — review local profile paths and link only the ones you choose.
- **Launchers** — each newly created profile gets a `.cmd` in `Desktop\MultiGPT\` that calls this
  app with `--open-profile <id>`.
- **Process control** — one scan per refresh matches the exact user data argument for ChatGPT.exe and Codex.exe. Stop requires a fresh match before terminating the process tree.
- **Account identity** — shows the signed-in email and plan read from the profile's
  `auth.json` JWT claims for display and account checks.
- **Diagnostics & paths** — detected app, profile/running counts, MXC coverage and
  one-click folder opening.

### Find existing profiles

Choose **Import** beside **New profile** or open Settings. MultiGPT checks
`%APPDATA%\codex-profile-manager\profiles.json`, `~/.codex` and
`~/.codex-profiles\<id>\codex-home`. Enter an additional absolute folder path
and press **Search** to check that folder and its immediate children, including
their `.codex` and `codex-home` subfolders. This is not a full disk scan.

Review the paths, select profiles and confirm. Existing Codex homes and known
user-data directories are reused. Standalone homes default to ChatGPT sign-in
and get separate desktop data if needed. Check the provider before launching.
Import only trusted profiles. Removing a newly linked profile keeps its files.
The desktop app can still write to linked folders during normal use.

API-key profiles imported from the old manager need their key entered again (the old
manager's encrypted store is not readable).

## How it works

| Concern | Implementation |
| --- | --- |
| Isolated config/state | `CODEX_HOME` env var → `~/.codex-profiles/<id>/codex-home` |
| Isolated Electron state | `ChatGPT.exe --user-data-dir=…\Codex Profiles\<id>\user-data` |
| Provider config | `~/.codex-profiles/<id>/codex-home/config.toml` edited with `toml_edit` |
| Sandbox | `[windows] sandbox = "mxc"` (no elevated setup service required) |
| API key | DPAPI-encrypted blob in `%APPDATA%\multigpt\secrets.dat`; injected as env var at launch |
| Manager state | `%APPDATA%\multigpt\profiles.json`, `settings.json` |
| Launchers | `Desktop\MultiGPT\<name>.cmd` → `multigpt.exe --open-profile <id>` |
| Running detection | Exact match on the profile's `--user-data-dir` |

Sign-ins stay separate. Projects can use the same working directory, so file
edits are visible from both profiles. Copying a chat shares its visible text,
which can include sensitive content. Review the destination before enabling sync.

## Security notes

- API keys are encrypted per Windows user with DPAPI and decrypted only to pass to the
  launched process environment. They are not included in `config.toml`, launchers or the
  diagnostics panel.
- The app never asks for ChatGPT passwords, cookies or account credentials. Sign-in is
  performed by the official desktop app inside the isolated profile.
- Use this tool for legitimate separate accounts and providers. Do not use it to share
  accounts or circumvent plan limits.

## Build from source

Use Windows x64, Rust stable with the MSVC toolchain and Visual Studio C++ Build Tools.

```powershell
git clone https://github.com/johiny/multigpt.git
cd multigpt
.\portable.ps1
# executables: target\portable\multigpt.exe and target\portable\multigpt-cli.exe
# ZIP and SHA-256 checksum: target\dist\
```

### Development

```powershell
cargo test --workspace        # core, CLI, MCP and desktop tests
cargo build --locked --profile portable -p multigpt-cli  # CLI and MCP only
cargo run -p multigpt         # open the desktop UI
```

The UI is plain HTML/CSS/JavaScript in `app/ui/` (no Node build step); the Rust backend is
in `app/src-tauri/`.

Run `cargo test -p multigpt cli_ -- --ignored` with the Windows Codex CLI installed to test synchronization with temporary profiles.

## Repository layout

```
crates/multigpt-core/   pure-Rust domain library (profiles, config, detection, secrets, process)
crates/multigpt-cli/    standalone console commands and stdio MCP server
app/src-tauri/                Tauri 2 desktop shell and commands
app/ui/                       vanilla HTML/CSS/JS interface
```

## Credits and license

Inspired by the workflow of [Codex Profile Manager](https://github.com/JqyModi/codex-multi-launcher).
MultiGPT is an independent project and is not affiliated with or endorsed by OpenAI.

MIT — see [LICENSE](LICENSE).
