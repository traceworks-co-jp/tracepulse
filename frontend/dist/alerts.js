"use strict";
(() => {
  // frontend/src/shared/escape.ts
  function esc(value) {
    return String(value === null || value === void 0 ? "" : value).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/\x22/g, "&quot;").replace(/\x27/g, "&#39;");
  }

  // frontend/src/shared/format.ts
  function parseTracePulseTime(iso) {
    if (typeof iso !== "string" || iso.length === 0) return /* @__PURE__ */ new Date(NaN);
    if (/Z$|[+-]\d\d:\d\d$/.test(iso)) return new Date(iso);
    return /* @__PURE__ */ new Date(`${iso.replace(" ", "T")}Z`);
  }
  function tracePulseTimeZone() {
    try {
      return localStorage.getItem("tracepulse-timezone") === "jst" ? "Asia/Tokyo" : "UTC";
    } catch {
      return "UTC";
    }
  }
  function formatTracePulseTime(value) {
    const parts = new Intl.DateTimeFormat("en-US", {
      timeZone: tracePulseTimeZone(),
      month: "numeric",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false
    }).formatToParts(value);
    const map = {};
    parts.forEach((part) => {
      if (part.type !== "literal") map[part.type] = part.value;
    });
    return `${map.month}/${map.day} ${map.hour}:${map.minute}:${map.second}`;
  }
  function fmtTime(iso) {
    if (!iso) return "-";
    const date = parseTracePulseTime(iso);
    return Number.isNaN(date.getTime()) ? String(iso) : formatTracePulseTime(date);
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

  // frontend/src/pages/alerts.ts
  var root = document.getElementById("alerts-page");
  if (root) {
    let csvCell = function(value) {
      const safeValue = value !== "-" && /^[\s]*[=+\-@]/.test(value) ? `'${value}` : value;
      return `"${safeValue.replace(/"/g, '""')}"`;
    };
    csvCell2 = csvCell;
    let filters = { q: "", severity: "", status: "all", days: "" };
    let limit = 20;
    let offset = 0;
    let result;
    let emptyState;
    let loading = false;
    let busy = false;
    let error = "";
    let message = "";
    let requestSequence = 0;
    let lastRefreshed = null, focusSearchAfterLoad = false;
    const refreshBar = document.createElement("div"), refreshed = document.createElement("span"), refresh = document.createElement("button"), refreshLabel = document.createElement("span");
    refreshBar.className = "alerts-refresh-bar";
    refreshed.className = "alerts-last-refreshed";
    refresh.id = "alerts-refresh";
    refresh.type = "button";
    refresh.className = "btn btn-secondary";
    refresh.append(refreshLabel);
    refreshBar.append(refreshed, refresh);
    const title = root.parentElement?.querySelector(":scope > h1");
    if (title) {
      const header = document.createElement("header");
      header.className = "alerts-page-header";
      title.before(header);
      header.append(title, refreshBar);
    } else root.before(refreshBar);
    const feedback = createRefreshFeedback(refresh, () => {
      refresh.disabled = loading || busy || feedback.pending;
    });
    const t = (key) => typeof window.t === "function" ? window.t(key) : key;
    const tx = (key) => esc(t(key));
    const typeKeys = {
      DEVICE_OFFLINE: "alerts_type_device_offline",
      PORT_LINK_DOWN: "alerts_type_port_link_down",
      LINK_DOWN: "alerts_type_port_link_down",
      CPU_HIGH: "alerts_type_cpu_high",
      MEMORY_HIGH: "alerts_type_memory_high",
      BANDWIDTH_HIGH: "alerts_type_bandwidth_high",
      ERROR_RATE_HIGH: "alerts_type_error_rate_high",
      SPIKE: "alerts_type_spike",
      INTERFACE_ERROR_SPIKE: "alerts_type_spike",
      ERROR_RATE: "alerts_type_error_rate",
      HEALTH_DEGRADED: "alerts_type_health_degraded",
      MAINTENANCE_RESUMED_SYSTEM_METRICS: "alerts_type_maintenance_metrics",
      MAINTENANCE_RESUMED_AVAILABILITY: "alerts_type_maintenance_availability"
    };
    const typeLabel = (value) => {
      const code = value.toUpperCase();
      const resolved = code.startsWith("RESOLVED_");
      const key = typeKeys[resolved ? code.slice("RESOLVED_".length) : code];
      if (!key) return value;
      const label = t(key);
      return resolved ? t("alerts_type_resolved").replace("{type}", label) : label;
    };
    const hasFilters = () => !!(filters.q || filters.severity || filters.days || filters.status !== "all");
    const filterParams = (pageOffset = offset, pageLimit = limit) => {
      const params = new URLSearchParams({
        limit: String(pageLimit),
        offset: String(pageOffset),
        status: filters.status
      });
      if (filters.q) params.set("q", filters.q);
      if (filters.severity) params.set("severity", filters.severity);
      if (filters.days) params.set("days", filters.days);
      return params;
    };
    const request = async (url, init) => {
      const headers = new Headers(init?.headers);
      headers.set("Accept", "application/json");
      if (init?.body !== void 0) headers.set("Content-Type", "application/json");
      Object.entries(window.tracepulseRequestHeaders?.() || {}).forEach(([name, value]) => headers.set(name, value));
      const response = await fetch(url, { ...init, headers });
      const body = await response.json();
      if (!response.ok || body.error) throw new Error(body.error || `HTTP ${response.status}`);
      return body;
    };
    const fetchPage = (pageOffset = offset, pageLimit = limit) => request(`/api/alerts?${filterParams(pageOffset, pageLimit)}`);
    const classifyEmpty = async (page) => {
      if (page.total > 0) return void 0;
      if (!hasFilters()) return "empty";
      const all = await request("/api/alerts?limit=1&offset=0&status=all");
      return all.total > 0 ? "filtered" : "empty";
    };
    const renderRows = () => {
      const items = result?.items || [];
      if (loading && !result) return `<tr><td class="empty" colspan="8">${tx("alerts_loading")}</td></tr>`;
      if (!result) return "";
      if (items.length === 0) return `<tr><td class="empty alerts-empty" colspan="8">
            ${tx(emptyState === "filtered" ? "alerts_no_results" : "alerts_empty")}
            ${hasFilters() ? `<button class="btn btn-secondary" id="alerts-clear-filters" type="button">${tx("alerts_clear_filters")}</button>` : ""}
        </td></tr>`;
      return items.map((item) => {
        const severity = ["critical", "warning", "info"].includes(item.severity) ? item.severity : "unknown";
        const severityLabel = severity === "unknown" ? item.severity : t(`alerts_severity_${severity}`);
        const status = item.acknowledged_at ? `<span class="alert-acknowledged">${tx("alerts_acknowledged")}</span>` : document.body.dataset.role === "viewer" ? `<span class="alert-pending">${tx("alerts_status_unacknowledged")}</span>` : `<span class="alert-pending">${tx("alerts_status_unacknowledged")}</span> <button class="btn btn-secondary alerts-ack-button" type="button" data-alert-ack="${item.id}" ${busy || loading ? "disabled" : ""}><span class="alerts-ack-icon" aria-hidden="true">\u2713</span>${tx("alerts_acknowledge")}</button>`;
        const acknowledgedAt = item.acknowledged_at ? `<time class="alerts-acknowledged-time" datetime="${esc(item.acknowledged_at)}">${esc(fmtTime(item.acknowledged_at))}</time>` : "-";
        return `<tr class="${item.acknowledged_at ? "alert-acknowledged-row" : "alert-unacknowledged"}">
                <td class="alerts-time-cell"><time datetime="${esc(item.created_at)}">${esc(fmtTime(item.created_at))}</time></td>
                <td class="alerts-device-cell" title="${esc(item.device_name)}"><a href="/device/${esc(encodeURIComponent(item.device_ip))}">${esc(item.device_name)}</a></td>
                <td class="alerts-ip-cell">${esc(item.device_ip)}</td>
                <td class="alerts-type-cell"><span>${esc(typeLabel(item.alert_type))}</span></td>
                <td><span class="alert-severity sev-${severity}">${esc(severityLabel)}</span></td>
                <td class="alerts-details-cell" title="${esc(item.details)}">${esc(item.details)}</td>
                <td class="alerts-status-cell">${status}</td>
                <td class="alerts-acknowledged-at-cell">${acknowledgedAt}</td>
            </tr>`;
      }).join("");
    };
    const render = () => {
      if (!root) return;
      const ja = localStorage.getItem("tracepulse-lang") === "ja";
      refreshLabel.textContent = ja ? "\u66F4\u65B0" : "Refresh";
      refresh.title = ja ? "\u6700\u65B0\u306E\u53CE\u96C6\u30C7\u30FC\u30BF\u3092\u518D\u8AAD\u307F\u8FBC\u307F" : "Reload latest collected data";
      refresh.disabled = loading || busy || feedback.pending;
      refreshed.textContent = lastRefreshed ? `${ja ? "\u6700\u7D42\u53D6\u5F97" : "Updated"}: ${lastRefreshed.toLocaleTimeString(ja ? "ja-JP" : "en-GB", { hour: "2-digit", minute: "2-digit", second: "2-digit" })}` : "";
      feedback.translate();
      const total = result?.total || 0;
      const unacknowledged = result?.unacknowledged_count || 0;
      const first = total === 0 ? 0 : offset + 1;
      const last = Math.min(offset + limit, total);
      const showing = t("alerts_showing").replace("{start}", String(first)).replace("{end}", String(last)).replace("{total}", String(total));
      root.innerHTML = `
            <div class="alerts-overview">
                <div class="alerts-stats">
                    <div class="alerts-stat"><span>${tx("alerts_total")}</span><strong id="alerts-total">${total}</strong></div>
                    <div class="alerts-stat"><span>${tx("alerts_unacknowledged_count")}</span><strong id="alerts-unacknowledged">${unacknowledged}</strong></div>
                </div>
                <div class="alerts-toolbar">
                    <button class="btn btn-secondary" id="alerts-ack-all" type="button" ${busy || loading || unacknowledged === 0 || filters.status === "acknowledged" ? "disabled" : ""}>${tx("alerts_acknowledge_all")}</button>
                    <button class="btn btn-secondary" id="alerts-export" type="button" ${busy || loading ? "disabled" : ""}>${tx("alerts_export_csv")}</button>
                </div>
            </div>
            <form class="alerts-filter-form" id="alerts-filter-form">
                <div class="alerts-filter-field"><label for="alerts-query">${tx("alerts_search")}</label><div class="alerts-search">
                    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M21 21l-4.4-4.4M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0"></path></svg>
                    <input id="alerts-query" name="q" type="search" value="${esc(filters.q)}" placeholder="${tx("alerts_search_placeholder")}">
                    <button class="alerts-search-clear" type="button" aria-label="${ja ? "\u691C\u7D22\u3092\u30AF\u30EA\u30A2" : "Clear search"}" ${filters.q ? "" : "hidden"}>\xD7</button></div></div>
                <div class="alerts-filter-field"><label for="alerts-severity">${tx("alerts_severity")}</label><select id="alerts-severity" name="severity">
                    <option value="" ${filters.severity === "" ? "selected" : ""}>${tx("alerts_severity_all")}</option>
                    <option value="critical" ${filters.severity === "critical" ? "selected" : ""}>${tx("alerts_severity_critical")}</option>
                    <option value="warning" ${filters.severity === "warning" ? "selected" : ""}>${tx("alerts_severity_warning")}</option>
                    <option value="info" ${filters.severity === "info" ? "selected" : ""}>${tx("alerts_severity_info")}</option>
                </select></div>
                <div class="alerts-filter-field"><span class="alerts-filter-caption">${tx("alerts_status")}</span>
                    <div class="alerts-status-filters" role="group" aria-label="${tx("alerts_status")}">
                        <input id="alerts-status" name="status" type="hidden" value="${esc(filters.status)}">
                        ${["all", "unacknowledged", "acknowledged"].map(
        (value) => `<button type="button" data-alert-status="${value}" aria-pressed="${filters.status === value}">${tx(`alerts_status_${value}`)}</button>`
      ).join("")}
                    </div>
                </div>
                <div class="alerts-filter-field"><label for="alerts-days">${tx("alerts_period")}</label><select id="alerts-days" name="days">
                    <option value="" ${filters.days === "" ? "selected" : ""}>${tx("alerts_period_all")}</option>
                    <option value="1" ${filters.days === "1" ? "selected" : ""}>${tx("alerts_period_24h")}</option>
                    <option value="7" ${filters.days === "7" ? "selected" : ""}>${tx("alerts_period_7d")}</option>
                    <option value="30" ${filters.days === "30" ? "selected" : ""}>${tx("alerts_period_30d")}</option>
                </select></div>
                <button class="btn btn-primary" type="submit">${tx("alerts_apply_filters")}</button>
            </form>
            ${message ? `<p class="alerts-message" role="status">${esc(message)}</p>` : ""}
            ${error ? `<p class="alerts-error" role="alert">${esc(error)}</p>` : ""}
            <div class="alerts-table-scroll" role="region" aria-label="${tx("alerts_title")}" tabindex="0">
                <table class="alerts-table"><thead><tr>
                    <th>${tx("alerts_time")}</th><th>${tx("alerts_device")}</th><th>${tx("alerts_ip")}</th>
                    <th>${tx("alerts_type")}</th><th>${tx("alerts_severity")}</th><th>${tx("alerts_details")}</th>
                    <th>${tx("alerts_status")}</th><th>${tx("alerts_acknowledged_at")}</th>
                </tr></thead><tbody>${renderRows()}</tbody></table>
            </div>
            <div class="alerts-pagination">
                <span id="alerts-range">${esc(showing)}</span>
                <div class="alerts-page-controls">
                    <label for="alerts-page-size">${tx("alerts_page_size")}
                        <select id="alerts-page-size" ${busy || loading ? "disabled" : ""}>
                            <option value="20" ${limit === 20 ? "selected" : ""}>20</option>
                            <option value="50" ${limit === 50 ? "selected" : ""}>50</option>
                            <option value="100" ${limit === 100 ? "selected" : ""}>100</option>
                        </select>
                    </label>
                    <button class="btn btn-secondary" id="alerts-previous" type="button" ${busy || loading || offset === 0 ? "disabled" : ""}>${tx("alerts_previous")}</button>
                    <button class="btn btn-secondary" id="alerts-next" type="button" ${busy || loading || offset + limit >= total ? "disabled" : ""}>${tx("alerts_next")}</button>
                </div>
            </div>
            <div class="alerts-danger-zone">
                <button class="btn btn-row-danger" id="alerts-clear" type="button" ${busy || loading || total === 0 ? "disabled" : ""}>${tx("alerts_clear_history")}</button>
            </div>
            <dialog class="alerts-dialog" id="alerts-clear-dialog">
                <h2>${tx("alerts_clear_dialog_title")}</h2>
                <p>${tx("alerts_clear_dialog_body")}</p>
                <div class="alerts-dialog-actions">
                    <button class="btn btn-secondary" type="button" data-clear-mode="acknowledged">${tx("alerts_clear_acknowledged")}</button>
                    <button class="btn btn-row-danger" type="button" data-clear-mode="all">${tx("alerts_clear_all")}</button>
                    <button class="btn btn-secondary" type="button" id="alerts-clear-cancel">${tx("alerts_cancel")}</button>
                </div>
            </dialog>`;
      root.querySelector("#alerts-filter-form")?.addEventListener("submit", (event) => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        filters = {
          q: String(form.get("q") || "").trim(),
          severity: String(form.get("severity") || ""),
          status: String(form.get("status") || "all"),
          days: String(form.get("days") || "")
        };
        offset = 0;
        message = "";
        void load();
      });
      const search = root.querySelector("#alerts-query"), clearSearch = root.querySelector(".alerts-search-clear");
      search?.addEventListener("input", () => {
        if (clearSearch) clearSearch.hidden = !search.value;
      });
      clearSearch?.addEventListener("click", () => {
        if (!search) return;
        search.value = "";
        clearSearch.hidden = true;
        focusSearchAfterLoad = true;
        root.querySelector("#alerts-filter-form")?.requestSubmit();
        root.querySelector("#alerts-query")?.focus();
      });
      root.querySelectorAll("[data-alert-status]").forEach((button) => button.addEventListener("click", () => {
        const input = root.querySelector("#alerts-status");
        if (!input) return;
        input.value = button.dataset.alertStatus || "all";
        root.querySelector("#alerts-filter-form")?.requestSubmit();
      }));
      root.querySelector("#alerts-severity")?.addEventListener("change", () => root.querySelector("#alerts-filter-form")?.requestSubmit());
      root.querySelector("#alerts-days")?.addEventListener("change", () => root.querySelector("#alerts-filter-form")?.requestSubmit());
      root.querySelector("#alerts-clear-filters")?.addEventListener("click", () => {
        filters = { q: "", severity: "", status: "all", days: "" };
        offset = 0;
        message = "";
        void load();
      });
      root.querySelector("#alerts-page-size")?.addEventListener("change", (event) => {
        limit = Number(event.currentTarget.value);
        offset = 0;
        void load();
      });
      root.querySelector("#alerts-previous")?.addEventListener("click", () => {
        offset = Math.max(0, offset - limit);
        void load();
      });
      root.querySelector("#alerts-next")?.addEventListener("click", () => {
        offset += limit;
        void load();
      });
      root.querySelector("#alerts-ack-all")?.addEventListener("click", () => {
        void mutate("/api/alerts/ack-all", {
          severity: filters.severity || void 0,
          q: filters.q || void 0,
          days: filters.days ? Number(filters.days) : void 0
        }, "acknowledge-all");
      });
      root.querySelector("#alerts-export")?.addEventListener("click", () => {
        void exportCsv();
      });
      root.querySelector("#alerts-clear")?.addEventListener("click", () => {
        root.querySelector("#alerts-clear-dialog")?.showModal();
      });
      root.querySelector("#alerts-clear-cancel")?.addEventListener("click", () => {
        root.querySelector("#alerts-clear-dialog")?.close();
      });
      root.querySelectorAll("[data-clear-mode]").forEach((button) => {
        button.addEventListener("click", () => {
          root.querySelector("#alerts-clear-dialog")?.close();
          void mutate("/api/alerts/clear", { mode: button.dataset.clearMode }, button.dataset.clearMode === "all" ? "clear-all" : "clear-acknowledged");
        });
      });
      root.querySelectorAll("[data-alert-ack]").forEach((button) => {
        button.addEventListener("click", () => {
          void acknowledge(Number(button.dataset.alertAck));
        });
      });
    };
    async function load() {
      const sequence = ++requestSequence;
      let applied = false;
      loading = true;
      error = "";
      render();
      try {
        let next = await fetchPage();
        if (sequence !== requestSequence) return false;
        if (offset > 0 && offset >= next.total && next.total > 0) {
          offset = Math.floor((next.total - 1) / limit) * limit;
          next = await fetchPage();
        } else if (next.total === 0) {
          offset = 0;
        }
        const nextEmptyState = await classifyEmpty(next);
        if (sequence === requestSequence) {
          result = next;
          emptyState = nextEmptyState;
          lastRefreshed = /* @__PURE__ */ new Date();
          applied = true;
        }
      } catch (failure) {
        if (sequence === requestSequence) error = String(failure);
      } finally {
        if (sequence === requestSequence) {
          loading = false;
          render();
          if (focusSearchAfterLoad) {
            root?.querySelector("#alerts-query")?.focus();
            focusSearchAfterLoad = false;
          }
        }
        return applied;
      }
    }
    async function mutate(url, body, action) {
      if (busy) return;
      busy = true;
      error = "";
      message = "";
      render();
      try {
        const response = await request(url, { method: "POST", body: JSON.stringify(body) });
        if (action === "acknowledge-all") {
          message = t("alerts_acknowledged_many").replace("{count}", String(response.updated || 0));
        } else if (action === "clear-acknowledged") {
          message = t("alerts_acknowledged_cleared");
        } else if (action === "clear-all") {
          message = t("alerts_history_cleared");
        }
        let next = await fetchPage();
        if (next.total === 0) offset = 0;
        else if (offset >= next.total) {
          offset = Math.floor((next.total - 1) / limit) * limit;
          next = await fetchPage();
        }
        const nextEmptyState = await classifyEmpty(next);
        result = next;
        emptyState = nextEmptyState;
        lastRefreshed = /* @__PURE__ */ new Date();
      } catch (failure) {
        error = String(failure);
      } finally {
        busy = false;
        render();
      }
    }
    async function acknowledge(id) {
      if (!Number.isInteger(id) || id <= 0) return;
      if (busy) return;
      busy = true;
      error = "";
      message = "";
      render();
      try {
        await request(`/api/alerts/${id}/ack`, { method: "POST", body: "{}" });
        message = t("alerts_acknowledged_one");
        let next = await fetchPage();
        if (next.total === 0) offset = 0;
        else if (offset >= next.total) {
          offset = Math.floor((next.total - 1) / limit) * limit;
          next = await fetchPage();
        }
        const nextEmptyState = await classifyEmpty(next);
        result = next;
        emptyState = nextEmptyState;
        lastRefreshed = /* @__PURE__ */ new Date();
      } catch (failure) {
        error = String(failure);
      } finally {
        busy = false;
        render();
      }
    }
    async function exportCsv() {
      if (busy) return;
      busy = true;
      error = "";
      message = "";
      render();
      try {
        const items = [];
        const total = result?.total || 0;
        for (let pageOffset = 0; pageOffset < total; pageOffset += 100) {
          const page = await fetchPage(pageOffset, 100);
          items.push(...page.items);
          if (page.items.length === 0) break;
        }
        const rows = [
          ["alerts_time", "alerts_device", "alerts_ip", "alerts_type", "alerts_severity", "alerts_details", "alerts_status", "alerts_acknowledged_at"].map((key) => csvCell(t(key))).join(","),
          ...items.map((item) => [
            item.created_at,
            item.device_name,
            item.device_ip,
            item.alert_type,
            item.severity,
            item.details,
            t(item.acknowledged_at ? "alerts_acknowledged" : "alerts_status_unacknowledged"),
            item.acknowledged_at || "-"
          ].map(csvCell).join(","))
        ];
        const blob = new Blob([`\uFEFF${rows.join("\r\n")}`], { type: "text/csv;charset=utf-8" });
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement("a");
        anchor.href = url;
        anchor.download = `tracepulse-alerts-${(/* @__PURE__ */ new Date()).toISOString().slice(0, 10)}.csv`;
        document.body.append(anchor);
        anchor.click();
        anchor.remove();
        URL.revokeObjectURL(url);
      } catch (failure) {
        error = String(failure);
      } finally {
        busy = false;
        render();
      }
    }
    window.addEventListener("tracepulse-language-change", render);
    window.addEventListener("tracepulse-role-change", render);
    refresh.addEventListener("click", () => {
      if (!loading && !busy) void feedback.run(load);
    });
    render();
    void load();
  }
  var csvCell2;
})();
