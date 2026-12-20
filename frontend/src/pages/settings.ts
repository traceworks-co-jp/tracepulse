import { initializeOnboarding } from "../shared/onboarding";
import { createRefreshFeedback } from "../shared/refresh-feedback";
import { formatTracePulseClock } from "../shared/format";

const metrics = ["cpu", "memory", "bandwidth", "error_rate"] as const;
type Metric = typeof metrics[number];
interface MetricThresholds { warning: number; critical: number; }
const validatedMetrics = new Set<Metric>();
let toastTimer: number | undefined;
let savePending = false;
let lastRefreshed = new Date();
let savedSnapshot = "";

interface SettingsFormValues {
    interval: number;
    community: string;
    timezone: string;
    error_rate: number;
    spike: number;
    warn: number;
    crit: number;
    days: number;
    thresholds?: Record<Metric, MetricThresholds>;
}

function element<T extends HTMLElement>(id: string): T {
    return document.getElementById(id) as T;
}

function t(key: string): string {
    return typeof window.t === "function" ? window.t(key) : key;
}

function formSnapshot(): string {
    const ids = ["interval", "timezone", "spike", "warn_t", "crit_t", "days", ...metrics.flatMap(metric => [`${metric}_warning`, `${metric}_critical`])];
    return JSON.stringify(ids.map(id => element<HTMLInputElement | HTMLSelectElement>(id).value));
}

function renderLastRefreshed(): void {
    const label = document.getElementById("settings-last-refreshed");
    if (label) label.textContent = `${t("settings_refreshed")}: ${formatTracePulseClock(lastRefreshed)}`;
}

const refreshButton = document.getElementById("settings-refresh") as HTMLButtonElement | null;
const saveButton = document.getElementById("settings-save") as HTMLButtonElement | null;
function syncButtons(): void {
    if (refreshButton) refreshButton.disabled = savePending || !!refreshFeedback?.pending;
    if (saveButton) saveButton.disabled = savePending || !!refreshFeedback?.pending;
}
const refreshFeedback = refreshButton ? createRefreshFeedback(refreshButton, syncButtons) : null;

function settingsFromResponse(value: unknown): SettingsFormValues {
    if (!value || typeof value !== "object") throw new Error("Invalid settings response");
    const data = value as { polling?: { interval_seconds?: unknown }; display?: { timezone?: unknown }; retention?: { history_days?: unknown }; alert?: Record<string, unknown> };
    const number = (input: unknown): number => {
        if (typeof input !== "number" || !Number.isFinite(input)) throw new Error("Invalid settings response");
        return input;
    };
    if (typeof data.display?.timezone !== "string" || !data.alert) throw new Error("Invalid settings response");
    const thresholds = {} as Record<Metric, MetricThresholds>;
    for (const metric of metrics) {
        const values = data.alert[metric];
        if (!values || typeof values !== "object") throw new Error("Invalid settings response");
        const pair = values as { warning?: unknown; critical?: unknown };
        thresholds[metric] = { warning: number(pair.warning), critical: number(pair.critical) };
    }
    return {
        interval: number(data.polling?.interval_seconds), community: "", timezone: data.display.timezone,
        error_rate: number(data.alert.error_rate_threshold), spike: number(data.alert.spike_threshold),
        warn: number(data.alert.health_warning_threshold), crit: number(data.alert.health_critical_threshold),
        days: number(data.retention?.history_days), thresholds,
    };
}

async function reloadSettings(): Promise<boolean> {
    const before = formSnapshot();
    try {
        const response = await fetch("/api/settings", { cache: "no-store" });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const values = settingsFromResponse(await response.json() as unknown);
        if (formSnapshot() !== before) {
            showToast(false, t("settings_refresh_changed"));
            return false;
        }
        populateForm(values);
        savedSnapshot = formSnapshot();
        lastRefreshed = new Date();
        renderLastRefreshed();
        return true;
    } catch (error) {
        console.warn("Monitoring settings refresh failed", error);
        showToast(false, `${t("settings_refresh_failed")} ${String(error)}`);
        return false;
    }
}

function fieldError(input: HTMLInputElement, message: string): void {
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

function validateMetric(metric: Metric): boolean {
    validatedMetrics.add(metric);
    const warning = element<HTMLInputElement>(`${metric}_warning`);
    const critical = element<HTMLInputElement>(`${metric}_critical`);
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

export function populateForm(values: SettingsFormValues): void {
    validatedMetrics.clear();
    (element<HTMLInputElement>("interval").value = String(values.interval));
    element<HTMLSelectElement>("timezone").value = values.timezone || "utc";
    try { localStorage.setItem("tracepulse-timezone", element<HTMLSelectElement>("timezone").value); } catch { /* ignore */ }
    for (const metric of metrics) {
        const thresholds = values.thresholds?.[metric] || (metric === "error_rate" ? { warning: 5, critical: 10 } : { warning: 80, critical: 90 });
        element<HTMLInputElement>(`${metric}_warning`).value = String(thresholds.warning);
        element<HTMLInputElement>(`${metric}_critical`).value = String(thresholds.critical);
        fieldError(element<HTMLInputElement>(`${metric}_warning`), "");
        fieldError(element<HTMLInputElement>(`${metric}_critical`), "");
    }
    element<HTMLInputElement>("spike").value = String(values.spike);
    element<HTMLInputElement>("warn_t").value = String(values.warn);
    element<HTMLInputElement>("crit_t").value = String(values.crit);
    element<HTMLInputElement>("days").value = String(values.days);
    updateBar();
}

export function updateBar(): void {
    const warning = element<HTMLInputElement>("warn_t").valueAsNumber;
    const critical = element<HTMLInputElement>("crit_t").valueAsNumber;
    const valid = Number.isInteger(warning) && Number.isInteger(critical)
        && warning > critical && warning <= 100 && critical >= 0;
    element<HTMLElement>("bar-label").hidden = !valid;
    if (!valid) return;
    const bar = element<HTMLElement>("tbar");
    bar.style.setProperty("--warn", `${warning}%`);
    bar.style.setProperty("--crit", `${critical}%`);
    const ranges = { warning, critical, upper: warning - 1 };
    for (const status of ["healthy", "warning", "critical"]) {
        element<HTMLElement>(`legend-${status}`).textContent = window.tf?.(`score_legend_${status}`, ranges) || t(`score_legend_${status}`);
    }
}

function showToast(ok: boolean, message?: string): void {
    window.clearTimeout(toastTimer);
    const success = element<HTMLElement>("toast-ok");
    const failure = element<HTMLElement>("toast-err");
    success.style.display = "none";
    failure.style.display = "none";
    if (ok) {
        success.style.display = "inline-block";
        toastTimer = window.setTimeout(() => { success.style.display = "none"; }, 3000);
    } else {
        failure.textContent = message || t("settings_save_failed");
        failure.style.display = "inline-block";
        toastTimer = window.setTimeout(() => { failure.style.display = "none"; }, 5000);
    }
}

export function saveSettings(): void {
    if (savePending || refreshFeedback?.pending) return;
    const timezone = element<HTMLSelectElement>("timezone").value;
    const thresholds = {} as Record<Metric, MetricThresholds>;
    let firstInvalid: HTMLInputElement | undefined;
    for (const metric of metrics) {
        const warningInput = element<HTMLInputElement>(`${metric}_warning`);
        const criticalInput = element<HTMLInputElement>(`${metric}_critical`);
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
        interval_seconds: parseInt(element<HTMLInputElement>("interval").value, 10),
        timezone,
        ...thresholds,
        spike_threshold: parseInt(element<HTMLInputElement>("spike").value, 10),
        health_warning_threshold: parseInt(element<HTMLInputElement>("warn_t").value, 10),
        health_critical_threshold: parseInt(element<HTMLInputElement>("crit_t").value, 10),
        history_days: parseInt(element<HTMLInputElement>("days").value, 10),
    };
    const submitted = formSnapshot();
    savePending = true;
    syncButtons();
    const tasks: Promise<void>[] = [];
    window.dispatchEvent(new CustomEvent("tracepulse-settings-saving", { detail: { tasks } }));
    Promise.all(tasks).then(() => fetch("/api/settings", { method: "POST", headers: { "Content-Type": "application/json", ...window.tracepulseRequestHeaders?.() }, body: JSON.stringify(payload) }))
        .then((response) => response.json())
        .then((data: { ok?: boolean; error?: string }) => {
            if (data.ok) {
                savedSnapshot = submitted;
                try { localStorage.setItem("tracepulse-timezone", timezone); } catch { /* ignore */ }
                showToast(true);
            } else showToast(false, data.error);
        })
        .catch((error: unknown) => showToast(false, String(error)))
        .finally(() => { savePending = false; syncButtons(); });
}

export function resetDefaults(): void {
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
        const input = element<HTMLInputElement>(`${metric}_${level}`);
        input.addEventListener("blur", () => validateMetric(metric));
        input.addEventListener("input", () => { if (validatedMetrics.has(metric)) validateMetric(metric); });
    }
}
window.addEventListener("tracepulse-language-change", () => {
    updateBar();
    validatedMetrics.forEach(metric => validateMetric(metric));
    renderLastRefreshed();
    refreshFeedback?.translate();
});
document.addEventListener("DOMContentLoaded", () => initializeOnboarding());

declare global {
    interface Window {
        saveNotifications?: () => Promise<boolean>;
        initAirgapSettings?: (admin: boolean) => void;
    }
}

type SettingsTab = "monitoring" | "notifications" | "predictive" | "security" | "system";

function initializeSettingsTabs(): void {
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

    const tabData: { id: SettingsTab; key: string; fallback: string }[] = [
        { id: "monitoring", key: "settings_tab_monitoring", fallback: "Monitoring & Thresholds" },
        { id: "notifications", key: "settings_tab_notifications", fallback: "Alerts & Notifications" },
        { id: "predictive", key: "settings_tab_predictive", fallback: "Predictive & SFP" },
        { id: "security", key: "settings_tab_security", fallback: "Air-Gap & Security" },
        { id: "system", key: "settings_tab_system", fallback: "System & License" },
    ];
    const tabbar = document.createElement("nav");
    tabbar.className = "settings-tabbar";
    tabbar.setAttribute("aria-label", t("settings_tabs"));
    const panels = new Map<SettingsTab, HTMLDivElement>();

    for (const tab of tabData) {
        const panel = document.createElement("div");
        panel.className = "settings-tab-panel";
        panel.dataset.settingsTab = tab.id;
        panel.hidden = true;
        panels.set(tab.id, panel);
    }

    const classify = (node: HTMLElement): SettingsTab => {
        const id = node.id || "";
        const cls = node.className || "";
        const i18n = node.querySelector<HTMLElement>("[data-i18n]")?.dataset.i18n || node.dataset.i18n || "";
        const heading = node.querySelector("h2")?.textContent || "";
        if (cls.includes("predictive-monitoring-settings") || id.includes("predictive")) return "predictive";
        if (cls.includes("security-workspace") || id === "airgap-settings" || cls.includes("airgap") || i18n.includes("airgap") || heading.includes("Air-Gap") || heading.includes("閉域網")) return "security";
        if (id.includes("license") || id.includes("support") || id.includes("offline") || i18n.includes("license") || heading.includes("License") || heading.includes("ライセンス") || heading.includes("Diagnostic")) return "system";
        if (cls.includes("destination") || id === "core-maintenance" || i18n.includes("notify") || heading.includes("Alerting") || heading.includes("アラート通知")) return "notifications";
        return "monitoring";
    };

    const directSections = Array.from(main.children).filter((node): node is HTMLElement =>
        node !== header && node instanceof HTMLElement &&
        (node.classList.contains("settings-section") || node.classList.contains("detail-section") ||
         node.classList.contains("actions") || node.classList.contains("settings-toasts") ||
         node.classList.contains("security-workspace") || node.classList.contains("license-settings-card") ||
         node.id.includes("license") || node.id.includes("support")));
    for (const node of directSections) {
        const tab = classify(node);
        panels.get(tab)?.append(node);
    }
    for (const node of Array.from(main.querySelectorAll<HTMLElement>(
        "#support-bundle,.license-settings-card,#offline-license-settings,#license-card,section[id*='license'],section[id*='support']"
    ))) {
        panels.get("system")?.append(node);
    }

    const tabButtons = new Map<SettingsTab, HTMLButtonElement>();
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
        const panel = panels.get(tab.id)!;
        if (panel.children.length) {
            main.append(panel);
        } else {
            tabButtons.get(tab.id)?.remove();
        }
    }

    const panelForHash = (): SettingsTab => {
        const hash = location.hash.toLowerCase();
        const query = new URLSearchParams(location.search).get("tab");
        const value = query || hash.replace(/^#/, "");
        if (value.includes("notification") || value.includes("maintenance")) return "notifications";
        if (value.includes("predict") || value.includes("sfp")) return "predictive";
        if (value.includes("airgap") || value.includes("security")) return "security";
        if (value.includes("license") || value.includes("support") || value.includes("system")) return "system";
        return "monitoring";
    };
    function selectTab(tab: SettingsTab, updateHistory: boolean): void {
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

    const baseline = new Map<string, string>();
    const controls = (): HTMLInputElement[] =>
        Array.from(main.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>("input,select,textarea"))
            .map(control => control as HTMLInputElement);
    const value = (control: HTMLInputElement): string =>
        control.type === "checkbox" || control.type === "radio" ? `${control.checked}` : control.value;
    const captureBaseline = (): void => {
        baseline.clear();
        for (const control of controls()) {
            const key = control.id || control.name || `${control.tagName}-${control.type}`;
            baseline.set(key, value(control));
        }
        syncTabDirty();
    };
    const isDirty = (panel: HTMLElement): boolean =>
        controls().some(control => panel.contains(control) && baseline.get(control.id || control.name || `${control.tagName}-${control.type}`) !== value(control));

    function syncTabDirty(): void {
        let dirtyAny = false;
        for (const tab of tabData) {
            const panel = panels.get(tab.id)!;
            const dirty = isDirty(panel);
            dirtyAny ||= dirty;
            const dot = tabButtons.get(tab.id)?.querySelector<HTMLElement>(".settings-tab-dirty");
            if (dot) dot.hidden = !dirty;
        }
        sticky.hidden = !dirtyAny;
        if (!dirtyAny) sticky.querySelector(".settings-sticky-message")!.textContent = "";
        else sticky.querySelector(".settings-sticky-message")!.textContent = t("settings_unsaved");
    }

    document.addEventListener("input", syncTabDirty, true);
    document.addEventListener("change", syncTabDirty, true);
    window.setTimeout(captureBaseline, 900);

    const reset = sticky.querySelector<HTMLButtonElement>(".settings-reset");
    reset?.addEventListener("click", () => {
        for (const control of controls()) {
            const key = control.id || control.name || `${control.tagName}-${control.type}`;
            const old = baseline.get(key);
            if (old === undefined) continue;
            if (control.type === "checkbox" || control.type === "radio") control.checked = old === "true";
            else control.value = old;
            control.dispatchEvent(new Event("input", { bubbles: true }));
        }
        syncTabDirty();
    });
    const save = sticky.querySelector<HTMLButtonElement>(".settings-sticky-actions .btn-primary");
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
    const maintenanceLoad = async (): Promise<void> => {
        try {
            const response = await fetch("/api/maintenance", { cache: "no-store" });
            if (!response.ok) return;
            const status = await response.json() as { global?: { enabled?: boolean } | null };
            if (!status.global?.enabled) { banner.hidden = true; return; }
            banner.hidden = false;
            banner.innerHTML = "";
            const text = document.createElement("span");
            text.textContent = t("settings_maintenance_active");
            const unmute = document.createElement("button"); unmute.type = "button"; unmute.className = "settings-banner-action";
            unmute.textContent = t("maintenance_unmute");
            unmute.onclick = async () => {
                await fetch("/api/maintenance", { method: "POST", headers: { "Content-Type": "application/json", ...window.tracepulseRequestHeaders?.() }, body: JSON.stringify({ enabled: false }) });
                banner.hidden = true;
            };
            const open = document.createElement("a"); open.href = "/settings#notifications"; open.className = "settings-banner-action"; open.textContent = t("settings_open");
            banner.append(text, unmute, open);
        } catch (error) { console.warn("Maintenance status could not be loaded", error); }
    };
    void maintenanceLoad();

    const cards = main.querySelectorAll<HTMLElement>(".destination-card");
    cards.forEach(card => {
        const enabled = card.querySelector<HTMLInputElement>("input[type=checkbox]");
        if (!enabled) return;
        const title = card.querySelector<HTMLElement>("h3");
        const enableLabel = enabled.closest("label");
        const header = document.createElement("div");
        header.className = "destination-card-header";
        if (title) header.append(title);
        const badge = document.createElement("span");
        badge.className = "destination-state";
        header.append(badge);
        card.insertBefore(header, card.firstChild);
        if (enableLabel) {
            enableLabel.classList.add("destination-enable-row");
        }
        const notifyText = (key: "notify_enabled" | "notify_disabled"): string => {
            const translated = t(key);
            if (translated && translated !== key) return translated;
            let language = "en";
            try {
                language = document.documentElement.lang || localStorage.getItem("tracepulse-lang") || "en";
            } catch {
                language = document.documentElement.lang || "en";
            }
            if (key === "notify_enabled") return language.startsWith("ja") ? "有効" : "Enabled";
            return language.startsWith("ja") ? "無効" : "Disabled";
        };
        const sync = (): void => {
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
        for (const node of Array.from(main.querySelectorAll<HTMLElement>("#airgap-settings"))) {
            if (!panels.get("security")?.contains(node)) panels.get("security")?.append(node);
        }
        for (const node of Array.from(main.querySelectorAll<HTMLElement>(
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
