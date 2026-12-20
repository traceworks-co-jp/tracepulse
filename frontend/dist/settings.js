"use strict";
var TracePulseSettings = (() => {
  var __defProp = Object.defineProperty;
  var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var __getOwnPropNames = Object.getOwnPropertyNames;
  var __hasOwnProp = Object.prototype.hasOwnProperty;
  var __export = (target, all) => {
    for (var name in all)
      __defProp(target, name, { get: all[name], enumerable: true });
  };
  var __copyProps = (to, from, except, desc) => {
    if (from && typeof from === "object" || typeof from === "function") {
      for (let key of __getOwnPropNames(from))
        if (!__hasOwnProp.call(to, key) && key !== except)
          __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
    }
    return to;
  };
  var __toCommonJS = (mod) => __copyProps(__defProp({}, "__esModule", { value: true }), mod);

  // frontend/src/pages/settings.ts
  var settings_exports = {};
  __export(settings_exports, {
    populateForm: () => populateForm,
    resetDefaults: () => resetDefaults,
    saveSettings: () => saveSettings,
    updateBar: () => updateBar
  });

  // frontend/src/shared/escape.ts
  function esc(value) {
    return String(value === null || value === void 0 ? "" : value).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/\x22/g, "&quot;").replace(/\x27/g, "&#39;");
  }

  // frontend/src/shared/secret-visibility.ts
  var eye = `<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true" focusable="false"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12Z"/><circle cx="12" cy="12" r="3"/><path class="secret-eye-slash" d="m3 3 18 18"/></svg>`;
  function addSecretVisibility(input) {
    if (input.parentElement?.classList.contains("secret-input")) return;
    if (!document.getElementById("secret-visibility-style")) {
      const style = document.createElement("style");
      style.id = "secret-visibility-style";
      style.textContent = `
            .secret-input{position:relative;display:block;min-width:0}
            .secret-input input{padding-right:44px!important}
            .secret-input .secret-toggle{position:absolute;right:2px;top:2px;bottom:2px;width:40px;padding:0;display:flex;align-items:center;justify-content:center;border:0;border-radius:4px;background:transparent;color:inherit;cursor:pointer}
            .secret-toggle:focus-visible{outline:2px solid #3b82f6;outline-offset:-2px}
            .secret-toggle:hover{background:rgb(127 127 127 / .15)}
            .secret-toggle .secret-eye-slash{display:none}
            .secret-toggle[aria-pressed=true] .secret-eye-slash{display:block}
        `;
      document.head.append(style);
    }
    const wrapper = document.createElement("span");
    wrapper.className = "secret-input";
    const button = document.createElement("button");
    button.type = "button";
    button.className = "secret-toggle";
    button.setAttribute("aria-controls", input.id);
    button.innerHTML = eye;
    const update = () => {
      const visible = input.type === "text";
      const key = visible ? "hide_community" : "show_community";
      const fallback = visible ? "Hide community" : "Show community";
      const label = window.t?.(key) || fallback;
      button.setAttribute("aria-label", label);
      button.setAttribute("aria-pressed", String(visible));
      button.title = label;
    };
    button.addEventListener("click", () => {
      input.type = input.type === "password" ? "text" : "password";
      update();
    });
    input.before(wrapper);
    wrapper.append(input, button);
    update();
  }
  window.addEventListener("tracepulse-language-change", () => {
    document.querySelectorAll(".secret-toggle").forEach((button) => {
      const key = button.getAttribute("aria-pressed") === "true" ? "hide_community" : "show_community";
      const label = window.t?.(key);
      if (label) {
        button.setAttribute("aria-label", label);
        button.title = label;
      }
    });
  });

  // frontend/src/shared/onboarding.ts
  var storageKey = "tracepulse-onboarding-v1";
  var copy = {
    en: {
      guide: "Setup Guide",
      welcome: "Welcome to TracePulse",
      intro: "Start monitoring your network by discovering and registering SNMP devices.",
      discovery: "Discover and register devices",
      cidr: "IP range (IPv4 CIDR)",
      community: "SNMP v2c community",
      scan: "Discover",
      scanning: "Discovering devices...",
      next: "Next",
      back: "Back",
      skip: "Skip",
      finish: "Finish",
      register: "Register selected devices",
      empty: "No SNMP devices found. Check the range, community and connectivity, then try again.",
      selected: "Select devices to monitor",
      alerts: "Alerts (optional)",
      alertInfo: "TracePulse records alerts locally and displays them on the dashboard. Configure Slack, Teams, Syslog, Webhook, or SMTP delivery in Settings.",
      settings: "Alert settings",
      rangeError: "Enter one valid IPv4 CIDR range at /24 or narrower.",
      failure: "The operation failed. Please retry.",
      timeout: "Discovery timed out. Check connectivity and retry.",
      progress: "Discovery progress",
      step: "Step",
      continue: "Continue without registration",
      privacy: "The community is used for this discovery and registered devices only."
    },
    ja: {
      guide: "\u30BB\u30C3\u30C8\u30A2\u30C3\u30D7\u30AC\u30A4\u30C9",
      welcome: "TracePulse\u3078\u3088\u3046\u3053\u305D",
      intro: "\u30CD\u30C3\u30C8\u30EF\u30FC\u30AF\u5185\u306ESNMP\u6A5F\u5668\u3092\u63A2\u7D22\u30FB\u767B\u9332\u3057\u3066\u3001\u76E3\u8996\u3092\u59CB\u3081\u307E\u3057\u3087\u3046\u3002",
      discovery: "\u6A5F\u5668\u306E\u63A2\u7D22\u30FB\u767B\u9332",
      cidr: "IP\u7BC4\u56F2\uFF08IPv4 CIDR\uFF09",
      community: "SNMP v2c\u30B3\u30DF\u30E5\u30CB\u30C6\u30A3",
      scan: "\u63A2\u7D22\u3059\u308B",
      scanning: "\u6A5F\u5668\u3092\u63A2\u7D22\u4E2D...",
      next: "\u6B21\u3078",
      back: "\u623B\u308B",
      skip: "\u30B9\u30AD\u30C3\u30D7",
      finish: "\u5B8C\u4E86",
      register: "\u9078\u629E\u3057\u305F\u6A5F\u5668\u3092\u767B\u9332",
      empty: "SNMP\u6A5F\u5668\u304C\u898B\u3064\u304B\u308A\u307E\u305B\u3093\u3067\u3057\u305F\u3002IP\u7BC4\u56F2\u30FB\u30B3\u30DF\u30E5\u30CB\u30C6\u30A3\u30FB\u63A5\u7D9A\u3092\u78BA\u8A8D\u3057\u3066\u518D\u63A2\u7D22\u3057\u3066\u304F\u3060\u3055\u3044\u3002",
      selected: "\u76E3\u8996\u3059\u308B\u6A5F\u5668\u3092\u9078\u629E",
      alerts: "\u30A2\u30E9\u30FC\u30C8\u8A2D\u5B9A\uFF08\u4EFB\u610F\uFF09",
      alertInfo: "TracePulse\u306F\u30A2\u30E9\u30FC\u30C8\u3092\u30ED\u30FC\u30AB\u30EB\u306B\u8A18\u9332\u3057\u3001\u30C0\u30C3\u30B7\u30E5\u30DC\u30FC\u30C9\u306B\u8868\u793A\u3057\u307E\u3059\u3002Slack\u3001Teams\u3001Syslog\u3001Webhook\u3001SMTP\u3078\u306E\u901A\u77E5\u9001\u4FE1\u306F\u8A2D\u5B9A\u753B\u9762\u304B\u3089\u8A2D\u5B9A\u3067\u304D\u307E\u3059\u3002",
      settings: "\u30A2\u30E9\u30FC\u30C8\u8A2D\u5B9A\u3078",
      rangeError: "/24\u4EE5\u4E0A\u306E\u30D7\u30EC\u30D5\u30A3\u30C3\u30AF\u30B9\u3067\u3001\u6709\u52B9\u306AIPv4 CIDR\u30921\u3064\u5165\u529B\u3057\u3066\u304F\u3060\u3055\u3044\u3002",
      failure: "\u51E6\u7406\u306B\u5931\u6557\u3057\u307E\u3057\u305F\u3002\u518D\u8A66\u884C\u3057\u3066\u304F\u3060\u3055\u3044\u3002",
      timeout: "\u63A2\u7D22\u304C\u30BF\u30A4\u30E0\u30A2\u30A6\u30C8\u3057\u307E\u3057\u305F\u3002\u63A5\u7D9A\u3092\u78BA\u8A8D\u3057\u3066\u518D\u8A66\u884C\u3057\u3066\u304F\u3060\u3055\u3044\u3002",
      progress: "\u63A2\u7D22\u306E\u9032\u6357",
      step: "\u30B9\u30C6\u30C3\u30D7",
      continue: "\u767B\u9332\u305B\u305A\u306B\u6B21\u3078",
      privacy: "\u30B3\u30DF\u30E5\u30CB\u30C6\u30A3\u306F\u4ECA\u56DE\u306E\u63A2\u7D22\u3068\u767B\u9332\u3059\u308B\u6A5F\u5668\u306B\u306E\u307F\u4F7F\u7528\u3057\u307E\u3059\u3002"
    }
  };
  function initializeOnboarding(auto = false) {
    const text = (key) => copy[document.documentElement.lang === "ja" ? "ja" : "en"][key];
    const style = document.createElement("style");
    style.textContent = `
        .setup-dialog{box-sizing:border-box;inset:0;margin:auto;width:min(600px,calc(100% - 24px));max-height:calc(100dvh - 24px);padding:24px;border:1px solid var(--border,#475569);border-radius:8px;background:var(--panel-bg,#1e293b);color:var(--text,#e2e8f0);overflow:auto}
        .setup-dialog::backdrop{background:rgb(0 0 0 / .6)}
        .setup-dialog h2{font-size:1.25rem;margin:12px 0}.setup-dialog p{line-height:1.6;overflow-wrap:anywhere}
        .setup-dialog form{display:grid;gap:12px}.setup-dialog label{display:grid;gap:6px}
        .setup-dialog input:not([type=checkbox]),.setup-dialog select{box-sizing:border-box;width:100%;min-width:0;padding:10px;border-radius:4px;border:1px solid var(--border,#64748b);background:var(--input-bg,#0f172a);color:inherit}
        .setup-actions{display:flex;gap:8px;flex-wrap:wrap;justify-content:flex-end;margin-top:20px}
        .setup-dialog button,.setup-launch{padding:8px 14px;cursor:pointer;border-radius:4px;border:1px solid var(--border,#64748b);background:var(--input-bg,#0f172a);color:inherit;white-space:normal}
        .setup-dialog button:disabled{opacity:.5;cursor:default}.setup-dialog .setup-primary{background:#0369a1;color:white;border-color:#0369a1}
        .setup-dialog .setup-results{display:grid;gap:8px;max-height:220px;overflow:auto;padding:8px 0}
        .setup-dialog .setup-device{display:flex;align-items:center;gap:10px;overflow-wrap:anywhere}.setup-dialog progress{width:100%}
        .setup-dialog [role=alert]{color:#f87171}.setup-step{font-size:.85rem}.setup-launch{margin-bottom:16px}
        :root[data-theme=light] .setup-dialog{background:#fff;color:#1e293b}:root[data-theme=light] .setup-dialog input,:root[data-theme=light] .setup-dialog select,:root[data-theme=light] .setup-dialog button:not(.setup-primary),:root[data-theme=light] .setup-launch{background:#f1f5f9;color:#1e293b}
        @media(max-width:480px){.setup-dialog{padding:16px}.setup-actions button{flex:1 1 auto}}
    `;
    document.head.append(style);
    const dialog = document.createElement("dialog");
    dialog.className = "setup-dialog";
    dialog.id = "setup-guide";
    dialog.setAttribute("aria-labelledby", "setup-title");
    document.body.append(dialog);
    let step = 0;
    let choosingLanguage = false;
    let languageChoiceEnabled = false;
    let busy = false;
    let devices = [];
    let registered = false;
    let controller = new AbortController();
    let timer;
    let deadline;
    let previousFocus = null;
    let dismissed = false;
    try {
      dismissed = localStorage.getItem(storageKey) === "done";
    } catch {
    }
    const stop = () => {
      controller.abort();
      window.clearTimeout(timer);
      window.clearTimeout(deadline);
      controller = new AbortController();
      busy = false;
    };
    const remember = () => {
      dismissed = true;
      if (auto) launch.hidden = true;
      try {
        localStorage.setItem(storageKey, "done");
      } catch {
      }
    };
    const close = () => {
      stop();
      remember();
      dialog.close();
      dialog.replaceChildren();
      devices = [];
      if (previousFocus?.hidden) {
        const heading = document.querySelector("main h1");
        heading?.setAttribute("tabindex", "-1");
        heading?.focus();
      } else previousFocus?.focus();
      window.refreshDashboard?.();
    };
    const status = (message, error = false) => {
      const node = dialog.querySelector("#setup-status");
      if (node) {
        node.textContent = message;
        node.setAttribute("role", error ? "alert" : "status");
      }
    };
    const setBusy = (value) => {
      busy = value;
      dialog.querySelectorAll("button:not([data-action=skip])").forEach((button) => {
        button.disabled = value;
      });
      dialog.querySelectorAll("input").forEach((input) => {
        input.disabled = value;
      });
    };
    const request = async (url, signal, body) => {
      const response = await fetch(url, {
        signal,
        ...body ? { method: "POST", headers: { "Content-Type": body instanceof URLSearchParams ? "application/x-www-form-urlencoded" : "application/json", ...window.tracepulseRequestHeaders?.() }, body: body instanceof URLSearchParams ? body.toString() : JSON.stringify(body) } : {}
      });
      const data = await response.json();
      if (!response.ok || data.error) throw new Error(data.error || `HTTP ${response.status}`);
      return data;
    };
    const render = () => {
      if (choosingLanguage) {
        dialog.innerHTML = `<h2 id="setup-title" tabindex="-1">Choose Language</h2><form id="setup-language-form"><label for="setup-language">Language</label><select id="setup-language" required><option value="" disabled selected>Select a language</option><option value="ja">Japanese</option><option value="en">English</option></select><div class="setup-actions"><button type="submit" class="setup-primary">Continue</button></div></form>`;
        dialog.querySelector("#setup-language")?.focus();
        dialog.querySelector("form")?.addEventListener("submit", (event) => {
          event.preventDefault();
          const language = dialog.querySelector("#setup-language").value;
          if (language !== "ja" && language !== "en") return;
          choosingLanguage = false;
          window.setLanguage?.(language);
          window.refreshDashboard?.();
          render();
        });
        return;
      }
      const titles = ["welcome", "discovery", "alerts"];
      dialog.innerHTML = `<div class="setup-step">${text("step")} ${step + 1} / 3</div><h2 id="setup-title" tabindex="-1">${text(titles[step])}</h2>` + (step === 0 ? `<p>${text("intro")}</p>` : step === 1 ? `<form id="setup-form"><label>${text("cidr")}<input id="setup-cidr" required placeholder="192.168.1.0/24" autocomplete="off"></label><label>${text("community")}<input id="setup-community" type="password" required value="public" autocomplete="off"></label><p>${text("privacy")}</p><button class="setup-primary" type="submit">${text("scan")}</button></form><progress id="setup-progress" hidden aria-label="${text("progress")}"></progress><div id="setup-results" class="setup-results"></div><button type="button" data-action="register" hidden>${text("register")}</button><p id="setup-status" role="status" aria-live="polite"></p>` : `<p>${text("alertInfo")}</p><a href="/settings" id="setup-settings">${text("settings")}</a>`) + `<div class="setup-actions"><button type="button" data-action="skip">${text("skip")}</button>${step > 0 || step === 0 && languageChoiceEnabled ? `<button type="button" data-action="${step === 0 ? "language-back" : "back"}">${text("back")}</button>` : ""}<button type="button" class="setup-primary" data-action="next">${text(step === 2 ? "finish" : step === 1 && !registered ? "continue" : "next")}</button></div>`;
      dialog.querySelector("#setup-title")?.focus();
      const communityInput = dialog.querySelector("#setup-community");
      if (communityInput) addSecretVisibility(communityInput);
      dialog.querySelector("#setup-settings")?.addEventListener("click", close);
      dialog.querySelector("form")?.addEventListener("submit", (event) => {
        event.preventDefault();
        void scan();
      });
    };
    const scan = async () => {
      if (busy) return;
      const cidr = dialog.querySelector("#setup-cidr").value.trim();
      const community = dialog.querySelector("#setup-community").value;
      const match = cidr.match(/^(\d{1,3}(?:\.\d{1,3}){3})\/(\d{1,2})$/);
      if (!match || match[1].split(".").some((part) => Number(part) > 255) || Number(match[2]) < 24 || Number(match[2]) > 32) {
        status(text("rangeError"), true);
        return;
      }
      stop();
      devices = [];
      registered = false;
      dialog.querySelector("#setup-results").replaceChildren();
      dialog.querySelector("[data-action=register]").hidden = true;
      const signal = controller.signal;
      setBusy(true);
      status(text("scanning"));
      const progress = dialog.querySelector("#setup-progress");
      progress.hidden = false;
      progress.removeAttribute("value");
      const fail = (error) => {
        if (signal.aborted) return;
        stop();
        setBusy(false);
        progress.hidden = true;
        status(error instanceof Error ? error.message : text("failure"), true);
      };
      deadline = window.setTimeout(() => fail(new Error(text("timeout"))), 3e5);
      try {
        const prefix = Number(match[2]);
        const hosts = prefix >= 31 ? 2 ** (32 - prefix) : 2 ** (32 - prefix) - 2;
        const job = await request("/api/discovery/scan", signal, new URLSearchParams({ cidr, community, max_hosts: String(hosts) }));
        if (signal.aborted) return;
        if (!job.job_id) throw new Error(text("failure"));
        const poll = async () => {
          try {
            const result = await request(`/api/discovery/scan/${encodeURIComponent(job.job_id)}`, signal);
            if (signal.aborted) return;
            progress.max = result.total || hosts;
            progress.value = result.scanned || 0;
            status(`${text("scanning")} ${result.scanned || 0} / ${result.total || hosts}`);
            if (result.status === "error") throw new Error(text("failure"));
            if (result.status !== "done") {
              timer = window.setTimeout(() => void poll(), 1500);
              return;
            }
            const existing = await request("/api/devices", signal);
            if (signal.aborted) return;
            window.clearTimeout(deadline);
            const known = new Set(existing.map((device) => device.ip));
            devices = (result.devices || []).filter((device) => !known.has(device.ip)).map((device) => ({ ...device, community }));
            setBusy(false);
            progress.hidden = true;
            status(devices.length ? text("selected") : text("empty"));
            dialog.querySelector("#setup-results").innerHTML = devices.map((device, index) => `<label class="setup-device"><input type="checkbox" value="${index}" checked><span>${esc(device.ip)} ${esc(device.name || "")}</span></label>`).join("");
            dialog.querySelector("[data-action=register]").hidden = devices.length === 0;
          } catch (error) {
            fail(error);
          }
        };
        await poll();
      } catch (error) {
        fail(error);
      }
    };
    const register = async () => {
      if (busy) return;
      const selected = Array.from(dialog.querySelectorAll("#setup-results input:checked")).map((input) => devices[Number(input.value)]);
      if (!selected.length) {
        status(text("selected"), true);
        return;
      }
      const signal = controller.signal;
      setBusy(true);
      try {
        const result = await request("/api/discovery/register", signal, selected);
        if (signal.aborted) return;
        const accepted = /* @__PURE__ */ new Set([...result.registered, ...result.skipped]);
        dialog.querySelectorAll("#setup-results input").forEach((input) => {
          if (accepted.has(devices[Number(input.value)].ip)) input.closest("label")?.remove();
        });
        registered = result.registered.length > 0 || result.skipped.length > 0;
        window.refreshDashboard?.();
        if (registered && result.errors.length === 0) {
          stop();
          devices = [];
          step = 2;
          render();
          return;
        }
        status(result.errors.length ? result.errors.join("\n") : text("failure"), true);
        dialog.querySelector("[data-action=next]").textContent = text(registered ? "next" : "continue");
        dialog.querySelector("[data-action=register]").hidden = dialog.querySelectorAll("#setup-results input").length === 0;
      } catch (error) {
        if (!signal.aborted) status(error instanceof Error ? error.message : text("failure"), true);
      } finally {
        if (!signal.aborted) setBusy(false);
      }
    };
    dialog.addEventListener("click", (event) => {
      const action = event.target.closest("[data-action]")?.dataset.action;
      if (action === "skip") close();
      else if (action === "language-back" && languageChoiceEnabled) {
        choosingLanguage = true;
        render();
      } else if (!busy && action === "register") void register();
      else if (!busy && (action === "back" || action === "next")) {
        if (action === "next" && step === 2) {
          close();
          return;
        }
        stop();
        devices = [];
        step += action === "back" ? -1 : 1;
        render();
      }
    });
    dialog.addEventListener("cancel", (event) => {
      event.preventDefault();
      close();
    });
    const open = (selectLanguage = false) => {
      if (dialog.open) return;
      previousFocus = document.activeElement;
      stop();
      step = 0;
      registered = false;
      languageChoiceEnabled = selectLanguage;
      choosingLanguage = selectLanguage;
      dialog.showModal();
      render();
    };
    const launch = document.createElement("button");
    launch.className = "setup-launch";
    launch.type = "button";
    launch.textContent = text("guide");
    launch.hidden = auto && dismissed;
    launch.addEventListener("click", () => open());
    document.querySelector("main h1")?.after(launch);
    window.addEventListener("tracepulse-language-change", () => {
      launch.textContent = text("guide");
      if (dialog.open && step !== 1) render();
    });
    if (auto) {
      if (!dismissed) void request("/api/devices", controller.signal).then((existing) => {
        if (existing.length === 0) open(true);
      }).catch(() => {
      });
    }
  }

  // frontend/src/shared/refresh-feedback.ts
  var css = `
.refresh-feedback-icon { display: inline-flex; flex: none; align-items: center; justify-content: center; }
.refresh-feedback:not([data-refresh-icon-only]) .refresh-feedback-icon { margin-inline-end: .4em; }
.refresh-feedback-icon svg { width: 1em; height: 1em; display: none; }
.refresh-feedback[data-refresh-state="idle"] [data-refresh-icon="refresh"],
.refresh-feedback[data-refresh-state="loading"] [data-refresh-icon="refresh"],
.refresh-feedback[data-refresh-state="success"] [data-refresh-icon="success"],
.refresh-feedback[data-refresh-state="error"] [data-refresh-icon="error"] { display: block; }
.refresh-feedback[data-refresh-state="loading"] [data-refresh-icon="refresh"],
.refresh-feedback.is-refreshing [data-refresh-icon="refresh"] { animation: refresh-feedback-spin .8s linear infinite; }
.refresh-feedback[data-refresh-state="success"] { color: #6ee7b7 !important; border-color: #34d399 !important; }
.refresh-feedback[data-refresh-state="error"] { color: #fca5a5 !important; border-color: #ef4444 !important; }
html[data-theme="light"] .refresh-feedback[data-refresh-state="success"] { color: #047857 !important; }
html[data-theme="light"] .refresh-feedback[data-refresh-state="error"] { color: #b91c1c !important; }
.refresh-feedback-live { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
@keyframes refresh-feedback-spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .refresh-feedback [data-refresh-icon="refresh"] { animation: none !important; } }
`;
  function createRefreshFeedback(button, onChange, iconOnly = false, announcements) {
    if (!document.getElementById("refresh-feedback-styles")) {
      const style = document.createElement("style");
      style.id = "refresh-feedback-styles";
      style.textContent = css;
      document.head.append(style);
    }
    button.querySelector(":scope > i, :scope > svg")?.remove();
    button.classList.add("refresh-feedback");
    if (iconOnly) button.dataset.refreshIconOnly = "";
    const icons = document.createElement("span");
    icons.className = "refresh-feedback-icon";
    icons.setAttribute("aria-hidden", "true");
    for (const [name, path] of [
      ["refresh", "M20 7v5h-5M4 17v-5h5M5.5 9a7 7 0 0 1 11.6-2L20 12M4 12l2.9 5a7 7 0 0 0 11.6-2"],
      ["success", "M5 12l4 4L19 6"],
      ["error", "M12 3 2 21h20L12 3zm0 6v5m0 3v1"]
    ]) {
      const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
      svg.setAttribute("viewBox", "0 0 24 24");
      svg.setAttribute("fill", "none");
      svg.setAttribute("stroke", "currentColor");
      svg.setAttribute("stroke-width", "2");
      svg.dataset.refreshIcon = name;
      const line = document.createElementNS("http://www.w3.org/2000/svg", "path");
      line.setAttribute("d", path);
      svg.append(line);
      icons.append(svg);
    }
    button.prepend(icons);
    const live = document.createElement("span");
    live.className = "refresh-feedback-live";
    live.setAttribute("aria-live", "polite");
    button.after(live);
    let state = "idle", timer;
    function translate() {
      const ja = localStorage.getItem("tracepulse-lang") === "ja";
      live.textContent = state !== "idle" && announcements?.[state] ? announcements[state]() : state === "loading" ? ja ? "\u66F4\u65B0\u4E2D" : "Refreshing" : state === "success" ? ja ? "\u66F4\u65B0\u5B8C\u4E86" : "Updated" : state === "error" ? ja ? "\u66F4\u65B0\u306B\u5931\u6557\u3057\u307E\u3057\u305F" : "Refresh failed" : "";
    }
    function setState(next) {
      state = next;
      button.dataset.refreshState = next;
      button.setAttribute("aria-busy", String(next === "loading"));
      translate();
      onChange();
    }
    button.dataset.refreshState = state;
    return {
      get pending() {
        return state === "loading";
      },
      translate,
      async run(action) {
        if (state === "loading") return;
        window.clearTimeout(timer);
        const started = performance.now();
        setState("loading");
        let success = false;
        try {
          success = await action();
        } finally {
          const remaining = Math.max(0, 400 - (performance.now() - started));
          if (remaining) await new Promise((resolve) => window.setTimeout(resolve, remaining));
          setState(success ? "success" : "error");
          if (success) timer = window.setTimeout(() => setState("idle"), 1500);
        }
      }
    };
  }

  // frontend/src/shared/format.ts
  function tracePulseTimeZone() {
    try {
      return localStorage.getItem("tracepulse-timezone") === "jst" ? "Asia/Tokyo" : "UTC";
    } catch {
      return "UTC";
    }
  }
  function formatTracePulseClock(value) {
    const parts = new Intl.DateTimeFormat("en-US", {
      timeZone: tracePulseTimeZone(),
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false
    }).formatToParts(value);
    const map = {};
    parts.forEach((part) => {
      if (part.type !== "literal") map[part.type] = part.value;
    });
    return `${map.hour}:${map.minute}:${map.second}`;
  }

  // frontend/src/pages/settings.ts
  var metrics = ["cpu", "memory", "bandwidth", "error_rate"];
  var validatedMetrics = /* @__PURE__ */ new Set();
  var toastTimer;
  var savePending = false;
  var lastRefreshed = /* @__PURE__ */ new Date();
  var savedSnapshot = "";
  function element(id) {
    return document.getElementById(id);
  }
  function t(key) {
    return typeof window.t === "function" ? window.t(key) : key;
  }
  function formSnapshot() {
    const ids = ["interval", "timezone", "spike", "warn_t", "crit_t", "days", ...metrics.flatMap((metric) => [`${metric}_warning`, `${metric}_critical`])];
    return JSON.stringify(ids.map((id) => element(id).value));
  }
  function renderLastRefreshed() {
    const label = document.getElementById("settings-last-refreshed");
    if (label) label.textContent = `${t("settings_refreshed")}: ${formatTracePulseClock(lastRefreshed)}`;
  }
  var refreshButton = document.getElementById("settings-refresh");
  var saveButton = document.getElementById("settings-save");
  function syncButtons() {
    if (refreshButton) refreshButton.disabled = savePending || !!refreshFeedback?.pending;
    if (saveButton) saveButton.disabled = savePending || !!refreshFeedback?.pending;
  }
  var refreshFeedback = refreshButton ? createRefreshFeedback(refreshButton, syncButtons) : null;
  function settingsFromResponse(value) {
    if (!value || typeof value !== "object") throw new Error("Invalid settings response");
    const data = value;
    const number = (input) => {
      if (typeof input !== "number" || !Number.isFinite(input)) throw new Error("Invalid settings response");
      return input;
    };
    if (typeof data.display?.timezone !== "string" || !data.alert) throw new Error("Invalid settings response");
    const thresholds = {};
    for (const metric of metrics) {
      const values = data.alert[metric];
      if (!values || typeof values !== "object") throw new Error("Invalid settings response");
      const pair = values;
      thresholds[metric] = { warning: number(pair.warning), critical: number(pair.critical) };
    }
    return {
      interval: number(data.polling?.interval_seconds),
      community: "",
      timezone: data.display.timezone,
      error_rate: number(data.alert.error_rate_threshold),
      spike: number(data.alert.spike_threshold),
      warn: number(data.alert.health_warning_threshold),
      crit: number(data.alert.health_critical_threshold),
      days: number(data.retention?.history_days),
      thresholds
    };
  }
  async function reloadSettings() {
    const before = formSnapshot();
    try {
      const response = await fetch("/api/settings", { cache: "no-store" });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const values = settingsFromResponse(await response.json());
      if (formSnapshot() !== before) {
        showToast(false, t("settings_refresh_changed"));
        return false;
      }
      populateForm(values);
      savedSnapshot = formSnapshot();
      lastRefreshed = /* @__PURE__ */ new Date();
      renderLastRefreshed();
      return true;
    } catch (error) {
      console.warn("Monitoring settings refresh failed", error);
      showToast(false, `${t("settings_refresh_failed")} ${String(error)}`);
      return false;
    }
  }
  function fieldError(input, message) {
    const id = `${input.id}-error`;
    let error = document.getElementById(id);
    if (!error) {
      error = document.createElement("p");
      error.id = id;
      error.className = "settings-field-error";
      error.setAttribute("aria-live", "polite");
      input.after(error);
      const descriptions = new Set((input.getAttribute("aria-describedby") || "").split(" ").filter(Boolean));
      descriptions.add(id);
      input.setAttribute("aria-describedby", [...descriptions].join(" "));
    }
    error.textContent = message;
    error.hidden = !message;
    input.setAttribute("aria-invalid", String(Boolean(message)));
  }
  function validateMetric(metric) {
    validatedMetrics.add(metric);
    const warning = element(`${metric}_warning`);
    const critical = element(`${metric}_critical`);
    let warningError = !warning.value.trim() || !Number.isFinite(warning.valueAsNumber) || !warning.checkValidity() ? t("metric_threshold_range") : "";
    let criticalError = !critical.value.trim() || !Number.isFinite(critical.valueAsNumber) || !critical.checkValidity() ? t("metric_threshold_range") : "";
    if (!warningError && !criticalError && warning.valueAsNumber >= critical.valueAsNumber) {
      warningError = t("metric_warning_order");
      criticalError = t("metric_critical_order");
    }
    fieldError(warning, warningError);
    fieldError(critical, criticalError);
    return !warningError && !criticalError;
  }
  function populateForm(values) {
    validatedMetrics.clear();
    element("interval").value = String(values.interval);
    element("timezone").value = values.timezone || "utc";
    try {
      localStorage.setItem("tracepulse-timezone", element("timezone").value);
    } catch {
    }
    for (const metric of metrics) {
      const thresholds = values.thresholds?.[metric] || (metric === "error_rate" ? { warning: 5, critical: 10 } : { warning: 80, critical: 90 });
      element(`${metric}_warning`).value = String(thresholds.warning);
      element(`${metric}_critical`).value = String(thresholds.critical);
      fieldError(element(`${metric}_warning`), "");
      fieldError(element(`${metric}_critical`), "");
    }
    element("spike").value = String(values.spike);
    element("warn_t").value = String(values.warn);
    element("crit_t").value = String(values.crit);
    element("days").value = String(values.days);
    updateBar();
  }
  function updateBar() {
    const warning = element("warn_t").valueAsNumber;
    const critical = element("crit_t").valueAsNumber;
    const valid = Number.isInteger(warning) && Number.isInteger(critical) && warning > critical && warning <= 100 && critical >= 0;
    element("bar-label").hidden = !valid;
    if (!valid) return;
    const bar = element("tbar");
    bar.style.setProperty("--warn", `${warning}%`);
    bar.style.setProperty("--crit", `${critical}%`);
    const ranges = { warning, critical, upper: warning - 1 };
    for (const status of ["healthy", "warning", "critical"]) {
      element(`legend-${status}`).textContent = window.tf?.(`score_legend_${status}`, ranges) || t(`score_legend_${status}`);
    }
  }
  function showToast(ok, message) {
    window.clearTimeout(toastTimer);
    const success = element("toast-ok");
    const failure = element("toast-err");
    success.style.display = "none";
    failure.style.display = "none";
    if (ok) {
      success.style.display = "inline-block";
      toastTimer = window.setTimeout(() => {
        success.style.display = "none";
      }, 3e3);
    } else {
      failure.textContent = message || t("settings_save_failed");
      failure.style.display = "inline-block";
      toastTimer = window.setTimeout(() => {
        failure.style.display = "none";
      }, 5e3);
    }
  }
  function saveSettings() {
    if (savePending || refreshFeedback?.pending) return;
    const timezone = element("timezone").value;
    const thresholds = {};
    let firstInvalid;
    for (const metric of metrics) {
      const warningInput = element(`${metric}_warning`);
      const criticalInput = element(`${metric}_critical`);
      const warning = warningInput.valueAsNumber;
      const critical = criticalInput.valueAsNumber;
      if (!validateMetric(metric) && !firstInvalid) {
        firstInvalid = warningInput.getAttribute("aria-invalid") === "true" ? warningInput : criticalInput;
      }
      thresholds[metric] = { warning, critical };
    }
    if (firstInvalid) {
      showToast(false, t("metric_threshold_invalid"));
      firstInvalid.scrollIntoView({ block: "center" });
      firstInvalid.focus({ preventScroll: true });
      return;
    }
    const payload = {
      interval_seconds: parseInt(element("interval").value, 10),
      timezone,
      ...thresholds,
      spike_threshold: parseInt(element("spike").value, 10),
      health_warning_threshold: parseInt(element("warn_t").value, 10),
      health_critical_threshold: parseInt(element("crit_t").value, 10),
      history_days: parseInt(element("days").value, 10)
    };
    const submitted = formSnapshot();
    savePending = true;
    syncButtons();
    const tasks = [];
    window.dispatchEvent(new CustomEvent("tracepulse-settings-saving", { detail: { tasks } }));
    Promise.all(tasks).then(() => fetch("/api/settings", { method: "POST", headers: { "Content-Type": "application/json", ...window.tracepulseRequestHeaders?.() }, body: JSON.stringify(payload) })).then((response) => response.json()).then((data) => {
      if (data.ok) {
        savedSnapshot = submitted;
        try {
          localStorage.setItem("tracepulse-timezone", timezone);
        } catch {
        }
        showToast(true);
      } else showToast(false, data.error);
    }).catch((error) => showToast(false, String(error))).finally(() => {
      savePending = false;
      syncButtons();
    });
  }
  function resetDefaults() {
    populateForm({ interval: 30, community: "public", timezone: "utc", error_rate: 0.05, spike: 10, warn: 80, crit: 60, days: 7 });
    window.dispatchEvent(new Event("tracepulse-settings-reset"));
  }
  window.populateForm = populateForm;
  window.resetDefaults = resetDefaults;
  window.saveSettings = saveSettings;
  window.updateBar = updateBar;
  populateForm(window.INIT);
  savedSnapshot = formSnapshot();
  renderLastRefreshed();
  refreshButton?.addEventListener("click", () => {
    if (formSnapshot() !== savedSnapshot && !window.confirm(t("settings_refresh_confirm"))) return;
    void refreshFeedback?.run(reloadSettings);
  });
  for (const metric of metrics) {
    for (const level of ["warning", "critical"]) {
      const input = element(`${metric}_${level}`);
      input.addEventListener("blur", () => validateMetric(metric));
      input.addEventListener("input", () => {
        if (validatedMetrics.has(metric)) validateMetric(metric);
      });
    }
  }
  window.addEventListener("tracepulse-language-change", () => {
    updateBar();
    validatedMetrics.forEach((metric) => validateMetric(metric));
    renderLastRefreshed();
    refreshFeedback?.translate();
  });
  document.addEventListener("DOMContentLoaded", () => initializeOnboarding());
  function initializeSettingsTabs() {
    const main = document.querySelector("main");
    const header = main?.querySelector(".settings-page-heading");
    if (!main || !header) return;
    const utility = header.querySelector(".settings-page-utilities");
    if (utility && !utility.querySelector("#settings-setup-guide")) {
      const setup = document.createElement("a");
      setup.id = "settings-setup-guide";
      setup.className = "btn";
      setup.href = "/setup";
      setup.dataset.i18n = "setup_guide";
      setup.textContent = t("setup_guide");
      utility.append(setup);
    }
    const tabData = [
      { id: "monitoring", key: "settings_tab_monitoring", fallback: "Monitoring & Thresholds" },
      { id: "notifications", key: "settings_tab_notifications", fallback: "Alerts & Notifications" },
      { id: "predictive", key: "settings_tab_predictive", fallback: "Predictive & SFP" },
      { id: "security", key: "settings_tab_security", fallback: "Air-Gap & Security" },
      { id: "system", key: "settings_tab_system", fallback: "System & License" }
    ];
    const tabbar = document.createElement("nav");
    tabbar.className = "settings-tabbar";
    tabbar.setAttribute("aria-label", t("settings_tabs"));
    const panels = /* @__PURE__ */ new Map();
    for (const tab of tabData) {
      const panel = document.createElement("div");
      panel.className = "settings-tab-panel";
      panel.dataset.settingsTab = tab.id;
      panel.hidden = true;
      panels.set(tab.id, panel);
    }
    const classify = (node) => {
      const id = node.id || "";
      const cls = node.className || "";
      const i18n = node.querySelector("[data-i18n]")?.dataset.i18n || node.dataset.i18n || "";
      const heading = node.querySelector("h2")?.textContent || "";
      if (cls.includes("predictive-monitoring-settings") || id.includes("predictive")) return "predictive";
      if (cls.includes("security-workspace") || id === "airgap-settings" || cls.includes("airgap") || i18n.includes("airgap") || heading.includes("Air-Gap") || heading.includes("\u9589\u57DF\u7DB2")) return "security";
      if (id.includes("license") || id.includes("support") || id.includes("offline") || i18n.includes("license") || heading.includes("License") || heading.includes("\u30E9\u30A4\u30BB\u30F3\u30B9") || heading.includes("Diagnostic")) return "system";
      if (cls.includes("destination") || id === "core-maintenance" || i18n.includes("notify") || heading.includes("Alerting") || heading.includes("\u30A2\u30E9\u30FC\u30C8\u901A\u77E5")) return "notifications";
      return "monitoring";
    };
    const directSections = Array.from(main.children).filter((node) => node !== header && node instanceof HTMLElement && (node.classList.contains("settings-section") || node.classList.contains("detail-section") || node.classList.contains("actions") || node.classList.contains("settings-toasts") || node.classList.contains("security-workspace") || node.classList.contains("license-settings-card") || node.id.includes("license") || node.id.includes("support")));
    for (const node of directSections) {
      const tab = classify(node);
      panels.get(tab)?.append(node);
    }
    for (const node of Array.from(main.querySelectorAll(
      "#support-bundle,.license-settings-card,#offline-license-settings,#license-card,section[id*='license'],section[id*='support']"
    ))) {
      panels.get("system")?.append(node);
    }
    const tabButtons = /* @__PURE__ */ new Map();
    for (const tab of tabData) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "settings-tab";
      button.dataset.settingsTabButton = tab.id;
      button.textContent = t(tab.key);
      if (!button.textContent || button.textContent === tab.key) button.textContent = tab.fallback;
      const dot = document.createElement("span");
      dot.className = "settings-tab-dirty";
      dot.setAttribute("aria-hidden", "true");
      dot.hidden = true;
      button.append(dot);
      button.onclick = () => selectTab(tab.id, true);
      tabbar.append(button);
      tabButtons.set(tab.id, button);
    }
    header.after(tabbar);
    for (const tab of tabData) {
      const panel = panels.get(tab.id);
      if (panel.children.length) {
        main.append(panel);
      } else {
        tabButtons.get(tab.id)?.remove();
      }
    }
    const panelForHash = () => {
      const hash = location.hash.toLowerCase();
      const query = new URLSearchParams(location.search).get("tab");
      const value2 = query || hash.replace(/^#/, "");
      if (value2.includes("notification") || value2.includes("maintenance")) return "notifications";
      if (value2.includes("predict") || value2.includes("sfp")) return "predictive";
      if (value2.includes("airgap") || value2.includes("security")) return "security";
      if (value2.includes("license") || value2.includes("support") || value2.includes("system")) return "system";
      return "monitoring";
    };
    function selectTab(tab, updateHistory) {
      for (const [id, panel] of panels) panel.hidden = id !== tab;
      for (const [id, button] of tabButtons) {
        button.classList.toggle("is-active", id === tab);
        button.setAttribute("aria-selected", String(id === tab));
      }
      if (updateHistory) history.replaceState(null, "", `${location.pathname}${location.search}#${tab}`);
    }
    selectTab(panelForHash(), false);
    if (location.hash) window.setTimeout(() => {
      const target = document.querySelector(location.hash);
      target?.scrollIntoView({ block: "start" });
    }, 100);
    window.addEventListener("tracepulse-language-change", () => {
      for (const tab of tabData) {
        const button = tabButtons.get(tab.id);
        if (button) button.childNodes[0].textContent = t(tab.key);
      }
      syncTabDirty();
    });
    const sticky = document.createElement("div");
    sticky.id = "settings-sticky-save";
    sticky.className = "settings-sticky-save";
    sticky.hidden = true;
    sticky.innerHTML = `<span class="settings-sticky-message"></span><div class="settings-sticky-actions"><button type="button" class="btn settings-reset" data-i18n="settings_reset_changes">Reset changes</button><button type="button" class="btn btn-primary" data-i18n="settings_save_changes">Save settings</button></div>`;
    main.append(sticky);
    const baseline = /* @__PURE__ */ new Map();
    const controls = () => Array.from(main.querySelectorAll("input,select,textarea")).map((control) => control);
    const value = (control) => control.type === "checkbox" || control.type === "radio" ? `${control.checked}` : control.value;
    const captureBaseline = () => {
      baseline.clear();
      for (const control of controls()) {
        const key = control.id || control.name || `${control.tagName}-${control.type}`;
        baseline.set(key, value(control));
      }
      syncTabDirty();
    };
    const isDirty = (panel) => controls().some((control) => panel.contains(control) && baseline.get(control.id || control.name || `${control.tagName}-${control.type}`) !== value(control));
    function syncTabDirty() {
      let dirtyAny = false;
      for (const tab of tabData) {
        const panel = panels.get(tab.id);
        const dirty = isDirty(panel);
        dirtyAny || (dirtyAny = dirty);
        const dot = tabButtons.get(tab.id)?.querySelector(".settings-tab-dirty");
        if (dot) dot.hidden = !dirty;
      }
      sticky.hidden = !dirtyAny;
      if (!dirtyAny) sticky.querySelector(".settings-sticky-message").textContent = "";
      else sticky.querySelector(".settings-sticky-message").textContent = t("settings_unsaved");
    }
    document.addEventListener("input", syncTabDirty, true);
    document.addEventListener("change", syncTabDirty, true);
    window.setTimeout(captureBaseline, 900);
    const reset = sticky.querySelector(".settings-reset");
    reset?.addEventListener("click", () => {
      for (const control of controls()) {
        const key = control.id || control.name || `${control.tagName}-${control.type}`;
        const old = baseline.get(key);
        if (old === void 0) continue;
        if (control.type === "checkbox" || control.type === "radio") control.checked = old === "true";
        else control.value = old;
        control.dispatchEvent(new Event("input", { bubbles: true }));
      }
      syncTabDirty();
    });
    const save = sticky.querySelector(".settings-sticky-actions .btn-primary");
    save?.addEventListener("click", async () => {
      save.disabled = true;
      saveSettings();
      if (typeof window.saveNotifications === "function") await window.saveNotifications();
      window.setTimeout(captureBaseline, 500);
      save.disabled = false;
    });
    window.addEventListener("tracepulse-settings-saved", captureBaseline);
    window.addEventListener("tracepulse-settings-reset", captureBaseline);
    const banner = document.createElement("div");
    banner.id = "settings-maintenance-banner";
    banner.className = "settings-maintenance-banner";
    banner.hidden = true;
    tabbar.before(banner);
    const maintenanceLoad = async () => {
      try {
        const response = await fetch("/api/maintenance", { cache: "no-store" });
        if (!response.ok) return;
        const status = await response.json();
        if (!status.global?.enabled) {
          banner.hidden = true;
          return;
        }
        banner.hidden = false;
        banner.innerHTML = "";
        const text = document.createElement("span");
        text.textContent = t("settings_maintenance_active");
        const unmute = document.createElement("button");
        unmute.type = "button";
        unmute.className = "settings-banner-action";
        unmute.textContent = t("maintenance_unmute");
        unmute.onclick = async () => {
          await fetch("/api/maintenance", { method: "POST", headers: { "Content-Type": "application/json", ...window.tracepulseRequestHeaders?.() }, body: JSON.stringify({ enabled: false }) });
          banner.hidden = true;
        };
        const open = document.createElement("a");
        open.href = "/settings#notifications";
        open.className = "settings-banner-action";
        open.textContent = t("settings_open");
        banner.append(text, unmute, open);
      } catch (error) {
        console.warn("Maintenance status could not be loaded", error);
      }
    };
    void maintenanceLoad();
    const cards = main.querySelectorAll(".destination-card");
    cards.forEach((card) => {
      const enabled = card.querySelector("input[type=checkbox]");
      if (!enabled) return;
      const title = card.querySelector("h3");
      const enableLabel = enabled.closest("label");
      const header2 = document.createElement("div");
      header2.className = "destination-card-header";
      if (title) header2.append(title);
      const badge = document.createElement("span");
      badge.className = "destination-state";
      header2.append(badge);
      card.insertBefore(header2, card.firstChild);
      if (enableLabel) {
        enableLabel.classList.add("destination-enable-row");
      }
      const notifyText = (key) => {
        const translated = t(key);
        if (translated && translated !== key) return translated;
        let language = "en";
        try {
          language = document.documentElement.lang || localStorage.getItem("tracepulse-lang") || "en";
        } catch {
          language = document.documentElement.lang || "en";
        }
        if (key === "notify_enabled") return language.startsWith("ja") ? "\u6709\u52B9" : "Enabled";
        return language.startsWith("ja") ? "\u7121\u52B9" : "Disabled";
      };
      const sync = () => {
        card.classList.toggle("is-enabled", enabled.checked);
        badge.textContent = notifyText(enabled.checked ? "notify_enabled" : "notify_disabled");
        badge.classList.toggle("is-enabled", enabled.checked);
      };
      enabled.addEventListener("change", sync);
      window.addEventListener("tracepulse-language-change", sync);
      sync();
      window.setTimeout(sync, 100);
      window.setTimeout(sync, 600);
    });
    const observer = new MutationObserver(() => {
      let movedSystemCard = false;
      for (const node of Array.from(main.querySelectorAll("#airgap-settings"))) {
        if (!panels.get("security")?.contains(node)) panels.get("security")?.append(node);
      }
      for (const node of Array.from(main.querySelectorAll(
        "#support-bundle,.license-settings-card,#offline-license-settings,section[id*='license'],section[id*='support']"
      ))) {
        if (!panels.get("system")?.contains(node)) panels.get("system")?.append(node);
        movedSystemCard = true;
      }
      if (movedSystemCard) {
        const systemButton = tabButtons.get("system");
        if (systemButton && !systemButton.isConnected) tabbar.append(systemButton);
      }
    });
    observer.observe(main, { childList: true, subtree: true });
  }
  initializeSettingsTabs();
  window.setTimeout(() => {
    const role = document.body.dataset.role || "admin";
    window.initAirgapSettings?.(role !== "viewer");
  }, 300);
  return __toCommonJS(settings_exports);
})();
