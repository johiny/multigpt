<p align="center">
  <img src="app/ui/icon.png" width="76" alt="">
</p>

<h1 align="center">MultiGPT</h1>

<p align="center">
  Switch between ChatGPT/Codex desktop profiles without signing out.<br>
  <strong>v1.0.0 · Windows x64 · Portable · Rust + Tauri 2 · MIT</strong>
</p>

<p align="center">
  <a href="https://github.com/johiny/multigpt/releases/download/v1.0.0/MultiGPT-1.0.0-windows-x64-portable.zip">Download for Windows x64</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#copy-a-project-or-conversation">Conversation sync</a> ·
  <a href="#build-from-source">Build from source</a> ·
  <a href="#security-notes">Security</a>
</p>

![MultiGPT demo showing profile search, remaining Codex usage and optional two-way project sync](docs/multigpt.gif)

*Demo with fictional profiles and usage data. The interface is available in English and Spanish.*

## Quick start

1. Install and open the ChatGPT or Codex desktop app on Windows x64. MultiGPT also needs Microsoft Edge WebView2 Runtime.
2. Extract the portable ZIP to a folder you plan to keep, or [build it from source](#build-from-source). Run `multigpt.exe` directly. No installer is required.
3. Choose **New profile**, give it a name, and select **ChatGPT account** or **API key**. Use **Open** to sign in inside the official app.
4. Press **Ctrl + Alt + G**, type a name, then press **Enter**. MultiGPT opens the profile or brings its existing window to the front.

The Codex CLI is required for usage checks and conversation sync. You can switch profiles without it.

**Updating?** Quit MultiGPT from the tray and replace the executable in the same folder. This keeps shortcuts and startup links working. The ZIP contains the app, a [Spanish quick-start guide](docs/portable.txt) and the license. Your accounts, preferences and sessions stay on your Windows user profile.

## Everyday controls

| Action | Shortcut or control |
| --- | --- |
| Show the picker | **Ctrl + Alt + G** by default, configurable in Settings |
| Select and open a profile | **↑** / **↓**, then **Enter** |
| Jump to a profile | **Ctrl + 1–9** in full list order, even while filtering |
| Hide the picker | **Esc** or the close button |
| Stop a profile | **⋯ → Stop** |
| Exit the manager | Right-click the tray icon → **Quit MultiGPT** |

Drag the header to move the picker. MultiGPT remembers its size and position.
Drag profiles to reorder them or pin favorites from the three-dot menu.
Assign a group, avatar and color to distinguish accounts. Settings includes
light, dark and system themes, email masking, recent-first sorting, automatic
hiding after switching and optional launch at Windows sign-in.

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
automatically when a limit is reached.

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
- **One-click import from Codex Profile Manager** — reads
  `%APPDATA%\codex-profile-manager\profiles.json` and references the same profile
  directories during import. API keys of imported legacy profiles must
  be re-entered.
- **Launchers** — each newly created profile gets a `.cmd` in `Desktop\MultiGPT\` that calls this
  app with `--open-profile <id>`.
- **Process control** — one scan per refresh matches the exact user data argument for ChatGPT.exe and Codex.exe. Stop requires a fresh match before terminating the process tree.
- **Account identity** — shows the signed-in email and plan read from the profile's
  `auth.json` JWT claims for display and account checks.
- **Diagnostics & paths** — detected app, profile/running counts, MXC coverage and
  one-click folder opening.

### Migrating from Codex Profile Manager

If `%APPDATA%\codex-profile-manager\profiles.json` exists, the app shows an **Import**
button. Imported profiles keep using their existing `~/.codex-profiles\<id>\codex-home`
and `%APPDATA%\Codex Profiles\<id>\user-data` folders — logins and history are preserved.
Imported launchers remain untouched. New MultiGPT shortcuts use unique filenames.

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
# executable: target\portable\multigpt.exe
# ZIP and SHA-256 checksum: target\dist\
```

### Development

```powershell
cargo test --workspace        # core and desktop tests
cargo run -p multigpt         # open the desktop UI
```

The UI is plain HTML/CSS/JavaScript in `app/ui/` (no Node build step); the Rust backend is
in `app/src-tauri/`.

Run `cargo test -p multigpt cli_ -- --ignored` with the Windows Codex CLI installed to test synchronization with temporary profiles.

## Repository layout

```
crates/multigpt-core/   pure-Rust domain library (profiles, config, detection, secrets, process)
app/src-tauri/                Tauri 2 desktop shell and commands
app/ui/                       vanilla HTML/CSS/JS interface
```

## Credits and license

Inspired by the workflow of [Codex Profile Manager](https://github.com/JqyModi/codex-multi-launcher).
MultiGPT is an independent project and is not affiliated with or endorsed by OpenAI.

MIT — see [LICENSE](LICENSE).
