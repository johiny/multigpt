# Codex Profiles

**Open-source, Rust-powered multi-profile manager for the ChatGPT / Codex desktop app.**

Run several isolated ChatGPT / Codex windows side by side — each one with its own
`CODEX_HOME`, Electron user data, sign-in, API provider, model and launch shortcut.

![Codex Profiles dashboard](docs/screenshot.png)

> Status: **v0.1.0 (early preview, Windows)**. The core library is platform-agnostic;
> profile launching, process detection, DPAPI secret storage and app auto-detection are
> currently implemented for Windows.

---

## Why this exists

The community app [Codex Multi Launcher](https://github.com/JqyModi/codex-multi-launcher)
(`Codex Profile Manager`) proved that isolated Codex profiles are useful, but its public
repository only contains a landing page: the application source is not published and has
no license. This project is therefore a **clean-room, MIT-licensed reimplementation in
Rust**, not a code fork. It is inspired by the same workflow (multiple accounts, provider
switching, history/account isolation) and keeps compatibility with the original's
on-disk profile layout so existing profiles can be imported.

Codex Profiles is an independent project. It is **not affiliated with, endorsed by, or
sponsored by OpenAI**.

## Features (v0.1.0)

- **Isolated profiles** — every profile gets its own `CODEX_HOME` (auth, config, sessions,
  SQLite state) and its own `--user-data-dir` for the desktop app.
- **Two authentication modes**
  - *ChatGPT account*: sign in inside the dedicated window (nothing is stored by the
    manager; no API key is written).
  - *API key*: official OpenAI API or any **Responses-API-compatible** endpoint, with a
    custom provider name, Base URL, model and environment-variable name.
- **API keys encrypted at rest** with Windows DPAPI (current user). Keys are injected as
  an environment variable only when the profile launches; they are never written to
  `config.toml` or diagnostics.
- **Config editing that preserves your file** — `model`, `model_reasoning_effort`,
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
  directories (nothing is copied or modified). API keys of imported legacy profiles must
  be re-entered.
- **Launchers** — each profile gets a `.cmd` in `Desktop\Codex Profiles\` that calls this
  app with `--open-profile <id>`.
- **Process control** — running state is detected by matching the profile's user-data
  directory in process command lines; Stop terminates the profile's process tree.
- **Account identity** — shows the signed-in email and plan read from the profile's
  `auth.json` JWT claims (display metadata only; tokens never leave the file).
- **Diagnostics & paths** — detected app, profile/running counts, MXC coverage and
  one-click folder opening.

### Not in v0.1.0 (roadmap)

- Conversation-history sync at profile creation (projects / temporary tasks / all).
  Today you can copy individual threads with community tools; a native Rust port of
  `codex-chat-sync` is the next milestone.
- Provider connectivity test and `/models` discovery.
- macOS support (launch paths, Keychain instead of DPAPI).
- Tray menu, profile duplication, automatic app updates.

## Install

### From source (Windows)

Requirements: Rust (stable, MSVC toolchain) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/johiny/codex-profiles.git
cd codex-profiles
cargo build --release -p codex-profiles
# executable: target\release\codex-profiles.exe
```

Building the full Tauri bundle (installer) additionally needs the Tauri CLI:

```powershell
cargo install tauri-cli --version "^2"
cargo tauri build
```

### Development

```powershell
cargo test -p codex-profiles-core   # unit tests for config, secrets, detection, import, identity
cargo run -p codex-profiles         # opens the desktop UI
```

The UI is plain HTML/CSS/JavaScript in `app/ui/` (no Node build step); the Rust backend is
in `app/src-tauri/`.

## Usage

1. Install and open the official **ChatGPT / Codex desktop app** at least once.
2. Launch Codex Profiles. It auto-detects the app (see **Settings** if not).
3. Click **+ New profile**:
   - pick a name and color;
   - choose **ChatGPT account** (sign in inside the new window) or **API key**
     (official OpenAI or a Responses-compatible provider);
   - choose the model and reasoning effort;
   - leave *Inherit resources* on to copy plugins, skills, rules and similar resources
     from `~/.codex`;
   - leave *Set Windows sandbox to mxc* on (recommended for cloned homes).
4. Click **Open**. The isolated window starts; sign in or use the API key.
5. Use the generated `.cmd` in `Desktop\Codex Profiles\` to relaunch it later.

### Migrating from Codex Profile Manager

If `%APPDATA%\codex-profile-manager\profiles.json` exists, the app shows an **Import**
button. Imported profiles keep using their existing `~/.codex-profiles\<id>\codex-home`
and `%APPDATA%\Codex Profiles\<id>\user-data` folders — logins and history are preserved.
Their launchers are rewritten to point at Codex Profiles on the next save.

API-key profiles imported from the old manager need their key entered again (the old
manager's encrypted store is not readable).

## How it works

| Concern | Implementation |
| --- | --- |
| Isolated config/state | `CODEX_HOME` env var → `~/.codex-profiles/<id>/codex-home` |
| Isolated Electron state | `ChatGPT.exe --user-data-dir=…\Codex Profiles\<id>\user-data` |
| Provider config | `~/.codex-profiles/<id>/codex-home/config.toml` edited with `toml_edit` |
| Sandbox | `[windows] sandbox = "mxc"` (no elevated setup service required) |
| API key | DPAPI-encrypted blob in `%APPDATA%\codex-profiles\secrets.dat`; injected as env var at launch |
| Manager state | `%APPDATA%\codex-profiles\profiles.json`, `settings.json` |
| Launchers | `Desktop\Codex Profiles\<name>.cmd` → `codex-profiles.exe --open-profile <id>` |
| Running detection | Process command lines containing the profile's `--user-data-dir` |

Nothing is shared between profiles except the manager's own store. Each profile has its
own sign-in state; removing the profile folder removes its login.

## Security notes

- API keys are encrypted per Windows user with DPAPI and decrypted only to pass to the
  launched process environment. They are not included in `config.toml`, launchers or the
  diagnostics panel.
- The app never asks for ChatGPT passwords, cookies or account credentials. Sign-in is
  performed by the official desktop app inside the isolated profile.
- Use this tool for legitimate separate accounts and providers. Do not use it to share
  accounts or circumvent plan limits.

## Repository layout

```
crates/codex-profiles-core/   pure-Rust domain library (profiles, config, detection, secrets, process)
app/src-tauri/                Tauri 2 desktop shell and commands
app/ui/                       vanilla HTML/CSS/JS interface
```

## License

MIT — see [LICENSE](LICENSE).
