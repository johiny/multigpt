/* MultiGPT — UI controller (vanilla JS, no build step). */
(() => {
  "use strict";

  const invoke = window.__TAURI__.core.invoke;
  const COLORS = ["#6C5CE7", "#007AFF", "#34C759", "#FF9F0A", "#FF375F", "#AF52DE", "#00C7BE", "#FF6B6B"];
  const DEFAULT_MODEL = "gpt-5.2";

  const win = window.__TAURI__.window?.getCurrentWindow();
  function savedPreferences() {
    try { return JSON.parse(localStorage.getItem("preferences")) || {}; }
    catch { return {}; }
  }
  const prefs = {
    theme: "dark", language: "es", privacy: false, autoHide: true,
    favorites: [], order: [], recent: false, avatars: {}, ...savedPreferences(),
  };
  const savePrefs = () => localStorage.setItem("preferences", JSON.stringify(prefs));
  const es = prefs.language === "es";
  const t = text => es && Object.hasOwn(spanish, text) ? spanish[text] : text;
  const systemTheme = matchMedia("(prefers-color-scheme: light)");
  const applyTheme = () => document.documentElement.classList.toggle("light",
    prefs.theme === "light" || (prefs.theme === "system" && systemTheme.matches));

  const S = {
    selected: null,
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

  function applyState(next) {
    const first = !S.data;
    S.data = next;
    S.lastJson = JSON.stringify(next);
    render();
    if (first) $("#search").focus();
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

    const version2 = $("#version-label-2");
    if (version2) version2.textContent = `v${d.version} · MIT`;
    $("#settings-btn").hidden = $("#actions").hidden = S.view !== "profiles";
    $("#back-btn").hidden = S.view === "profiles";
    $("#sync-btn").hidden = S.view !== "profiles";
    $("#sync-btn").disabled = !S.data;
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
    if (show) top.textContent = es ? `Importar ${pending} de Codex Profile Manager` : `Import ${pending} from Codex Profile Manager`;
    const settingsBtn = $("#import-btn-settings");
    settingsBtn.disabled = !show;
    settingsBtn.textContent = show
      ? es ? `Importar pendientes (${pending})` : `Import ${pending} pending profile${pending === 1 ? "" : "s"}`
      : (info.available ? t("Nothing new to import") : t("No Codex Profile Manager data found"));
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
        ? t("The path set in Settings does not point to a valid ChatGPT.exe.")
        : t("ChatGPT / Codex desktop app not detected. Install it, or set its path in Settings.")}</span>
      <button class="btn small" data-open-view="settings">${t("Open Settings")}</button>`;
    el.hidden = false;
  }

  const usage = new Map();
  const avatarOptions = ["", "💼", "🏠", "🎨", "🚀", "🧠", "💻", "📚", "🌱", "🎮"];
  function renderAvatars() {
    $("#avatars").innerHTML = avatarOptions.map((symbol, i) =>
      `<button type="button" data-avatar="${i}" aria-pressed="${symbol === S.avatar}">${symbol || t("Initials")}</button>`
    ).join("");
  }

  const usageInterval = 5 * 60_000;
  let checkingUsage = false;

  function currentUsage(view) {
    const {profile, identity} = view;
    const entry = usage.get(profile.id);
    if (entry && (entry.account !== identity?.email || entry.accountId !== identity?.account_id
        || profile.auth_mode !== "chat_gpt_account")) {
      usage.delete(profile.id);
      return undefined;
    }
    return entry;
  }

  function liveWindows(entry) {
    return (entry?.windows || []).filter(w => !w.resetsAt || w.resetsAt * 1000 > Date.now());
  }

  function limitPanel(entry) {
    const rows = liveWindows(entry).map(w => {
      const mins = w.windowDurationMins;
      const duration = !mins ? "Codex" : mins % 1440 === 0 ? mins / 1440 + " d"
        : mins % 60 === 0 ? mins / 60 + " h" : mins + " min";
      const reset = w.resetsAt ? `<time>${t("Resets")} ${fmtDate(w.resetsAt * 1000)}</time>` : "";
      const remaining = Math.max(0, Math.min(100, 100 - w.usedPercent));
      const percent = remaining > 0 && remaining < 0.1 ? "&lt;0.1" : Number(remaining.toFixed(1));
      const label = `${duration} · ${percent}% ${t("left")}`;
      // Interpolate from red through amber to green as availability increases.
      const hue = remaining <= 50 ? remaining * 0.9 : 45 + (remaining - 50) * 2.1;
      return `<div class="usage-row" style="--hue:${hue}">
        <span>${duration} · <strong>${percent}% ${t("left")}</strong></span>
        <progress max="100" value="${remaining}" aria-label="${label}"></progress>
        ${reset}</div>`;
    }).join("");
    const checked = entry?.time ? `${t("Last checked")} · ${fmtDate(entry.time)}` : "";
    const error = entry?.error ? `<div class="warn">${t(entry.error)} ${rows ? checked : ""}</div>` : "";
    const content = rows || error ? rows + error : t("Checking…");
    return `<div class="limits" title="${checked}">${content}</div>`;
  }

  // Update only this profile so a background response preserves focus and open menus.
  function paintUsage(view) {
    const card = $$(".profile-card").find(el => el.dataset.id === view.profile.id);
    if (!card || !$(".limits", card)) return;
    const entry = currentUsage(view);
    $(".limits", card).outerHTML = limitPanel(entry);
    const button = $('[data-action="limits"]', card);
    button.disabled = !!entry?.pending;
    button.textContent = t(entry?.pending ? "Checking…" : "Refresh usage");
  }

  async function refreshUsage() {
    if (checkingUsage || !S.data) return;
    checkingUsage = true;
    try {
      while (!document.hidden && !S.busy && S.view === "profiles" && !$(".modal-backdrop:not([hidden])")) {
        const view = orderedProfiles().find(v => v.profile.auth_mode === "chat_gpt_account"
          && v.identity && (currentUsage(v)?.nextAt || 0) <= Date.now());
        if (!view) break;
        if (win && !(await win.isVisible().catch(() => false))) break;
        const id = view.profile.id;
        if (findView(id) !== view) continue;
        const entry = {...currentUsage(view), account: view.identity.email,
          accountId: view.identity.account_id, pending: true, error: null};
        usage.set(id, entry);
        paintUsage(view);
        try {
          const windows = await call("read_limits", {id});
          if (!Array.isArray(windows) || !liveWindows({windows}).length) throw new Error("unavailable");
          entry.windows = windows;
          entry.time = Date.now();
        } catch (error) {
          entry.error = error === "missing_cli" ? "Codex CLI not found." : "No usage data. Check the connection and sign-in.";
        } finally {
          entry.pending = false;
          const resets = liveWindows(entry).filter(w => w.resetsAt).map(w => w.resetsAt * 1000);
          entry.nextAt = Math.min(Date.now() + usageInterval, ...resets);
          if (usage.get(id) === entry && findView(id)) paintUsage(findView(id));
        }
      }
    } finally {
      checkingUsage = false;
    }
  }

  function orderedProfiles() {
    const rank = new Map(prefs.order.map((id, i) => [id, i]));
    const last = p => Date.parse(p.last_launched_at) || 0;
    const score = id => rank.get(id) ?? rank.size;
    return [...S.data.profiles].sort(({profile: a}, {profile: b}) =>
      Number(prefs.favorites.includes(b.id)) - Number(prefs.favorites.includes(a.id))
        || (prefs.recent && last(b) - last(a))
        || score(a.id) - score(b.id));
  }

  function renderProfiles() {
    const list = $("#profile-list");
    const profiles = orderedProfiles();
    $(".search").hidden = !profiles.length;
    $("#profile-heading").hidden = !!profiles.length;
    $("#profile-heading").textContent = t("Welcome to MultiGPT");
    if (!profiles.length) {
      $("#search").value = "";
      list.innerHTML = `
        <div class="empty">
          <img width="56" height="56" src="icon.png" alt="">
          <h3>${t("Create your first profile")}</h3>
          <p>${t("Each profile opens in its own window with separate sign-in and chat history.")}</p>
        </div>`;
      return;
    }
    const query = $("#search").value.trim().toLowerCase();
    const matches = profiles.filter(({ profile, identity }) =>
      [profile.name, prefs.privacy ? null : identity?.email, profile.provider.name, profile.provider.model]
        .some(value => value?.toLowerCase().includes(query)));
    const expanded = new Set($$("details[open]", list).map(el => el.dataset.id));
    if (!matches.some(v => v.profile.id === S.selected)) S.selected = matches[0]?.profile.id;
    list.innerHTML = matches.map(v => profileCard(v, profiles.indexOf(v))).join("")
      || `<p class="empty">${t("No matching profiles")}</p>`;
    for (const details of $$("details", list)) details.open = expanded.has(details.dataset.id);
  }

  function profileCard(view, index) {
    const p = view.profile;
    const id = esc(p.id);
    const favorite = prefs.favorites.includes(p.id);
    const account = p.auth_mode === "chat_gpt_account";
    const ident = account ? view.identity : null;
    const limits = currentUsage(view);
    const expired = ident?.access_expires_at != null && ident.access_expires_at <= Date.now() / 1000;
    const warning = expired ? t("Check session") : "";
    const email = prefs.privacy ? "••••••••" : esc(ident?.email);
    let sub;
    if (p.auth_mode === "chat_gpt_account") {
      sub = ident
        ? `<span>${email}</span>`
        : `<span style="color:#fbbf24">${t("Not signed in")}</span>`;
    } else {
      const key = view.has_api_key
        ? `<span class="muted">${t("API key saved")}</span>`
        : `<span style="color:#f87171">${t("API key missing")}</span>`;
      sub = `${ident ? `<span>${email}</span> · ` : ""}${key}`;
    }
    const plan = ident && ident.plan ? `<span class="plan">${esc(ident.plan)}</span>` : "";
    const kindLabel = p.auth_mode === "chat_gpt_account"
      ? t("ChatGPT account")
      : (p.provider.kind === "official_open_ai_api" ? "OpenAI API" : (p.provider.name || "Custom API"));
    const model = p.provider.model || DEFAULT_MODEL;
    const effort = p.provider.reasoning_effort || "medium";
    const last = p.last_launched_at ? fmtDate(p.last_launched_at) : "";
    const initials = p.name.trim().split(/\s+/).slice(0, 2)
      .map(word => Array.from(word)[0]).join("").toUpperCase();
    return `
      <article draggable="true" data-id="${id}" class="profile-card ${S.selected === p.id ? "selected" : ""}" style="--profile-color:${esc(p.color)}">
        <div class="card-head">
          <span class="avatar ${view.running ? "running" : ""}" aria-hidden="true">${esc(prefs.avatars[p.id] || initials)}</span>
          <div class="card-title">
            <div class="name-line"><h3 title="${esc(p.name)}">${favorite ? '<span class="star">★</span>' : ""}${esc(p.name)}</h3>${plan}</div>
            <div class="sub">${sub}</div>
            ${warning ? `<div class="warn status">${warning}</div>` : ""}
          </div>
          ${index < 9 ? `<span class="shortcut">Ctrl ${index+1}</span>` : ""}
          ${view.running
            ? `<button class="btn switch" data-action="launch" data-id="${id}" aria-label="${es ? "Cambiar a" : "Switch to"} ${esc(p.name)}">${t("Switch")}</button>`
            : `<button class="btn" data-action="launch" data-id="${id}" aria-label="${t("Open")} ${esc(p.name)}">${t("Open")}</button>`}
        </div>
        ${account && ident ? limitPanel(limits) : ""}
        <details data-id="${id}">
          <summary aria-label="${t("Details and actions")} · ${esc(p.name)}" title="${t("Details and actions")}">•••</summary>
          <div class="details-body">
            <div class="chips">
              <span class="chip">${esc(model)}</span>
              <span class="chip">${esc(effort)}</span>
              <span class="chip">${esc(kindLabel)}</span>
              <span class="chip ${view.sandbox_ok ? "ok" : "warn"}">${view.sandbox_ok ? "MXC sandbox" : `Sandbox: ${esc(view.sandbox_mode || "unset")}`}</span>
            </div>
            <div class="meta">
              <div class="meta-row"><span>CODEX_HOME</span><code title="${esc(p.codex_home)}">${esc(p.codex_home)}</code></div>
              ${last ? `<div class="meta-row"><span>${t("Last used")}</span><code>${esc(last)}</code></div>` : ""}
            </div>
            ${expired ? `<p class="warn">${t("Local access token expired. Open the profile to check whether Codex renews it.")}</p>` : ""}
            <div class="card-actions">
              ${account && ident ? `<button class="btn" data-action="limits" ${limits?.pending ? "disabled" : ""}>${t(limits?.pending ? "Checking…" : "Refresh usage")}</button>` : ""}
              <button class="btn" data-action="favorite" data-id="${id}">${t(favorite ? "Unpin" : "Favorite")}</button>
              ${view.running ? `<button class="btn danger" data-action="stop" data-id="${id}">${t("Stop")}</button>` : ""}
              <button class="btn" data-action="edit" data-id="${id}">${t("Edit")}</button>
              <button class="btn ghost" data-action="folder" data-id="${id}">${t("Folder")}</button>
              <button class="btn ghost danger" data-action="delete" data-id="${id}">${t("Delete")}</button>
            </div>
            ${!view.sandbox_ok
              ? `<div class="card-foot"><button class="link-btn" data-action="repair" data-id="${id}">${t("Fix sandbox (set mxc)")}</button></div>`
              : ""}
          </div>
        </details>
      </article>`;
  }

  function renderSettings() {
    const d = S.data;
    const det = d.detection;
    const box = $("#detection-box");
    const ok = Boolean(det.app_path);
    const origin = {
      store: t("Microsoft Store package"),
      override: t("Manual override"),
      manager: "Codex Profile Manager",
      candidate: t("Common install folder"),
      not_found: t("Not found"),
    }[det.origin] || det.origin || "Unknown";
    box.className = `detect-box ${ok ? "ok" : "bad"}`;
    box.innerHTML = `
      <span class="d-dot"></span>
      <div style="min-width:0">
        <div class="d-title">${ok ? t("Detected") : t("Not detected")} · ${esc(t(origin))}</div>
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
      [t("App detected"), ok ? t("Yes") : "No"],
      ["Profiles", `${profiles.length} total · ${running} ${es ? "en uso" : "running"}`],
      [t("Signed-in profiles"), `${signed} ${es ? "de" : "of"} ${profiles.length}`],
      ["MXC sandbox", `${mxc} / ${profiles.length}`],
      [t("Legacy import"), d.manager_import.available ? `${d.manager_import.pending} ${es ? "pendientes" : "pending"}` : t("Not found")],
    ];
    $("#diag-list").innerHTML = rows
      .map(([k, v]) => `<li><span class="k">${esc(t(k))}</span><span class="v">${esc(v)}</span></li>`)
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
      ? t("The key is stored encrypted with Windows DPAPI and injected as an environment variable when the profile launches.")
      : t("Sign in with the ChatGPT account inside the isolated window on first open. No API key is stored.");
    const editing = Boolean(S.editing);
    const provider = S.editing?.profile.provider;
    const base = kind === "custom_responses" ? $("#f-base-url").value.trim() : "https://api.openai.com/v1";
    const changed = editing && (provider.kind !== kind || (provider.base_url || "").trim() !== base);
    const saved = editing && S.editing.has_api_key && !changed;
    $("#f-api-key").placeholder = saved ? t("Saved key — leave blank to keep") : "sk-...";
    $("#api-key-hint").textContent = changed && S.editing.has_api_key
      ? t("Enter a new key for this provider or URL.")
      : saved
      ? t("A key is already stored for this profile. Leave the field empty to keep it.")
      : t("Encrypted with Windows DPAPI. Never written to config.toml or included in diagnostics.");
  }

  function showFormError(message) {
    const el = $("#form-error");
    el.textContent = message;
    el.hidden = false;
  }

  function openProfileModal(view) {
    S.editing = view;
    const p = view ? view.profile : null;
    $("#profile-modal-title").textContent = p ? t("Edit profile") : t("New profile");
    $("#profile-save-btn").textContent = p ? t("Save changes") : t("Create profile");
    $("#f-name").value = p ? p.name : "";
    S.avatar = p ? prefs.avatars[p.id] || "" : "";
    renderAvatars();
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
    if (id === "sync-modal") {
      if (sync.phase === "copy") return;
      sync.request++;
      sync.catalog = null;
      $("#sync-list").replaceChildren();
      $("#sync-message").textContent = "";
      $("#app").inert = false;
    }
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
      showFormError(t("Profile name is required."));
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
      showFormError(t("Base URL is required for a custom Responses-compatible provider."));
      return;
    }
    const wasEditing = Boolean(S.editing);
    if (wasEditing) payload.id = S.editing.profile.id;

    const button = $("#profile-save-btn");
    const label = button.textContent;
    S.busy = true;
    button.disabled = true;
    button.textContent = wasEditing ? t("Saving…") : t("Creating…");
    try {
      const next = await call("save_profile", { input: payload });
      const id = payload.id ?? next.profiles.find(v => !findView(v.profile.id))?.profile.id;
      if (id) {
        prefs.avatars = {...prefs.avatars, [id]: S.avatar};
        savePrefs();
        usage.delete(id);
      }
      $("#search").value = "";
      closeModal("profile-modal");
      applyState(next);
      toast(wasEditing ? t("Profile saved.") : es ? "Perfil creado." : `Profile "${name}" created.`);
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
    $("#delete-text").textContent = es ? `¿Eliminar el perfil «${view.profile.name.trim()}»?` : `Delete "${view.profile.name.trim()}"? ${view.running ? "This profile is currently running." : ""}`;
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
      const id = view.profile.id;
      usage.delete(id);
      delete prefs.avatars[id];
      prefs.favorites = prefs.favorites.filter(item => item !== id);
      prefs.order = prefs.order.filter(item => item !== id);
      savePrefs();
      closeModal("delete-modal");
      applyState(next);
      toast(deleteData ? t("Profile and its local data were deleted.") : t("Profile deleted. Local files were kept."));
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
        ? es ? `Perfiles importados · ${added}` : `Imported ${added} profile${added === 1 ? "" : "s"} from Codex Profile Manager.`
        : t("Nothing new to import"));
    });
  }

  function scheduleStatusRefresh() {
    setTimeout(pollStatus, 1500);
  }

  async function onProfileAction(button, data = button.dataset) {
    const action = data.action;
    const id = data.id ?? button?.closest("article")?.dataset.id;
    const view = findView(id);
    if (!view) return;

    if (action === "limits") {
      const entry = currentUsage(view);
      if (entry) entry.nextAt = 0;
      refreshUsage();
    } else if (action === "favorite") {
      prefs.favorites = prefs.favorites.includes(id)
        ? prefs.favorites.filter(item => item !== id) : [...prefs.favorites, id];
      savePrefs();
      S.selected = id;
      renderProfiles();
      $(".selected").scrollIntoView({ block: "nearest" });
    } else if (action === "edit") {
      openProfileModal(view);
    } else if (action === "delete") {
      openDeleteModal(view);
    } else if (action === "launch") {
      await act(button, async () => {
        const next = await call("launch_profile", { id });
        applyState(next);
        if (prefs.autoHide && win) {
          $("#search").value = "";
          renderProfiles();
          await win.hide();
        } else if (!view.running) toast(es ? `Abriendo ${view.profile.name.trim()}…` : `Opening ${view.profile.name.trim()}…`);
        scheduleStatusRefresh();
      });
    } else if (action === "stop") {
      await act(button, async () => {
        const next = await call("stop_profile", { id });
        applyState(next);
        toast(es ? "Perfil detenido." : `Stopped ${view.profile.name.trim()}.`);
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
    if (view === "profiles") refreshUsage();
  }

  // ---------------------------------------------------------------- events

  const sync = { request: 0, phase: "select", catalog: null };

  function syncPhase(phase, message) {
    sync.phase = phase;
    const choosing = phase === "select";
    $("#sync-picker").hidden = !choosing || !sync.catalog;
    $("#sync-from").disabled = !choosing;
    $("#sync-to").disabled = !choosing || !$("#sync-to").value;
    $("#sync-message").textContent = message;
    $("#sync-cancel").textContent = t(choosing ? "Cancel" : phase === "review" ? "Back" : "Close");
    $("#sync-cancel").disabled = $("#sync-modal [data-close]").disabled = phase === "copy";
    $("#sync-submit").hidden = phase === "done";
    $("#sync-submit").disabled = phase === "copy" || (choosing && !$("#sync-list input:checked"));
    $("#sync-submit").textContent = t(choosing ? "Review" : phase === "copy" ? "Copying…" : "Copy");
    $("#sync-modal .modal-body").scrollTop = 0;
  }

  function syncOptions(select, profiles, selected) {
    select.replaceChildren(...profiles.map(({profile}) => new Option(profile.name, profile.id)));
    if (profiles.some(v => v.profile.id === selected)) select.value = selected;
  }

  const syncHint = "Select a project for all its chats, or individual conversations.";

  function showCatalog({projects, threads}) {
    const groups = projects.map(p => ({...p, items: []}));
    const unassigned = {name: t("No project"), roots: [], items: []};
    for (const item of threads) {
      (groups.find(g => g.id === item.project) || unassigned).items.push(item);
    }
    if (unassigned.items.length) groups.push(unassigned);
    $("#sync-list").innerHTML = groups.map(group => `
      <details>
        <summary>
          <input type="checkbox" data-group="${esc(group.id || "")}" aria-label="${esc(group.name)}">
          <div><b>${esc(group.name)}</b> · ${group.items.length}
          <small>${esc(group.roots.join(" · "))}</small></div>
        </summary>
        ${group.items.map(item => `<label class="check">
          <input type="checkbox" data-thread="${esc(item.id)}">
          <span>${esc(item.title || t("Untitled"))}<small>${esc(fmtDate(item.updated * 1000))}</small></span>
        </label>`).join("")}
      </details>`).join("");
    syncPhase("select", t(groups.length ? syncHint : "No local projects or conversations found."));
  }

  async function loadCatalog() {
    const request = ++sync.request;
    const source = $("#sync-from").value;
    syncOptions($("#sync-to"), orderedProfiles().filter(v => v.profile.id !== source), $("#sync-to").value);
    sync.catalog = null;
    $("#sync-filter").value = "";
    $("#sync-list").replaceChildren();
    if (!$("#sync-to").value) return syncPhase("select", t("Create another profile to sync."));
    syncPhase("select", t("Loading Codex history…"));
    try {
      const data = await call("sync_catalog", {source});
      if (request !== sync.request) return;
      sync.catalog = data;
      showCatalog(data);
    } catch (err) {
      if (request === sync.request) syncPhase("select", err === "missing_cli" ? t("Codex CLI not found.")
        : (es ? "No se pudo leer el historial. " : "Could not read history. ") + errText(err));
    }
  }

  function bindSync() {
    $("#sync-btn").onclick = () => {
      if (!S.data || S.busy) return;
      syncOptions($("#sync-from"), orderedProfiles(), S.selected);
      $("#app").inert = true;
      $("#sync-modal").hidden = false;
      loadCatalog();
      $("#sync-from").focus();
    };
    $("#sync-from").onchange = loadCatalog;
    $("#sync-list").onchange = event => {
      const box = event.target;
      const group = box.closest("details");
      const all = $("input[data-group]", group);
      const items = $$("input[data-thread]", group);
      if (box === all) {
        for (const item of items) item.checked = all.checked;
      } else {
        all.checked = items.every(item => item.checked);
        all.indeterminate = !all.checked && items.some(item => item.checked);
      }
      $("#sync-submit").disabled = !$("#sync-list input:checked");
    };
    $("#sync-filter").oninput = event => {
      const query = event.target.value.trim().toLowerCase();
      for (const group of $$("#sync-list details")) {
        const match = $("summary", group).textContent.toLowerCase().includes(query);
        for (const row of $$("label", group)) {
          row.hidden = !match && !row.textContent.toLowerCase().includes(query);
        }
        group.hidden = !match && !$("label:not([hidden])", group);
        if (query && !group.hidden) group.open = true;
      }
    };
    $("#sync-cancel").onclick = () => {
      if (sync.phase === "review") syncPhase("select", t(syncHint));
      else closeModal("sync-modal");
    };
    $("#sync-submit").onclick = async () => {
      const source = $("#sync-from").value;
      const destination = $("#sync-to").value;
      const projects = $$("#sync-list [data-group]:checked").map(el => el.dataset.group).filter(Boolean);
      const threads = $$("#sync-list [data-thread]:checked").map(el => el.dataset.thread);
      if (sync.phase === "select") {
        const count = es ? `Proyectos completos · ${projects.length}\nConversaciones · ${threads.length}`
          : `Full projects · ${projects.length}\nConversations · ${threads.length}`;
        const titles = sync.catalog.threads.filter(item => threads.includes(item.id))
          .map(item => "• " + (item.title || t("Untitled")));
        const names = sync.catalog.projects.filter(p => projects.includes(p.id)).map(p => p.name);
        syncPhase("review", [count, [...names, ...titles].join("\n"),
          t("Only visible user and assistant text is copied. Messages may contain sensitive data. Project folders are shared. Files, attachments and login credentials are excluded."),
          t("Changed conversations become new copies. Existing chats stay intact.")].join("\n\n"));
        return;
      }
      if (sync.phase !== "review") return;
      syncPhase("copy", t("Copying…"));
      try {
        const r = await call("sync_copy", {source, destination, projects, threads});
        syncPhase("done", es
          ? `Proyectos creados · ${r.created}\nConversaciones copiadas · ${r.copied}\nYa existentes · ${r.skipped}\nSin copiar · ${r.failed}\nCon título o proyecto pendiente · ${r.incomplete}\n\nSi no aparecen, vuelve a abrir el perfil de destino.`
          : `Projects created · ${r.created}\nChats copied · ${r.copied}\nAlready present · ${r.skipped}\nFailed · ${r.failed}\nTitle or project pending · ${r.incomplete}\n\nReopen the destination profile if needed.`);
      } catch (err) {
        syncPhase("done", (es ? "No se completó la copia. Revisa el destino. " : "Copy incomplete. Check the destination. ") + errText(err));
      }
    };
  }

  function bindEvents() {
    bindSync();
    $("#avatars").addEventListener("click", event => {
      const btn = event.target.closest("[data-avatar]");
      if (!btn) return;
      S.avatar = avatarOptions[btn.dataset.avatar];
      renderAvatars();
    });
    $("#search").addEventListener("input", () => {
      S.selected = null;
      if (S.data) renderProfiles();
    });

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
      else event.target.closest(".card-head")?.querySelector("[data-action=launch]").click();
    });

    $("#import-btn").addEventListener("click", (event) => importProfiles(event.currentTarget));
    $("#import-btn-settings").addEventListener("click", (event) => importProfiles(event.currentTarget));

    $("#auth-mode").addEventListener("click", () => {});
    $("#f-base-url").addEventListener("input", renderAuthUI);
    $("#f-provider-kind").addEventListener("change", renderAuthUI);
    $("#profile-form").addEventListener("submit", submitProfile);

    $("#delete-confirm-btn").addEventListener("click", confirmDelete);
    $("#delete-files").addEventListener("change", () => {});

    $("#redetect-btn").addEventListener("click", async (event) => {
      await act(event.currentTarget, async () => {
        const next = await call("refresh_detection");
        applyState(next);
        toast(t("App detection refreshed."));
      });
    });

    $("#override-input").addEventListener("input", () => { S.overrideDirty = true; });

    $("#save-override-btn").addEventListener("click", async (event) => {
      const value = $("#override-input").value.trim();
      await act(event.currentTarget, async () => {
        const next = await call("save_settings", { input: { app_path_override: value || null } });
        S.overrideDirty = false;
        applyState(next);
        toast(next.detection.app_path ? t("App path saved.") : "Path saved, but no valid app was found there.");
      });
    });

    $("#clear-override-btn").addEventListener("click", async (event) => {
      await act(event.currentTarget, async () => {
        const next = await call("save_settings", { input: { app_path_override: null } });
        S.overrideDirty = false;
        $("#override-input").value = "";
        applyState(next);
        toast(t("Using automatic app detection."));
      });
    });

    $("#open-data-dir").addEventListener("click", () => {
      call("open_path", { path: S.data?.data_dir || "" }).catch((error) => toast(errText(error), "error"));
    });

    document.addEventListener("keydown", event => {
      if (event.isComposing) return;
      const modal = $(".modal-backdrop:not([hidden])");
      if (event.key === "Escape") {
        event.preventDefault();
        if (modal) closeModal(modal.id);
        else if (S.view !== "profiles") switchView("profiles");
        else win?.hide();
        return;
      }
      if (modal || S.busy || !S.data || S.view !== "profiles") return;
      if (event.ctrlKey && /^[1-9]$/.test(event.key)) {
        event.preventDefault();
        const view = orderedProfiles()[Number(event.key)-1];
        if (view && !event.repeat) onProfileAction(null, {action:"launch", id:view.profile.id});
        return;
      }
      const rows = $$(".profile-card");
      if (!rows.length) return;
      const current = rows.findIndex(row => row.dataset.id === S.selected);
      if (event.key === "ArrowUp" || event.key === "ArrowDown") {
        event.preventDefault();
        const i = (current + (event.key === "ArrowUp" ? -1 : 1) + rows.length) % rows.length;
        S.selected = rows[i].dataset.id;
        rows.forEach((row, n) => row.classList.toggle("selected", n === i));
        rows[i].scrollIntoView({block:"nearest"});
        $("#search").focus({preventScroll:true});
      } else if (event.key === "Enter" && !event.target.closest("button,summary")) {
        event.preventDefault();
        if (!event.repeat) rows[current]?.querySelector("[data-action=launch]").click();
      }
    });

    let dragged;
    const list = $("#profile-list");
    list.addEventListener("dragstart", e => {
      dragged = e.target.closest(".profile-card")?.dataset.id;
      if (!dragged) return;
      e.dataTransfer.setData("text/plain", dragged);
      e.dataTransfer.effectAllowed = "move";
    });
    list.addEventListener("dragover", e => {
      const target = e.target.closest(".profile-card");
      if (!dragged || !target || target.dataset.id === dragged) return;
      e.preventDefault();
      $(".drop-target")?.classList.remove("drop-target");
      target.classList.add("drop-target");
    });
    list.addEventListener("dragend", () => {
      dragged = null;
      $(".drop-target")?.classList.remove("drop-target");
    });
    list.addEventListener("drop", e => {
      e.preventDefault();
      const target = e.target.closest(".profile-card")?.dataset.id;
      if (!target || !dragged || target === dragged) return;
      const ids = orderedProfiles().map(v => v.profile.id);
      const index = ids.indexOf(target);
      ids.splice(ids.indexOf(dragged), 1);
      ids.splice(index, 0, dragged);
      if (prefs.recent) {
        prefs.recent = $("#recent").checked = false;
        toast(t("Manual order restored"));
      }
      prefs.order = ids;
      prefs.favorites = prefs.favorites.filter(id => id !== dragged);
      if (prefs.favorites.includes(target)) prefs.favorites.push(dragged);
      S.selected = dragged;
      dragged = null;
      savePrefs();
      renderProfiles();
    });
  }

  function preferences() {
    applyTheme();
    systemTheme.addEventListener("change", applyTheme);
    for (const key of ["theme","language","privacy","autoHide","recent"]) {
      const input = document.getElementById(key);
      const attr = input.type === "checkbox" ? "checked" : "value";
      input[attr] = prefs[key];
      input.onchange = () => {
        prefs[key] = input[attr];
        savePrefs();
        applyTheme();
        if (key === "language") { sessionStorage.setItem("returnSettings", "1"); location.reload(); }
        else if (S.data) renderProfiles();
      };
    }
    $("#minimize").onclick = () => win?.minimize();
    $("#hide").onclick = () => win?.hide();
    const startup = $("#startup");
    call("plugin:autostart|is_enabled").then(enabled => {
      startup.checked = enabled === true;
      startup.disabled = false;
    }).catch(error => startup.title = errText(error));
    startup.onchange = async () => {
      startup.disabled = true;
      try {
        await call("plugin:autostart|" + (startup.checked ? "enable" : "disable"));
      } catch (error) {
        startup.checked = !startup.checked;
        toast(errText(error), "error");
      } finally { startup.disabled = false; }
    };
  }

  let lastPoll = Date.now() / 1000;
  let polling = false;
  async function pollStatus() {
    if (polling || S.busy || document.hidden) return;
    const now = Date.now() / 1000;
    if (S.data && S.data.profiles.some(({profile, identity}) => {
      const times = [identity?.access_expires_at, ...(usage.get(profile.id)?.windows || []).map(w => w.resetsAt)];
      return times.some(time => time && time > lastPoll && time <= now);
    })) renderProfiles();
    lastPoll = now;
    if ($(".modal-backdrop:not([hidden])")) return;
    polling = true;
    const previous = S.data;
    try {
      const next = await call("get_state");
      if (S.busy || previous !== S.data) return;
      if (JSON.stringify(next) !== S.lastJson) applyState(next);
    } catch (error) {
      if (!S.data) $("#profile-list").textContent = errText(error);
    } finally {
      polling = false;
      refreshUsage();
      $("#new-btn").disabled = $("#settings-btn").disabled = !S.data;
    }
  }

  async function onShow() {
    pollStatus();
    if (S.view === "profiles" && !$(".modal-backdrop:not([hidden])")) {
      $("#search").focus({preventScroll:true});
      $("#search").select();
    }
    const [registered, message] = await call("desktop_status");
    $("#shortcut-status").textContent = registered
      ? t("Ctrl + Alt + G opens MultiGPT from any app.")
      : t("Ctrl + Alt + G is unavailable. Open MultiGPT from the system tray.");
    if (message) toast(message, "error");
  }

  function init() {
    if (sessionStorage.getItem("returnSettings")) {
      sessionStorage.removeItem("returnSettings");
      S.view = "settings";
    }
    preferences();
    translateStatic(t, prefs.language);
    bindEvents();
    $("#profile-list").innerHTML = `<div class="empty">${t("Loading profiles…")}</div>`;
    $("#new-btn").disabled = $("#settings-btn").disabled = true;
    document.addEventListener("visibilitychange", pollStatus);
    window.addEventListener("focus", onShow);
    onShow();
    setInterval(pollStatus, 4000);
  }

  document.addEventListener("DOMContentLoaded", init);
})();
