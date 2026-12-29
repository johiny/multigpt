/* MultiGPT — UI controller (vanilla JS, no build step). */
(() => {
  "use strict";

  const invoke = window.__TAURI__.core.invoke;
  const COLORS = ["#6C5CE7", "#007AFF", "#34C759", "#FF9F0A", "#FF375F", "#AF52DE", "#00C7BE", "#FF6B6B"];

  const win = window.__TAURI__.window?.getCurrentWindow();
  function savedPreferences() {
    try { return JSON.parse(localStorage.getItem("preferences")) || {}; }
    catch { return {}; }
  }
  const prefs = {
    theme: "dark", language: "es", privacy: false, autoHide: false,
    favorites: [], order: [], recent: false, avatars: {}, ...savedPreferences(),
  };
  const savePrefs = () => localStorage.setItem("preferences", JSON.stringify(prefs));
  const es = prefs.language === "es";
  const translations = prefs.language === "zh-CN" ? chinese : es ? spanish : {};
  const t = text => Object.hasOwn(translations, text) ? translations[text] : text;
  const systemTheme = matchMedia("(prefers-color-scheme: light)");
  const applyTheme = () => document.documentElement.classList.toggle("light",
    prefs.theme === "light" || (prefs.theme === "system" && systemTheme.matches));

  const S = {
    selected: null,
    data: null,
    view: "profiles",
    editing: null,
    pendingDelete: null,
    closing: null,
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

  const toastKinds = {
    ok: ["Success", "M10 16l4 4 8-8", 3200],
    info: ["Activity", "M7 16h5l3-7 3 14 3-7h4", 3200],
    warn: ["Warning", "M16 10v7m0 4v.2", 6000],
    error: ["Error", "M11.5 11.5l9 9m0-9-9 9", 6000],
  };

  let countdown;
  function toast(message, kind = "ok") {
    const el = $("#toast");
    const [label, path, duration] = toastKinds[kind];
    countdown?.cancel();
    el.className = "toast " + kind;
    el.querySelector(".toast-label").textContent = t(label);
    el.querySelector(".toast-message").textContent = message;
    el.querySelector(".toast-mark").setAttribute("d", path);
    el.hidden = false;

    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (!reduced) el.animate([{opacity: 0, transform: "translateY(6px)"}, {opacity: 1, transform: "none"}],
      {duration: 180, easing: "ease-out"});
    const timer = el.querySelector(".toast-time").animate(
      reduced ? [] : [{transform: "scaleX(1)"}, {transform: "scaleX(0)"}], duration);
    countdown = timer;
    const dismiss = () => {
      if (countdown !== timer) return;
      countdown = null;
      timer.cancel();
      el.hidden = true;
    };
    const update = () => {
      if (timer !== countdown) return;
      if (el.matches(":hover, :focus-within")) timer.pause();
      else timer.play();
    };
    timer.onfinish = dismiss;
    el.querySelector(".toast-dismiss").onclick = dismiss;
    el.onmouseenter = el.onmouseleave = el.onfocusin = update;
    el.onfocusout = () => queueMicrotask(update);
    update();
  }

  function fmtDate(iso) {
    if (!iso) return "";
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return "";
    return date.toLocaleString(prefs.language, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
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
    $("#import-btn").disabled = false;
    renderEnvBanner();
    renderProfiles();
    renderSettings();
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
    if ($("#limit-filter").value) return renderProfiles();
    renderOverview(orderedProfiles());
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
          for (const item of liveWindows({windows})) {
            const prior = entry.windows?.find(old => old.windowDurationMins === item.windowDurationMins);
            const renewed = prior?.resetsAt && prior.resetsAt * 1000 <= Date.now() && item.resetsAt > prior.resetsAt;
            const low = item.usedPercent >= 90 && (!prior || prior.usedPercent < 90 || renewed);
            if (low || renewed) {
              const message = low ? (es ? "Queda un 10 % o menos" : (prefs.language === "zh-CN" ? "剩余 10% 或更少" : "10% or less remaining"))
                : (es ? "Límite renovado" : (prefs.language === "zh-CN" ? "额度已重置" : "Limit reset"));
              toast(`${prefs.privacy ? "Codex" : view.profile.name} · ${message}`, low ? "warn" : "ok");
            }
          }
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

  function availability(view) {
    const entry = currentUsage(view);
    if (!entry || entry.error || !entry.time || Date.now() - entry.time >= usageInterval) return "unknown";
    const windows = liveWindows(entry);
    if (!windows.length || windows.length !== entry.windows.length) return "unknown";
    const used = Math.max(...windows.map(item => item.usedPercent));
    if (!Number.isFinite(used)) return "unknown";
    return used >= 100 ? "empty" : used >= 90 ? "low" : "ready";
  }

  function groupNames() {
    return [...new Set(S.data.profiles.map(view => view.profile.group).filter(Boolean))]
      .sort((first, second) => first.localeCompare(second));
  }

  function inGroup(view) {
    const selected = $("#group-filter").value;
    return !selected || selected === "group:" + (view.profile.group || "");
  }

  function renderOverview(profiles) {
    const panel = $("#overview");
    if (panel.hidden) return;
    const group = profiles.filter(inGroup);
    const counts = {ready:0, low:0, empty:0, unknown:0};
    for (const view of group) counts[availability(view)]++;
    const totals = [["ready", "Available"], ["low", "10% or less"], ["empty", "Exhausted"], ["unknown", "No current data"]];
    const ranked = group.map(view => view.profile).sort((first, second) =>
      (second.activations || 0) - (first.activations || 0));
    const total = ranked.reduce((sum, profile) => sum + (profile.activations || 0), 0);
    panel.innerHTML = `<div class="totals">${totals.map(([key, label]) =>
      `<div><strong>${counts[key]}</strong><small>${t(label)}</small></div>`).join("")}</div>
      <p class="activity"><span>${es ? "Actividad por cuenta" : (prefs.language === "zh-CN" ? "账户活动" : "Account activity")}</span><b>${total}</b></p>
      ${ranked.slice(0, 3).filter(profile => profile.activations).map(profile =>
        `<div class="activity"><span>${esc(prefs.privacy && profile.name.includes("@") ? "••••" : profile.name)}</span><b>${profile.activations}</b></div>`).join("")}
      <small>${es ? "Grupo completo · Se usa el límite de Codex con menos saldo." : (prefs.language === "zh-CN" ? "整个分组 · 以剩余最低的 Codex 额度为准。" : "Entire group · Based on the lowest remaining Codex limit.")}</small>`;
  }

  function renderProfiles() {
    const list = $("#profile-list");
    const profiles = orderedProfiles();
    $("#profile-tools").hidden = !profiles.length;
    const filter = $("#group-filter");
    const previous = filter.value;
    const groups = groupNames();
    filter.replaceChildren(new Option(t("All groups"), ""), new Option(t("Ungrouped"), "group:"),
      ...groups.map(name => new Option(name, "group:" + name)));
    if (previous === "group:" || groups.some(name => previous === "group:" + name)) filter.value = previous;
    renderOverview(profiles);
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
    const limit = $("#limit-filter").value;
    const matches = profiles.filter(view => {
      const {profile, identity} = view;
      return inGroup(view) && (!limit || availability(view) === limit) &&
        [profile.name, profile.group, prefs.privacy ? null : identity?.email, profile.provider.name]
          .some(value => value?.toLowerCase().includes(query));
    });
    const expanded = new Set($$("details[open]", list).map(el => el.dataset.id));
    if (!matches.some(v => v.profile.id === S.selected)) S.selected = matches[0]?.profile.id;
    list.innerHTML = matches.map(v => profileCard(v, profiles.indexOf(v))).join("")
      || `<p class="empty">${t("No matching profiles")}</p>`;
    for (const details of $$("details", list)) details.open = expanded.has(details.dataset.id);
  }

  function profileCard(view, index) {
    const p = view.profile;
    const id = esc(p.id);
    const closing = S.closing === p.id;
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
        : `<span class="warn">${t("Not signed in")}</span>`;
    } else {
      const key = view.has_api_key
        ? `<span class="muted">${t("API key saved")}</span>`
        : `<span class="bad-text">${t("API key missing")}</span>`;
      sub = `${ident ? `<span>${email}</span> · ` : ""}${key}`;
    }
    const plan = ident && ident.plan ? `<span class="plan">${esc(ident.plan)}</span>` : "";
    const kindLabel = p.auth_mode === "chat_gpt_account"
      ? t("ChatGPT account")
      : (p.provider.kind === "official_open_ai_api" ? "OpenAI API" : (p.provider.name || "Custom API"));
    const last = p.last_launched_at ? fmtDate(p.last_launched_at) : "";
    const initials = p.name.trim().split(/\s+/).slice(0, 2)
      .map(word => Array.from(word)[0]).join("").toUpperCase();
    return `
      <article draggable="true" data-id="${id}" class="profile-card ${S.selected === p.id ? "selected" : ""}" style="--profile-color:${esc(p.color)}">
        <div class="card-head">
          <span class="avatar ${view.running ? "running" : ""}" aria-hidden="true">${esc(prefs.avatars[p.id] || initials)}</span>
          <div class="card-title">
            <div class="name-line"><h3 title="${esc(p.name)}">${favorite ? '<span class="star">★</span>' : ""}${esc(p.name)}</h3>${plan}</div>
            <div class="sub">${p.group ? esc(p.group) + " · " : ""}${sub}</div>
            ${warning ? `<div class="warn status">${warning}</div>` : ""}
          </div>
          ${index < 9 ? `<span class="shortcut">Ctrl ${index+1}</span>` : ""}
          ${view.running
            ? `<button class="btn switch" ${closing ? "disabled" : ""} data-action="launch" data-id="${id}" aria-label="${es ? "Cambiar a" : (prefs.language === "zh-CN" ? "切换至" : "Switch to")} ${esc(p.name)}">${t("Switch")}</button>
               <button class="icon-btn close-profile" data-action="close" data-id="${id}" ${closing ? 'disabled aria-busy="true"' : ""}
                 title="${t(closing ? "Closing…" : "Exit profile including background tasks")} · ${esc(p.name)}"
                 aria-label="${t(closing ? "Closing…" : "Close")} ${esc(p.name)}">${closing
                   ? '<svg aria-hidden="true" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7"><circle cx="8" cy="8" r="6" opacity=".18"/><circle cx="8" cy="8" r="6" stroke-dasharray="14 24" stroke-linecap="round"/></svg>'
                   : "×"}</button>`
            : `<button class="btn" data-action="launch" data-id="${id}" aria-label="${t("Open")} ${esc(p.name)}">${t("Open")}</button>`}
        </div>
        ${account && ident ? limitPanel(limits) : ""}
        <details data-id="${id}">
          <summary aria-label="${t("Details and actions")} · ${esc(p.name)}" title="${t("Details and actions")}">•••</summary>
          <div class="details-body">
            <div class="chips">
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
      [t("App detected"), ok ? t("Yes") : t("No")],
      ["Profiles", `${profiles.length} ${t("total")} · ${running} ${es ? "en uso" : (prefs.language === "zh-CN" ? "运行中" : "running")}`],
      [t("Signed-in profiles"), `${signed} ${es ? "de" : (prefs.language === "zh-CN" ? "共" : "of")} ${profiles.length}`],
      ["MXC sandbox", `${mxc} / ${profiles.length}`],
    ];
    $("#diag-list").innerHTML = rows
      .map(([k, v]) => `<li><span class="k">${esc(t(k))}</span><span class="v">${esc(v)}</span></li>`)
      .join("");
  }

  // ---------------------------------------------------------------- profile modal

  function renderSwatches() {
    $("#f-color").value = S.formColor;
    const palette = [...new Set([...COLORS, S.formColor])];
    $("#color-swatches").innerHTML = palette
      .map((color) => `<button type="button" class="swatch${color === S.formColor ? " selected" : ""}" style="background:${esc(color)}" data-color="${esc(color)}" title="${esc(color)}" aria-label="${t("Color")} ${esc(color)}"></button>`)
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
    $("#f-group").value = p?.group ?? $("#group-filter").value.slice(6);
    $("#group-options").replaceChildren(...groupNames().map(name => new Option(name, name)));
    S.avatar = p ? prefs.avatars[p.id] || "" : "";
    $("#f-avatar").value = avatarOptions.includes(S.avatar) ? "" : S.avatar;
    renderAvatars();
    S.formColor = p?.color || COLORS[0];
    S.authMode = p ? p.auth_mode : "chat_gpt_account";
    $("#f-provider-kind").value = p && p.auth_mode === "api_key" && p.provider.kind === "custom_responses"
      ? "custom_responses"
      : "official_open_ai_api";
    $("#f-provider-name").value = p ? (p.provider.name || "") : "";
    $("#f-base-url").value = p ? (p.provider.base_url || "") : "";
    $("#f-env-key").value = p ? (p.provider.env_key || "OPENAI_API_KEY") : "OPENAI_API_KEY";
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
    if (id === "import-modal") {
      if (S.busy) return;
      scanRequest++;
      candidates = [];
      $("#import-list").replaceChildren();
      $("#app").inert = false;
    }
    if (id === "sync-modal") {
      if (sync.phase === "copy") return;
      sync.queued = null;
      sync.request++;
      sync.search = null;
      sync.conflicts = [];
      $("#rules-list").replaceChildren();
      $("#global-results").replaceChildren();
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
      group: $("#f-group").value.trim(),
      auth_mode: S.authMode,
      provider_kind: kind,
      provider_name: api ? $("#f-provider-name").value.trim() : "",
      base_url: api
        ? (kind === "custom_responses" ? $("#f-base-url").value.trim() : "https://api.openai.com/v1")
        : "",
      env_key: api ? ($("#f-env-key").value.trim() || "OPENAI_API_KEY") : "OPENAI_API_KEY",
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
      $("#group-filter").value = "";
      $("#limit-filter").value = "";
      closeModal("profile-modal");
      applyState(next);
      toast(wasEditing ? t("Profile saved.") : es ? "Perfil creado." : (prefs.language === "zh-CN" ? `配置“${name}”已创建。` : `Profile "${name}" created.`));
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
    $("#delete-text").textContent = es ? `¿Eliminar el perfil «${view.profile.name.trim()}»?` : (prefs.language === "zh-CN" ? `删除“${view.profile.name.trim()}”？${view.running ? "此配置当前正在运行。" : ""}` : `Delete "${view.profile.name.trim()}"? ${view.running ? "This profile is currently running." : ""}`);
    $("#delete-files").checked = false;
    $("#delete-files").closest("label").hidden = Boolean(view.profile.imported);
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

  let scanRequest = 0;
  let candidates = [];

  function bindImport() {
    const folder = $("#import-folder");
    const list = $("#import-list");
    const status = $("#import-status");
    const submit = $("#import-selected");
    const scan = $("#scan-btn");
    const selected = () => $$("input:checked", list).map(box => candidates[box.value].key);
    const reset = () => {
      scanRequest++;
      candidates = [];
      list.replaceChildren();
      status.textContent = "";
      submit.disabled = true;
      submit.textContent = t("Import");
      scan.disabled = false;
    };
    const search = async () => {
      if (S.busy) return;
      reset();
      const request = scanRequest;
      scan.disabled = true;
      status.textContent = es ? "Buscando perfiles…" : (prefs.language === "zh-CN" ? "正在搜索配置…" : "Searching for profiles…");
      try {
        const items = await call("discover_profiles", {folder: folder.value.trim()});
        if (request !== scanRequest) return;
        candidates = items;
        status.textContent = items.length
          ? (es ? `Perfiles nuevos · ${items.length}` : (prefs.language === "zh-CN" ? `新配置 · ${items.length}` : `New profiles · ${items.length}`))
          : t("Nothing new to import");
        list.innerHTML = items.map((item, index) => {
          const source = item.source === "manager" ? "Codex Profile Manager"
            : item.source === "default" ? (es ? "Predeterminado" : (prefs.language === "zh-CN" ? "默认" : "Default")) : "Codex";
          const name = prefs.privacy && item.name.includes("@") ? "••••" : item.name;
          return `<label class="check"><input type="checkbox" value="${index}"><span>
            <b>${esc(name)}</b> · ${source}${item.api ? " · API" : ""}
            <small>${esc(prefs.privacy ? item.home.replace(/[^\\/]*@[^\\/]*/g, "••••") : item.home)}</small>
          </span></label>`;
        }).join("");
      } catch (error) {
        if (request === scanRequest) status.textContent = error === "invalid_folder"
          ? (es ? "Indica una ruta local completa que exista." : (prefs.language === "zh-CN" ? "请输入现有的本地绝对路径。" : "Enter an existing absolute local path."))
          : errText(error);
      } finally {
        if (request === scanRequest) scan.disabled = false;
      }
    };
    const open = () => {
      if (!S.data || S.busy) return;
      folder.value = "";
      $("#app").inert = true;
      $("#import-modal").hidden = false;
      folder.focus();
      search();
    };
    $("#import-btn").onclick = $("#import-btn-settings").onclick = open;
    scan.onclick = search;
    folder.oninput = reset;
    folder.onkeydown = event => { if (event.key === "Enter") search(); };
    list.onchange = () => {
      const count = selected().length;
      submit.disabled = count === 0;
      submit.textContent = count ? `${t("Import")} (${count})` : t("Import");
    };
    submit.onclick = async () => {
      const keys = selected();
      if (!keys.length || S.busy) return;
      S.busy = scan.disabled = submit.disabled = folder.disabled = list.inert = true;
      let next;
      try {
        next = await call("import_profiles", {folder: folder.value.trim(), selected: keys});
      } catch (error) {
        status.textContent = error === "selection_changed"
          ? (es ? "La selección cambió. Vuelve a buscar." : (prefs.language === "zh-CN" ? "选择已更改，请重新搜索。" : "Selection changed. Search again."))
          : errText(error);
      } finally {
        S.busy = scan.disabled = submit.disabled = folder.disabled = list.inert = false;
      }
      if (!next) return;
      closeModal("import-modal");
      $("#search").value = $("#group-filter").value = $("#limit-filter").value = "";
      S.view = "profiles";
      applyState(next);
      toast(es ? `Perfiles importados · ${keys.length}` : (prefs.language === "zh-CN" ? `已导入配置 · ${keys.length}` : `Imported profiles · ${keys.length}`));
    };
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
        } else if (!view.running) toast(es ? `Abriendo ${view.profile.name.trim()}…` : (prefs.language === "zh-CN" ? `正在打开 ${view.profile.name.trim()}…` : `Opening ${view.profile.name.trim()}…`), "info");
        scheduleStatusRefresh();
      });
    } else if (action === "close") {
      await act(button, async () => {
        S.closing = id;
        let closed, next;
        try {
          renderProfiles();
          closed = await call("close_profile", {id});
          next = await call("get_state");
        } finally {
          S.closing = null;
          if (next) applyState(next);
          else renderProfiles();
        }
        toast(closed ? (es ? "Perfil cerrado." : (prefs.language === "zh-CN" ? "配置已关闭。" : "Profile closed."))
          : (es ? "El perfil sigue activo. Guarda tu trabajo antes de usar ⋯ → Detener." : (prefs.language === "zh-CN" ? "配置仍在运行。使用 ⋯ → 停止之前请保存工作。" : "Profile still running. Save your work before using ⋯ → Stop.")), closed ? "ok" : "warn");
        scheduleStatusRefresh();
      });
    } else if (action === "stop") {
      await act(button, async () => {
        const next = await call("stop_profile", { id });
        applyState(next);
        toast(es ? "Perfil detenido." : (prefs.language === "zh-CN" ? `已停止 ${view.profile.name.trim()}。` : `Stopped ${view.profile.name.trim()}.`));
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

  function renderProgress() {
    const box = $("#sync-progress");
    const p = sync.activity;
    box.hidden = !p && !sync.queued && sync.phase !== "copy";
    if (box.hidden) return;
    const bar = box.querySelector("progress");
    bar.removeAttribute("value");
    let label = sync.queued ? (es ? "Primera copia en cola…" : (prefs.language === "zh-CN" ? "首次复制排队中…" : "First copy queued…"))
      : (es ? "Preparando…" : (prefs.language === "zh-CN" ? "准备中…" : "Preparing…"));
    if (p && S.data) {
      const stages = {
        prepare: es ? "Preparando copia" : (prefs.language === "zh-CN" ? "正在准备复制" : "Preparing copy"),
        threads: es ? "Conversaciones procesadas" : (prefs.language === "zh-CN" ? "已处理的对话" : "Conversations processed"),
        compare: es ? "Enlaces revisados" : (prefs.language === "zh-CN" ? "已检查的链接" : "Links checked"),
        scan: es ? "Conversaciones revisadas en ambos perfiles" : (prefs.language === "zh-CN" ? "已检查两个配置的对话" : "Conversations checked across both profiles"),
        finish: es ? "Finalizando copia" : (prefs.language === "zh-CN" ? "正在完成复制" : "Finishing copy")
      };
      label = profileName(p.source) + (p.shared ? " ⇄ " : " → ") + profileName(p.destination)
        + " · " + stages[p.stage];
      if (p.total) {
        bar.max = p.total;
        bar.value = p.done;
        label += " · " + p.done + " / " + p.total;
      }
    }
    box.querySelector("div").textContent = label;
  }

  async function trackSync() {
    clearTimeout(sync.timer);
    const token = sync.poll = Symbol();
    const activity = await call("sync_progress").catch(() => null);
    if (token !== sync.poll) return;
    sync.activity = activity;
    $("#sync-btn").classList.toggle("syncing", !!activity);
    renderProgress();
    if (activity && !$("#sync-modal").hidden) sync.timer = setTimeout(trackSync, 350);
  }

  async function syncActivity({payload}) {
    trackSync();
    if (!payload.rule || $("#sync-modal").hidden) return;
    if (payload.running) {
      if (sync.queued === payload.rule) $("#sync-message").textContent = "";
      return;
    }
    if (!$("#rules-list").hidden && !sync.running && !$("#rules-list .branch")) showRules();
    if (sync.queued !== payload.rule) return;
    const rules = await call("sync_rules").catch(() => []);
    if (sync.queued !== payload.rule) return;
    sync.queued = null;
    const result = rules.find(rule => rule.id === payload.rule)?.history[0]?.result;
    syncPhase("done", result?.Ok ? syncSummary(result.Ok) : syncError(result?.Err || "server"));
  }

  function syncPhase(phase, message) {
    sync.phase = phase;
    renderProgress();
    $("#sync-tools").hidden = phase !== "select";
    if (phase !== "select") sync.search = null;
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
    if (phase === "review" && Number($("#sync-mode").value) > 0)
      $("#sync-submit").textContent = es ? "Activar" : (prefs.language === "zh-CN" ? "启用" : "Enable");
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
        : (es ? "No se pudo leer el historial. " : (prefs.language === "zh-CN" ? "无法读取历史记录。" : "Could not read history. ")) + errText(err));
    }
  }

  function syncError(error) {
    const messages = {
      account: es ? "Comprueba las sesiones y las cuentas de ambos perfiles." : (prefs.language === "zh-CN" ? "请检查两个配置及登录账户。" : "Check both profiles and signed-in accounts."),
      busy: es ? "Copia en curso. Inténtalo en unos momentos." : (prefs.language === "zh-CN" ? "正在复制，请稍后再试。" : "Copy in progress. Try again shortly."),
      duplicate: es ? "Ya hay una regla entre estos perfiles para este proyecto. Revisa Reglas e historial." : (prefs.language === "zh-CN" ? "此项目已有同步规则，请检查规则和历史。" : "This project already has a rule between these profiles. Check Rules and history."),
      unread: es ? "Hay conversaciones en curso o sin leer. Vuelve a comparar en unos momentos." : (prefs.language === "zh-CN" ? "部分对话正在使用或无法读取，请稍后比较。" : "Some conversations are busy or unreadable. Compare again shortly."),
      scope: es ? "Se necesita un proyecto con las mismas carpetas en cada perfil. Copia el proyecto una vez si aún no existe." : (prefs.language === "zh-CN" ? "两个配置需要具有相同文件夹的项目。如缺少，请先复制项目。" : "Both profiles need a project with matching folders. Copy the project once if missing."),
      changed: es ? "El proyecto o los mensajes cambiaron. Vuelve a revisar." : (prefs.language === "zh-CN" ? "项目或消息已更改，请重新检查。" : "Project or messages changed. Review again.")
    };
    return messages[error] || errText(error);
  }

  const profileName = id => findView(id)?.profile.name || "—";

  function syncSummary(report) {
    const {copied, skipped, updated = 0, added = 0, ahead = 0, conflicts = 0,
      pending = 0, failed, incomplete} = report;
    return [
      report.sidebar_updated && (es ? "Barra lateral del destino actualizada." : (prefs.language === "zh-CN" ? "目标侧边栏已更新。" : "Destination sidebar updated.")),
      report.sidebar_pending && (es ? "No se pudo actualizar la barra lateral. Revisa si el chat ya pertenece a otro proyecto. Si hay ajustes antiguos, abre Codex para migrarlos. Cierra Codex por completo y repite la copia." : (prefs.language === "zh-CN" ? "无法更新侧边栏。请检查项目分配是否冲突。如存在旧设置，请打开 Codex 迁移。完全退出 Codex 后重试。" : "Could not update the sidebar. Check for a conflicting project assignment. If there are legacy settings, open Codex to migrate them. Quit Codex completely and retry the copy.")),
      es ? `Copias nuevas · ${copied}` : (prefs.language === "zh-CN" ? `新副本 · ${copied}` : `New copies · ${copied}`),
      es ? `Actualizadas · ${updated} (+${added} mensajes)` : (prefs.language === "zh-CN" ? `已更新 · ${updated}（+${added} 条消息）` : `Updated · ${updated} (+${added} messages)`),
      es ? `Sin cambios u omitidas · ${skipped}` : (prefs.language === "zh-CN" ? `未更改或已跳过 · ${skipped}` : `Unchanged or skipped · ${skipped}`),
      ahead && (es ? `Destino más avanzado · ${ahead}` : (prefs.language === "zh-CN" ? `目标版本较新 · ${ahead}` : `Destination ahead · ${ahead}`)),
      conflicts && (es ? `Conflictos · ${conflicts}. Se conserva la versión del destino. Revisa ambas ramas.`
        : (prefs.language === "zh-CN" ? `冲突 · ${conflicts}。已保留目标版本，请检查两个分支。` : `Conflicts · ${conflicts}. Destination preserved. Review both branches.`)),
      pending && (es ? `En curso · ${pending}. Vuelve a sincronizar al terminar.`
        : (prefs.language === "zh-CN" ? `进行中 · ${pending}。完成后请再次同步。` : `In progress · ${pending}. Sync again once finished.`)),
      failed && (es ? `Fallos de copia o verificación · ${failed}` : (prefs.language === "zh-CN" ? `复制或验证失败 · ${failed}` : `Copy or verification failures · ${failed}`)),
      incomplete && (es ? `Pendientes de título, proyecto o archivo · ${incomplete}`
        : (prefs.language === "zh-CN" ? `标题、项目或归档未完成 · ${incomplete}` : `Title, project or archiving incomplete · ${incomplete}`))
    ].filter(Boolean).join("\n");
  }

  async function showRules() {
    const list = $("#rules-list");
    try {
      const rules = await call("sync_rules");
      list.innerHTML = rules.map(rule => {
        const runs = rule.history.map(({time, result}) => {
          const report = result.Ok;
          const info = report ? syncSummary(report) : syncError(result.Err);
          return `<small>${esc(fmtDate(time))} · ${esc(info)}</small>`;
        });
        return `<article data-rule="${esc(rule.id)}"><b>${esc(profileName(rule.source))} ${rule.shared ? "⇄" : "→"} ${esc(profileName(rule.destination))}</b>
          <p>${esc(rule.projects.join(", "))} · ${rule.minutes} min</p>
          <button class="btn ghost" data-now>${es ? "Sincronizar ahora" : (prefs.language === "zh-CN" ? "立即同步" : "Sync now")}</button>
          ${rule.shared ? `<button class="btn ghost" data-compare data-left="${esc(rule.source)}" data-right="${esc(rule.destination)}">${es ? "Comparar conflictos" : (prefs.language === "zh-CN" ? "比较冲突" : "Compare conflicts")}</button>` : ""}
          <button class="btn ghost" data-remove="${esc(rule.id)}">${es ? "Detener y quitar regla" : (prefs.language === "zh-CN" ? "停止并删除规则" : "Stop and remove rule")}</button>
          ${runs.join("") || (es ? "Pendiente" : (prefs.language === "zh-CN" ? "等待中" : "Pending"))}</article>`;
      }).join("") || (es ? "Sin reglas activas" : (prefs.language === "zh-CN" ? "没有活动规则" : "No active rules"));
    } catch (error) { list.textContent = syncError(error); }
  }

  async function globalSearch() {
    const panel = $("#global-panel");
    panel.hidden = !panel.hidden;
    const token = sync.search = Symbol();
    if (panel.hidden) return;
    const input = $("#global-query");
    const results = $("#global-results");
    const rows = [];
    let failed = 0;
    input.value = "";
    input.focus();
    const render = loading => {
      const query = input.value.trim().toLowerCase();
      const matches = rows.filter(row => row.label.toLowerCase().includes(query)).slice(0, 60);
      results.innerHTML = matches.map(row => `<button class="btn ghost" data-source="${esc(row.source)}" data-id="${esc(row.id)}">
        ${esc(row.label)}<small>${esc(profileName(row.source))}</small></button>`).join("");
      if (loading) results.append(t("Loading Codex history…"));
      else if (!matches.length) results.append(t("No local projects or conversations found."));
      if (failed) results.append(es ? ` · Perfiles sin leer: ${failed}` : (prefs.language === "zh-CN" ? ` · 无法读取的配置：${failed}` : ` · Unread profiles: ${failed}`));
    };
    let loading = true;
    input.oninput = () => render(loading);
    render(true);
    for (const {profile} of orderedProfiles()) {
      try {
        const data = await call("sync_catalog", {source: profile.id});
        const names = new Map(data.projects.map(project => [project.id, project.name]));
        for (const thread of data.threads) rows.push({source: profile.id, id: thread.id,
          label: [names.get(thread.project), thread.title || t("Untitled")].filter(Boolean).join(" · ")});
      } catch { failed++; }
      if (token !== sync.search || panel.hidden) return;
      render(true);
    }
    loading = false;
    render(false);
  }

  function matchPeer(project, candidates) {
    const paths = item => JSON.stringify(item.roots.map(path =>
      path.replaceAll("/", "\\").replace(/\\+$/, "").toLowerCase()).sort());
    const matches = candidates.filter(candidate => paths(candidate) === paths(project));
    if (!project.roots.length || matches.length !== 1) throw "scope";
    return matches[0];
  }

  function showConflicts(id, left, right, conflicts) {
    const list = $("#rules-list");
    const renderBranch = (items, start, profile, index, side) => {
      const name = esc(profileName(profile));
      const messages = items.slice(start).map(([role, text]) =>
        `<p><b>${role === "user" ? (es ? "Tú" : (prefs.language === "zh-CN" ? "你" : "You")) : "Codex"}</b> · ${esc(text)}</p>`).join("");
      return `<b>${name}</b><div class="branch">${messages}</div>
        <button class="btn ghost" data-index="${index}" data-prefer="${side}">${es ? "Seguir con" : (prefs.language === "zh-CN" ? "使用" : "Follow")} ${name}</button>`;
    };
    list.innerHTML = `<button class="btn ghost" id="back-rules">${t("Back")}</button>` +
      (conflicts.length ? `<p>${es ? "Se muestran las diferencias. La rama elegida se copiará al otro perfil. La otra quedará allí sin sincronizar."
        : (prefs.language === "zh-CN" ? "以下显示差异。选定的分支将复制到另一个配置，另一分支保留在本地。" : "Showing differences. The chosen branch is copied to the other profile. The other branch stays local.")}</p>`
        : (es ? "Sin conflictos detectados." : (prefs.language === "zh-CN" ? "未发现冲突。" : "No conflicts detected."))) +
      conflicts.map(({title, first, second}, index) => {
        const start = first.findIndex(([role, text], position) =>
          role !== second[position]?.[0] || text !== second[position]?.[1]);
        return `<article data-rule="${esc(id)}"><h3>${esc(title || t("Untitled"))}</h3>
          ${renderBranch(first, start, left, index, "left")}
          ${renderBranch(second, start, right, index, "right")}</article>`;
      }).join("");
    list.scrollTop = 0;
    $("#back-rules").onclick = () => { sync.conflicts = []; showRules(); };
  }

  function bindRules() {
    $("#sync-mode").onchange = () => {
      $("#shared-option").hidden = Number($("#sync-mode").value) <= 0;
      $("#shared-sync").checked = false;
    };
    $("#rules-btn").onclick = () => {
      const list = $("#rules-list");
      list.hidden = !list.hidden;
      if (!list.hidden) showRules();
    };
    $("#rules-list").onclick = async event => {
      const button = event.target.closest("button");
      const id = button?.closest("[data-rule]")?.dataset.rule;
      if (!id || sync.running) return;
      const request = sync.request;
      sync.running = button.disabled = true;
      const label = button.textContent;
      button.textContent = es ? "Procesando…" : (prefs.language === "zh-CN" ? "处理中…" : "Working…");
      try {
        if (button.hasAttribute("data-compare")) {
          const conflicts = await call("sync_conflicts", {id});
          if (request !== sync.request) return;
          sync.conflicts = conflicts;
          showConflicts(id, button.dataset.left, button.dataset.right, conflicts);
          return;
        }
        if (button.dataset.remove) await call("sync_remove", {id});
        else {
          const choice = button.dataset.prefer ? {
            conflict: sync.conflicts[Number(button.dataset.index)],
            prefer_left: button.dataset.prefer === "left"
          } : null;
          await call("sync_now", {id, choice});
        }
        if (request === sync.request) await showRules();
      } catch (error) { toast(syncError(error), "error"); }
      finally {
        sync.running = button.disabled = false;
        button.textContent = label;
      }
    };
    $("#global-btn").onclick = globalSearch;
    $("#global-results").onclick = async event => {
      const button = event.target.closest("[data-source]");
      if (!button) return;
      $("#global-panel").hidden = true;
      $("#sync-mode").value = "0";
      $("#sync-mode").onchange();
      $("#sync-from").value = button.dataset.source;
      await loadCatalog();
      const row = $$("#sync-list [data-thread]").find(item => item.dataset.thread === button.dataset.id);
      if (!row || sync.phase !== "select") return;
      row.closest("details").open = true;
      row.click();
      row.focus();
    };
  }

  function bindSync() {
    bindRules();
    $("#sync-btn").onclick = () => {
      if (!S.data || S.busy) return;
      syncOptions($("#sync-from"), orderedProfiles(), S.selected);
      $("#sync-mode").value = "0";
      $("#sync-mode").onchange();
      $("#rules-list").hidden = $("#global-panel").hidden = true;
      $("#app").inert = true;
      $("#sync-modal").hidden = false;
      trackSync();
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
      const minutes = Number($("#sync-mode").value);
      const shared = minutes > 0 && $("#shared-sync").checked;
      const chosen = sync.catalog.projects.filter(project => projects.includes(project.id));
      if (sync.phase === "select") {
        let notice = "";
        sync.peers = [];
        if (minutes > 0) {
          if (!chosen.length || $$("#sync-list [data-thread]:checked").some(box =>
            !projects.includes($("[data-group]", box.closest("details")).dataset.group))) {
            return syncPhase("select", es ? "Selecciona solo proyectos completos." : (prefs.language === "zh-CN" ? "请仅选择完整项目。" : "Select full projects only."));
          }
          sync.accounts = [source, destination].map(id => {
            const identity = findView(id)?.identity;
            return {user: identity?.user_id, account: identity?.account_id};
          });
          if (sync.accounts.some(item => !item.user || !item.account)) return syncPhase("select", syncError("account"));
          notice = es ? `Cada ${minutes} min, incluso en la bandeja. Incluye los chats actuales y futuros de estos proyectos. Puedes detenerlo en Reglas e historial.`
            : (prefs.language === "zh-CN" ? `每 ${minutes} 分钟同步，包括在托盘运行时。包含项目当前和未来的对话。可在规则和历史中停止。` : `Every ${minutes} min, including in the tray. Includes current and future chats in these projects. Stop under Rules and history.`);
          if (shared) {
            const request = sync.request;
            syncPhase("copy", t("Loading Codex history…"));
            try {
              const other = await call("sync_catalog", {source: destination});
              if (request !== sync.request) return;
              sync.peers = chosen.map(project => matchPeer(project, other.projects));
              const incoming = other.threads.filter(item => sync.peers.some(peer => peer.id === item.project));
              notice += "\n\n" + (es ? "Ambos sentidos. También se compartirán desde " : (prefs.language === "zh-CN" ? "双向同步。同时共享来源：" : "Both ways. Also share from "))
                + profileName(destination) + " → " + profileName(source) + "\n"
                + sync.peers.map(peer => peer.name + " · " + peer.roots.join(", ")).join("\n")
                + "\n" + incoming.map(item => "• " + (item.title || t("Untitled"))).join("\n");
            } catch (error) { return syncPhase("select", syncError(error)); }
          }
        }
        const count = es ? `Proyectos completos · ${projects.length}\nConversaciones · ${threads.length}`
          : (prefs.language === "zh-CN" ? `完整项目 · ${projects.length}\n对话 · ${threads.length}` : `Full projects · ${projects.length}\nConversations · ${threads.length}`);
        const titles = sync.catalog.threads.filter(item => threads.includes(item.id))
          .map(item => "• " + (item.title || t("Untitled")));
        const names = sync.catalog.projects.filter(p => projects.includes(p.id)).map(p => p.name);
        syncPhase("review", [notice, count, [...names, ...titles].join("\n"),
          t("Only visible user and assistant text is copied. Messages may contain sensitive data. Project folders are shared. Files, attachments and login credentials are excluded."),
          shared ? (es ? "Se compartirá el historial más largo si coincide el inicio. Si las ramas difieren, tú eliges cuál seguir. Las copias anteriores más cortas pueden archivarse."
            : (prefs.language === "zh-CN" ? "如果开头一致，将使用较长的历史记录。如果分支不同，请选择要使用的版本。较短的副本可能被归档。" : "The longer history wins when the start matches. Choose which branch to follow if they diverge. Shorter copies may be archived."))
            : t("Updates create a verified thread and archive the shorter copy. If histories diverge, both stay active. Changes never flow back to the source.")].filter(Boolean).join("\n\n"));
        return;
      }
      if (sync.phase !== "review") return;
      if (minutes > 0) {
        syncPhase("copy", es ? "Guardando…" : (prefs.language === "zh-CN" ? "正在保存…" : "Saving…"));
        try {
          sync.queued = await call("sync_enable", {source, destination, minutes, accounts: sync.accounts, projects: chosen, peers: sync.peers});
          syncPhase("done", es ? "Regla activa. Puedes cerrar esta ventana." : (prefs.language === "zh-CN" ? "规则已启用，可以关闭此窗口。" : "Rule enabled. You can close this window."));
        } catch (error) { syncPhase("select", syncError(error)); }
        return;
      }
      syncPhase("copy", t("Copying…"));
      try {
        const r = await call("sync_copy", {source, destination, projects, threads});
        if (minutes === -1 && !r.failed && !r.incomplete && !r.conflicts && !r.pending && !r.sidebar_pending) {
          syncPhase("done", "");
          closeModal("sync-modal");
          await onProfileAction(null, {action:"launch", id:destination});
          return;
        }
        syncPhase("done", [
          es ? `Proyectos creados · ${r.created}` : (prefs.language === "zh-CN" ? `已创建项目 · ${r.created}` : `Projects created · ${r.created}`),
          syncSummary(r), "",
          es ? "Si no aparecen, sal por completo del perfil de destino desde la bandeja de Windows y vuelve a abrirlo. Cerrar la ventana con × puede dejarlo activo." : (prefs.language === "zh-CN" ? "如果未显示，请从 Windows 托盘完全退出目标配置后重新打开。点击 × 关闭窗口可能不会退出。" : "If missing, quit the destination from the Windows tray and reopen it. Closing the window with × can leave it running.")
        ].join("\n"));
      } catch (err) {
        syncPhase("done", (es ? "No se completó la copia. Revisa el destino. " : (prefs.language === "zh-CN" ? "复制未完成，请检查目标配置。" : "Copy incomplete. Check the destination. ")) + errText(err));
      }
    };
  }

  function bindEvents() {
    bindSync();
    $("#group-filter").onchange = $("#limit-filter").onchange = renderProfiles;
    $("#overview-btn").onclick = () => {
      const panel = $("#overview");
      panel.hidden = !panel.hidden;
      $("#overview-btn").setAttribute("aria-expanded", String(!panel.hidden));
      renderOverview(orderedProfiles());
    };
    $("#f-color").oninput = event => {
      S.formColor = event.target.value;
      renderSwatches();
    };
    $("#f-avatar").oninput = event => {
      const segments = new Intl.Segmenter().segment(event.target.value.trim());
      S.avatar = Array.from(segments, item => item.segment).slice(0, 2).join("");
      renderAvatars();
    };
    $("#avatars").addEventListener("click", event => {
      const btn = event.target.closest("[data-avatar]");
      if (!btn) return;
      S.avatar = avatarOptions[btn.dataset.avatar];
      $("#f-avatar").value = "";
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

    bindImport();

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
        toast(next.detection.app_path ? t("App path saved.") : "Path saved, but no valid app was found there.", next.detection.app_path ? "ok" : "warn");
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
      if (modal || S.busy || !S.data || S.view !== "profiles" || event.target.closest("select")) return;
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
    const hotkey = $("#hotkey");
    hotkey.replaceChildren(...Array.from("ABCDEFGHIJKLMNOPQRSTUVWXYZ", key =>
      new Option("Ctrl + Alt + " + key, "Ctrl+Alt+" + key)));
    hotkey.onchange = async () => {
      hotkey.disabled = true;
      try { await call("set_shortcut", {keys: hotkey.value}); }
      catch (error) {
        toast(error === "taken" ? (es ? "Atajo ocupado. Se mantiene el anterior." : (prefs.language === "zh-CN" ? "快捷键已被占用，保留原设置。" : "Shortcut in use. Previous shortcut kept."))
          : (es ? "No se pudo guardar el atajo." : (prefs.language === "zh-CN" ? "无法保存快捷键。" : "Could not save shortcut.")), "error");
      } finally { await shortcutStatus(); }
    };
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
      if (win && S.data && !(await win.isVisible().catch(() => true))) return;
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
    await shortcutStatus();
  }

  async function shortcutStatus() {
    const [registered, message, keys = "Ctrl+Alt+G"] = await call("desktop_status");
    $("#hotkey").value = keys;
    $("#hotkey").disabled = false;
    $("#shortcut-status").textContent = registered
      ? (es ? "Abre MultiGPT desde cualquier aplicación." : (prefs.language === "zh-CN" ? "从任何应用打开 MultiGPT。" : "Open MultiGPT from any app."))
      : (es ? "Atajo no disponible. Elige otra letra o usa la bandeja." : (prefs.language === "zh-CN" ? "快捷键不可用，请选择其他字母或使用托盘。" : "Shortcut unavailable. Choose another letter or use the tray."));
    if (message) toast(message, "error");
  }

  function init() {
    if (sessionStorage.getItem("returnSettings")) {
      sessionStorage.removeItem("returnSettings");
      S.view = "settings";
    }
    preferences();
    window.__TAURI__.event.listen("sync-activity", syncActivity).then(trackSync);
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
