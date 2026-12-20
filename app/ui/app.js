/* Codex Profiles — UI controller (vanilla JS, no build step). */
(() => {
  "use strict";

  const invoke = window.__TAURI__.core.invoke;
  const COLORS = ["#6C5CE7", "#007AFF", "#34C759", "#FF9F0A", "#FF375F", "#AF52DE", "#00C7BE", "#FF6B6B"];
  const DEFAULT_MODEL = "gpt-5.2";

  const S = {
    data: null,
    view: "profiles",
    editing: null,
    pendingDelete: null,
    formColor: COLORS[0],
    authMode: "chat_gpt_account",
    busy: false,
    overrideDirty: false,
    lastJson: "",
  };

  const $ = (selector, root = document) => root.querySelector(selector);
  const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));

  const esc = (value) =>
    String(value ?? "").replace(/[&<>"']/g, (c) => ({
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;",
    }[c]));

  const call = (command, args = {}) => invoke(command, args);

  function errText(error) {
    if (typeof error === "string") return error;
    if (error && typeof error.message === "string") return error.message;
    try {
      return JSON.stringify(error);
    } catch {
      return String(error);
    }
  }

  let toastTimer = null;
  function toast(message, kind = "ok") {
    const el = $("#toast");
    el.textContent = message;
    el.className = `toast ${kind}`;
    el.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { el.hidden = true; }, kind === "error" ? 6000 : 3200);
  }

  function fmtDate(iso) {
    if (!iso) return "";
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return "";
    return date.toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
  }

  // ---------------------------------------------------------------- state

  async function refresh(showErrors = false) {
    try {
      const next = await call("get_state");
      applyState(next);
    } catch (error) {
      if (showErrors) toast(errText(error), "error");
    }
  }

  function applyState(next) {
    S.data = next;
    S.lastJson = JSON.stringify(next);
    render();
  }

  async function act(button, fn) {
    if (S.busy) return;
    S.busy = true;
    if (button) button.disabled = true;
    try {
      await fn();
    } catch (error) {
      toast(errText(error), "error");
    } finally {
      S.busy = false;
      if (button && document.contains(button)) button.disabled = false;
    }
  }

  // ---------------------------------------------------------------- render

  function render() {
    if (!S.data) return;
    const d = S.data;
    $("#version-label").textContent = `v${d.version} · MIT`;
    const version2 = $("#version-label-2");
    if (version2) version2.textContent = `v${d.version} · MIT`;
    $$(".nav-item").forEach((btn) => btn.classList.toggle("active", btn.dataset.nav === S.view));
    $("#view-profiles").hidden = S.view !== "profiles";
    $("#view-settings").hidden = S.view !== "settings";
    renderImportButtons();
    renderEnvBanner();
    renderProfiles();
    renderSettings();
  }

  function renderImportButtons() {
    const info = S.data.manager_import;
    const pending = info.pending || 0;
    const show = info.available && pending > 0;
    const top = $("#import-btn");
    top.hidden = !show;
    if (show) top.textContent = `Import ${pending} from Codex Profile Manager`;
    const settingsBtn = $("#import-btn-settings");
    settingsBtn.disabled = !show;
    settingsBtn.textContent = show
      ? `Import ${pending} pending profile${pending === 1 ? "" : "s"}`
      : (info.available ? "Nothing new to import" : "No Codex Profile Manager data found");
  }

  function renderEnvBanner() {
    const el = $("#env-banner");
    const det = S.data.detection;
    if (S.view !== "profiles" || det.app_path) {
      el.hidden = true;
      return;
    }
    const invalidOverride = det.origin === "override";
    el.className = `banner${invalidOverride ? " error" : ""}`;
    el.innerHTML = `
      <span>${invalidOverride
        ? "The path set in Settings does not point to a valid ChatGPT.exe."
        : "ChatGPT / Codex desktop app not detected. Install it, or set its path in Settings."}</span>
      <button class="btn small" data-open-view="settings">Open Settings</button>`;
    el.hidden = false;
  }

  function renderProfiles() {
    const list = $("#profile-list");
    const profiles = S.data.profiles;
    if (!profiles.length) {
      list.innerHTML = `
        <div class="empty">
          <h3>No profiles yet</h3>
          <p>Create an isolated window with its own account, config and conversations.</p>
          <button class="btn primary" data-action="new">+ New profile</button>
        </div>`;
      return;
    }
    list.innerHTML = profiles.map(profileCard).join("");
  }

  function profileCard(view) {
    const p = view.profile;
    const id = esc(p.id);
    const ident = view.identity;
    let sub;
    if (p.auth_mode === "chat_gpt_account") {
      sub = ident
        ? `<span>${esc(ident.email)}</span>`
        : '<span style="color:#fbbf24">Not signed in</span>';
    } else {
      const key = view.has_api_key
        ? '<span class="muted">API key saved</span>'
        : '<span style="color:#f87171">API key missing</span>';
      sub = `${ident ? `<span>${esc(ident.email)}</span> · ` : ""}${key}`;
    }
    const plan = ident && ident.plan ? `<span class="plan">${esc(ident.plan)}</span>` : "";
    const kindLabel = p.auth_mode === "chat_gpt_account"
      ? "ChatGPT account"
      : (p.provider.kind === "official_open_ai_api" ? "OpenAI API" : (p.provider.name || "Custom API"));
    const model = p.provider.model || DEFAULT_MODEL;
    const effort = p.provider.reasoning_effort || "medium";
    const last = p.last_launched_at ? fmtDate(p.last_launched_at) : "";
    return `
      <article class="profile-card" style="--profile-color:${esc(p.color)}">
        <div class="card-head">
          <span class="profile-dot"></span>
          <div class="card-title">
            <h3 title="${esc(p.name)}">${esc(p.name)}</h3>
            <div class="sub">${sub} ${plan}</div>
          </div>
          <span class="badge ${view.running ? "running" : ""}">${view.running ? "Running" : "Stopped"}</span>
        </div>
        <div class="chips">
          <span class="chip">${esc(model)}</span>
          <span class="chip">${esc(effort)}</span>
          <span class="chip">${esc(kindLabel)}</span>
          <span class="chip ${view.sandbox_ok ? "ok" : "warn"}">${view.sandbox_ok ? "MXC sandbox" : `Sandbox: ${esc(view.sandbox_mode || "unset")}`}</span>
        </div>
        <div class="meta">
          <div class="meta-row"><span>CODEX_HOME</span><code title="${esc(p.codex_home)}">${esc(p.codex_home)}</code></div>
          ${last ? `<div class="meta-row"><span>Last opened</span><code>${esc(last)}</code></div>` : ""}
        </div>
        <div class="card-actions">
          ${view.running
            ? `<button class="btn danger" data-action="stop" data-id="${id}">Stop</button>`
            : `<button class="btn primary" data-action="launch" data-id="${id}">Open</button>`}
          <button class="btn" data-action="edit" data-id="${id}">Edit</button>
          <button class="btn ghost" data-action="folder" data-id="${id}">Folder</button>
          <button class="btn ghost" style="color:#fda4af" data-action="delete" data-id="${id}">Delete</button>
        </div>
        ${!view.sandbox_ok
          ? `<div class="card-foot"><button class="link-btn" data-action="repair" data-id="${id}">Fix sandbox (set mxc)</button></div>`
          : ""}
      </article>`;
  }

  function renderSettings() {
    const d = S.data;
    const det = d.detection;
    const box = $("#detection-box");
    const ok = Boolean(det.app_path);
    const origin = {
      store: "Microsoft Store package",
      override: "Manual override",
      manager: "Codex Profile Manager",
      candidate: "Common install folder",
      not_found: "Not found",
    }[det.origin] || det.origin || "Unknown";
    box.className = `detect-box ${ok ? "ok" : "bad"}`;
    box.innerHTML = `
      <span class="d-dot"></span>
      <div style="min-width:0">
        <div class="d-title">${ok ? "Detected" : "Not detected"} · ${esc(origin)}</div>
        ${ok
          ? `<div class="d-path">${esc(det.app_path)}</div>`
          : `<div class="d-detail">${esc(det.detail || "Set the path manually below.")}</div>`}
      </div>`;
    const input = $("#override-input");
    if (!S.overrideDirty && document.activeElement !== input) {
      input.value = d.settings.app_path_override || "";
    }
    $("#data-dir-label").textContent = d.data_dir;
    $("#default-home-label").textContent = d.default_codex_home;

    const profiles = d.profiles;
    const running = profiles.filter((p) => p.running).length;
    const signed = profiles.filter((p) => p.identity).length;
    const mxc = profiles.filter((p) => p.sandbox_ok).length;
    const rows = [
      ["App detected", ok ? "Yes" : "No"],
      ["Profiles", `${profiles.length} total · ${running} running`],
      ["Signed-in profiles", `${signed} of ${profiles.length}`],
      ["MXC sandbox", `${mxc} of ${profiles.length} profiles`],
      ["Legacy import", d.manager_import.available ? `${d.manager_import.pending} pending` : "Not found"],
    ];
    $("#diag-list").innerHTML = rows
      .map(([k, v]) => `<li><span class="k">${esc(k)}</span><span class="v">${esc(v)}</span></li>`)
      .join("");
  }

  // ---------------------------------------------------------------- profile modal

  function renderSwatches() {
    const palette = [...new Set([...COLORS, S.formColor])];
    $("#color-swatches").innerHTML = palette
      .map((color) => `<button type="button" class="swatch${color === S.formColor ? " selected" : ""}" style="background:${esc(color)}" data-color="${esc(color)}" title="${esc(color)}" aria-label="Color ${esc(color)}"></button>`)
      .join("");
  }

  function renderAuthUI() {
    $$("#auth-mode button").forEach((btn) => btn.classList.toggle("active", btn.dataset.mode === S.authMode));
    const api = S.authMode === "api_key";
    $("#api-fields").hidden = !api;
    const kind = $("#f-provider-kind").value;
    $("#custom-fields").hidden = kind !== "custom_responses";
    $("#auth-hint").textContent = api
      ? "The key is stored encrypted with Windows DPAPI and injected as an environment variable when the profile launches."
      : "Sign in with the ChatGPT account inside the isolated window on first open. No API key is stored.";
    const editing = Boolean(S.editing);
    const saved = editing && S.editing.has_api_key;
    $("#f-api-key").placeholder = saved ? "Saved key — leave blank to keep" : "sk-...";
    $("#api-key-hint").textContent = saved
      ? "A key is already stored for this profile. Leave the field empty to keep it."
      : "Encrypted with Windows DPAPI. Never written to config.toml or included in diagnostics.";
  }

  function showFormError(message) {
    const el = $("#form-error");
    el.textContent = message;
    el.hidden = false;
  }

  function openProfileModal(view) {
    S.editing = view;
    const p = view ? view.profile : null;
    $("#profile-modal-title").textContent = p ? "Edit profile" : "New profile";
    $("#profile-save-btn").textContent = p ? "Save changes" : "Create profile";
    $("#f-name").value = p ? p.name : "";
    S.formColor = p?.color || COLORS[0];
    S.authMode = p ? p.auth_mode : "chat_gpt_account";
    $("#f-provider-kind").value = p && p.auth_mode === "api_key" && p.provider.kind === "custom_responses"
      ? "custom_responses"
      : "official_open_ai_api";
    $("#f-provider-name").value = p ? (p.provider.name || "") : "";
    $("#f-base-url").value = p ? (p.provider.base_url || "") : "";
    $("#f-env-key").value = p ? (p.provider.env_key || "OPENAI_API_KEY") : "OPENAI_API_KEY";
    $("#f-model").value = p ? (p.provider.model || DEFAULT_MODEL) : DEFAULT_MODEL;
    $("#f-reasoning").value = p ? (p.provider.reasoning_effort || "medium") : "medium";
    $("#f-api-key").value = "";
    $("#f-inherit").checked = true;
    $("#f-mxc").checked = true;
    $("#create-extra").hidden = Boolean(p);
    $("#form-error").hidden = true;
    renderSwatches();
    renderAuthUI();
    $("#profile-modal").hidden = false;
    setTimeout(() => $("#f-name").focus(), 30);
  }

  function closeModal(id) {
    const el = document.getElementById(id);
    if (!el || el.hidden) return;
    el.hidden = true;
    if (id === "profile-modal") {
      S.editing = null;
      $("#form-error").hidden = true;
    }
    if (id === "delete-modal") S.pendingDelete = null;
  }

  async function submitProfile(event) {
    event.preventDefault();
    if (S.busy) return;
    $("#form-error").hidden = true;
    const name = $("#f-name").value.trim();
    if (!name) {
      showFormError("Profile name is required.");
      return;
    }
    const api = S.authMode === "api_key";
    const kind = api ? $("#f-provider-kind").value : "official_chat_gpt";
    const payload = {
      name,
      color: S.formColor,
      auth_mode: S.authMode,
      provider_kind: kind,
      provider_name: api ? $("#f-provider-name").value.trim() : "",
      base_url: api
        ? (kind === "custom_responses" ? $("#f-base-url").value.trim() : "https://api.openai.com/v1")
        : "",
      env_key: api ? ($("#f-env-key").value.trim() || "OPENAI_API_KEY") : "OPENAI_API_KEY",
      model: $("#f-model").value.trim() || DEFAULT_MODEL,
      reasoning_effort: $("#f-reasoning").value,
      api_key: api ? ($("#f-api-key").value.trim() || null) : null,
      inherit_resources: $("#f-inherit").checked,
      fix_sandbox_mxc: $("#f-mxc").checked,
    };
    if (api && kind === "custom_responses" && !payload.base_url) {
      showFormError("Base URL is required for a custom Responses-compatible provider.");
      return;
    }
    const wasEditing = Boolean(S.editing);
    if (wasEditing) payload.id = S.editing.profile.id;

    const button = $("#profile-save-btn");
    const label = button.textContent;
    S.busy = true;
    button.disabled = true;
    button.textContent = wasEditing ? "Saving…" : "Creating…";
    try {
      const next = await call("save_profile", { input: payload });
      closeModal("profile-modal");
      applyState(next);
      toast(wasEditing ? "Profile saved." : `Profile "${name}" created.`);
    } catch (error) {
      showFormError(errText(error));
    } finally {
      S.busy = false;
      button.disabled = false;
      button.textContent = label;
    }
  }

  // ---------------------------------------------------------------- delete modal

  function openDeleteModal(view) {
    S.pendingDelete = view;
    $("#delete-text").textContent = `Delete "${view.profile.name.trim()}"? ${view.running ? "This profile is currently running." : ""}`;
    $("#delete-files").checked = false;
    $("#delete-modal").hidden = false;
  }

  async function confirmDelete() {
    const view = S.pendingDelete;
    if (!view) return;
    const deleteData = $("#delete-files").checked;
    const button = $("#delete-confirm-btn");
    await act(button, async () => {
      const next = await call("delete_profile", {
        input: { id: view.profile.id, delete_data: deleteData },
      });
      closeModal("delete-modal");
      applyState(next);
      toast(deleteData ? "Profile and its local data were deleted." : "Profile deleted. Local files were kept.");
    });
  }

  // ---------------------------------------------------------------- actions

  function findView(id) {
    return S.data?.profiles.find((item) => item.profile.id === id) || null;
  }

  async function importProfiles(button) {
    const before = S.data?.profiles.length ?? 0;
    await act(button, async () => {
      const next = await call("import_manager");
      const added = next.profiles.length - before;
      S.data = next;
      S.lastJson = JSON.stringify(next);
      render();
      toast(added > 0
        ? `Imported ${added} profile${added === 1 ? "" : "s"} from Codex Profile Manager.`
        : "Nothing new to import.");
    });
  }

  function scheduleStatusRefresh() {
    setTimeout(() => refresh(false), 1500);
    setTimeout(() => refresh(false), 3800);
  }

  async function onProfileAction(button) {
    const action = button.dataset.action;
    if (action === "new") {
      openProfileModal(null);
      return;
    }
    const id = button.dataset.id;
    const view = findView(id);
    if (!view) return;

    if (action === "edit") {
      openProfileModal(view);
    } else if (action === "delete") {
      openDeleteModal(view);
    } else if (action === "launch") {
      await act(button, async () => {
        const next = await call("launch_profile", { id });
        applyState(next);
        toast(`Opening ${view.profile.name.trim()}…`);
        scheduleStatusRefresh();
      });
    } else if (action === "stop") {
      await act(button, async () => {
        const next = await call("stop_profile", { id });
        applyState(next);
        toast(`Stopped ${view.profile.name.trim()}.`);
      });
    } else if (action === "repair") {
      await act(button, async () => {
        const next = await call("repair_sandbox", { id });
        applyState(next);
        toast("Sandbox set to mxc. Reopen the profile to apply it.");
      });
    } else if (action === "folder") {
      await act(button, async () => {
        await call("open_path", { path: view.profile.codex_home });
      });
    }
  }

  function switchView(view) {
    S.view = view;
    if (view === "settings") S.overrideDirty = false;
    render();
    const main = $(".main");
    if (main) main.scrollTop = 0;
  }

  // ---------------------------------------------------------------- events

  function bindEvents() {
    $$(".nav-item").forEach((btn) => btn.addEventListener("click", () => switchView(btn.dataset.nav)));

    document.addEventListener("click", (event) => {
      const opener = event.target.closest("[data-open-view]");
      if (opener) switchView(opener.dataset.openView);
      const closer = event.target.closest("[data-close]");
      if (closer) closeModal(closer.dataset.close);
      const swatch = event.target.closest(".swatch");
      if (swatch) {
        S.formColor = swatch.dataset.color;
        renderSwatches();
      }
      const authBtn = event.target.closest("#auth-mode button");
      if (authBtn) {
        S.authMode = authBtn.dataset.mode;
        renderAuthUI();
      }
      const openDir = event.target.closest("[data-open-dir]");
      if (openDir) {
        const path = openDir.dataset.openDir === "home" ? S.data.default_codex_home : S.data.data_dir;
        call("open_path", { path }).catch((error) => toast(errText(error), "error"));
      }
    });

    $$(".modal-backdrop").forEach((backdrop) => {
      backdrop.addEventListener("click", (event) => {
        if (event.target === backdrop) closeModal(backdrop.id);
      });
    });

    $("#new-btn").addEventListener("click", () => openProfileModal(null));
    $("#profile-list").addEventListener("click", (event) => {
      const button = event.target.closest("[data-action]");
      if (button) onProfileAction(button);
    });

    $("#import-btn").addEventListener("click", (event) => importProfiles(event.currentTarget));
    $("#import-btn-settings").addEventListener("click", (event) => importProfiles(event.currentTarget));

    $("#auth-mode").addEventListener("click", () => {});
    $("#f-provider-kind").addEventListener("change", renderAuthUI);
    $("#profile-form").addEventListener("submit", submitProfile);

    $("#delete-confirm-btn").addEventListener("click", confirmDelete);
    $("#delete-files").addEventListener("change", () => {});

    $("#redetect-btn").addEventListener("click", async (event) => {
      await act(event.currentTarget, async () => {
        const next = await call("refresh_detection");
        applyState(next);
        toast("App detection refreshed.");
      });
    });

    $("#override-input").addEventListener("input", () => { S.overrideDirty = true; });

    $("#save-override-btn").addEventListener("click", async (event) => {
      const value = $("#override-input").value.trim();
      await act(event.currentTarget, async () => {
        const next = await call("save_settings", { input: { app_path_override: value || null } });
        S.overrideDirty = false;
        applyState(next);
        toast(next.detection.app_path ? "App path saved." : "Path saved, but no valid app was found there.");
      });
    });

    $("#clear-override-btn").addEventListener("click", async (event) => {
      await act(event.currentTarget, async () => {
        const next = await call("save_settings", { input: { app_path_override: null } });
        S.overrideDirty = false;
        $("#override-input").value = "";
        applyState(next);
        toast("Using automatic app detection.");
      });
    });

    $("#open-data-dir").addEventListener("click", () => {
      call("open_path", { path: S.data?.data_dir || "" }).catch((error) => toast(errText(error), "error"));
    });

    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        if (!$("#delete-modal").hidden) closeModal("delete-modal");
        else if (!$("#profile-modal").hidden) closeModal("profile-modal");
      }
    });
  }

  function pollStatus() {
    if (document.hidden) return;
    if (!$("#profile-modal").hidden || !$("#delete-modal").hidden) return;
    call("get_state")
      .then((next) => {
        const json = JSON.stringify(next);
        if (json !== S.lastJson) {
          S.data = next;
          S.lastJson = json;
          render();
        }
      })
      .catch(() => {});
  }

  function init() {
    bindEvents();
    $("#profile-list").innerHTML = '<div class="empty">Loading profiles…</div>';
    refresh(true).then(() => setInterval(pollStatus, 4000));
  }

  document.addEventListener("DOMContentLoaded", init);
})();
