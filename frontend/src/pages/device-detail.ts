import { esc as escapeHtml } from "../shared/escape";
import { deviceLabel, editDeviceMetadata, metadataText } from "../shared/device-metadata";
import { interfaceStatusClass } from "../shared/status";
import { initializeRefreshIndicator, showRefreshIndicator } from "../shared/refresh-indicator";
import { profileSource, type ProfileSelection } from "../shared/snmp-profile";
import {
    fmtNum,
    fmtTime,
    formatBps,
    formatTracePulseClock,
    formatTracePulseTime,
    parseTracePulseTime,
    tracePulseTimeZone,
} from "../shared/format";

const palette = ["#38bdf8", "#4ade80", "#f59e0b", "#f87171", "#a78bfa", "#34d399"];
const chartColors = ["#38bdf8", "#4ade80", "#f59e0b", "#f87171", "#a78bfa", "#34d399", "#fb923c", "#e879f9"];
const analyticsRefreshOptions = [5, 10, 30, 60];
let analyticsPollingMs = loadAnalyticsPollingMs();
let deviceRefreshSeconds = 30;
let errorBreakdownSelectedIf: number | null = null;
let analyticsWindow = "60s";
let analyticsPaused = false;
let analyticsTimer: number | null = null;
let analyticsData: FlowAnalytics | null = null;
let analyticsHasData = false;
let analyticsLoading = false;
let analyticsError = "";
let analyticsRequest: AbortController | null = null;
let deviceRefreshTimer: number | null = null;
let ifaceSelected = new Set<string>();
let lastDeviceDetail: DeviceDetail | null = null;
const refreshText = initializeRefreshIndicator(document.getElementById("device-refresh"), { animateSpinnerWithReducedMotion: true });
let ifaceSelectionReady = false;
let resizeTimer: number | null = null;
interface MonitoringHistory { if_series?: InterfaceSeries[]; metrics?: SystemMetric[]; start: string; end: string; error?: string; }
let monitoringHistory: MonitoringHistory | null = null;
let monitoringRange = "24h";
let customHistoryStart = "";
let customHistoryEnd = "";
let historyController: AbortController | null = null;
let historyGeneration = 0;
let historyLoading = false;
let stopHistoryProgress = (): void => { };

const historyCopy = {
    en: { title: "Monitoring graph period", range: "Time range", hour: "Last hour", six: "Last 6 hours", day: "Last 24 hours", week: "Last 7 days", custom: "Custom range", start: "Start (local time)", end: "End (local time)", apply: "Apply", refresh: "Refresh graphs", invalid: "Choose a valid start and end time, with an end after the start and a range of up to 31 days.", loading: "Loading monitoring history", failed: "Could not load monitoring history" },
    ja: { title: "監視グラフの表示期間", range: "表示期間", hour: "直近1時間", six: "直近6時間", day: "直近24時間", week: "直近7日", custom: "日時指定", start: "開始（ローカル時刻）", end: "終了（ローカル時刻）", apply: "適用", refresh: "グラフを再読込", invalid: "開始・終了日時を正しく指定してください。終了は開始より後、指定期間は31日以内にしてください。", loading: "監視履歴を読み込んでいます", failed: "監視履歴を読み込めませんでした" },
};
function historyText(): typeof historyCopy.en { return historyCopy[document.documentElement.lang === "ja" ? "ja" : "en"]; }

function initializeHistoryControls(): void {
    const root = document.getElementById("monitoring-history-controls");
    if (!root) return;
    const previousStart = root.querySelector<HTMLInputElement>("#monitoring-start")?.value;
    const previousEnd = root.querySelector<HTMLInputElement>("#monitoring-end")?.value;
    const copy = historyText();
    const localInput = (time: number): string => {
        const date = new Date(time);
        return new Date(time - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
    };
    root.innerHTML = `<h2>${copy.title}</h2><form class='chart-history-controls'><label for='monitoring-range'>${copy.range}<select id='monitoring-range'>${[["1h", copy.hour], ["6h", copy.six], ["24h", copy.day], ["7d", copy.week], ["custom", copy.custom]].map(([value, label]) => `<option value='${value}'>${label}</option>`).join("")}</select></label><div class='chart-history-custom' hidden><label for='monitoring-start'>${copy.start}<input id='monitoring-start' type='datetime-local' required></label><label for='monitoring-end'>${copy.end}<input id='monitoring-end' type='datetime-local' required></label><button class='btn' type='submit'>${copy.apply}</button></div></form>`;
    const select = root.querySelector<HTMLSelectElement>("#monitoring-range")!;
    const start = root.querySelector<HTMLInputElement>("#monitoring-start")!;
    const end = root.querySelector<HTMLInputElement>("#monitoring-end")!;
    select.value = monitoringRange;
    start.value = previousStart ?? localInput(Date.now() - 86400000);
    end.value = previousEnd ?? localInput(Date.now());
    const toggle = (): void => {
        const custom = select.value === "custom";
        root.querySelector<HTMLElement>(".chart-history-custom")!.hidden = !custom;
        start.disabled = end.disabled = !custom;
    };
    toggle();
    const refresh = document.createElement("button");
    refresh.id = "monitoring-history-refresh"; refresh.type = "button"; refresh.className = "btn btn-secondary";
    refresh.textContent = copy.refresh;
    refresh.onclick = () => { if (monitoringRange === "custom") root.querySelector<HTMLFormElement>("form")!.requestSubmit(); else void loadMonitoringHistory(true); };
    root.querySelector("form")!.append(refresh);
    select.onchange = () => {
        monitoringRange = select.value;
        toggle();
        if (monitoringRange !== "custom") void loadMonitoringHistory(true);
    };
    root.querySelector<HTMLFormElement>("form")!.onsubmit = event => {
        event.preventDefault();
        const from = new Date(start.value), to = new Date(end.value);
        if (!Number.isFinite(from.getTime()) || !Number.isFinite(to.getTime()) || to <= from || to.getTime() - from.getTime() > 31 * 86400000) {
            document.getElementById("monitoring-history-error")!.textContent = historyText().invalid;
            return;
        }
        customHistoryStart = from.toISOString(); customHistoryEnd = to.toISOString();
        void loadMonitoringHistory(true);
    };
}

function renderMonitoringCharts(): void {
    const selected = document.getElementById("monitoring-history-controls") ? monitoringHistory : lastDeviceDetail;
    renderBwChart(selected?.if_series || []);
    renderErrChart(selected?.if_series || []);
    renderSysChart(selected?.metrics || []);
}

async function loadMonitoringHistory(force = false): Promise<void> {
    const host = document.getElementById("monitoring-history-progress");
    if (!host || (historyLoading && !force) || (monitoringRange === "custom" && (!customHistoryStart || !customHistoryEnd))) return;
    const generation = ++historyGeneration;
    historyController?.abort();
    stopHistoryProgress();
    const controller = new AbortController(); historyController = controller;
    historyLoading = true;
    const error = document.getElementById("monitoring-history-error")!;
    error.textContent = "";
    const stop = showRefreshIndicator();
    stopHistoryProgress = stop;
    const params = new URLSearchParams({ range: monitoringRange });
    if (monitoringRange === "custom") { params.set("start", customHistoryStart); params.set("end", customHistoryEnd); }
    try {
        const response = await fetch(`/api/device/${encodeURIComponent(window.DEVICE_IP || "")}/history?${params}`, { cache: "no-store", signal: controller.signal });
        const history = await response.json() as MonitoringHistory;
        if (!response.ok || history.error) throw new Error(history.error || `HTTP ${response.status}`);
        if (generation !== historyGeneration) return;
        monitoringHistory = history;
        document.getElementById("monitoring-history-period")!.textContent = `${fmtTime(history.start)} - ${fmtTime(history.end)}`;
        renderMonitoringCharts();
    } catch (reason) {
        if (!controller.signal.aborted && generation === historyGeneration) error.textContent = `${historyText().failed}: ${String(reason)}`;
    } finally {
        stop();
        if (generation === historyGeneration) {
            historyLoading = false;
            if (lastDeviceDetail) document.querySelectorAll(".chart-wrap.is-loading").forEach(element => element.classList.remove("is-loading"));
        }
    }
}

function loadAnalyticsPollingMs(): number {
    try {
        const seconds = Number(localStorage.getItem("tracepulse-traffic-refresh-seconds"));
        return analyticsRefreshOptions.includes(seconds) ? seconds * 1000 : 5_000;
    } catch {
        return 5_000;
    }
}

function saveAnalyticsPollingMs(value: number): void {
    try { localStorage.setItem("tracepulse-traffic-refresh-seconds", String(value / 1000)); } catch { /* ignore */ }
}

interface ErrorBreakdown {
    fcs_errors?: number;
    fcs_errors_delta?: number;
    alignment_errors?: number;
    alignment_errors_delta?: number;
    frame_too_longs?: number;
    frame_too_longs_delta?: number;
    internal_mac_receive_errors?: number;
    internal_mac_receive_errors_delta?: number;
}

interface DeviceInterface {
    port_alert?: PortAlertState;
    rx_power_dbm?: number | null;
    tx_power_dbm?: number | null;
    if_index: number;
    if_name?: string;
    link_status?: string;
    health_status?: string;
    metrics?: InterfaceMetrics;
    error_breakdown?: ErrorBreakdown;
    predictive_status?: PredictiveStatus;
    sampled_at?: string;
}

interface PortAlertState {
    link_down_alert_enabled: boolean;
    topology_link: boolean;
    if_admin_status: number | null;
    if_oper_status: number | null;
    active: boolean;
}

const portAlertCopy = {
    en: { heading: "Important port alerts", toggle: "Link-down notifications", on: "ON", off: "OFF",
        auto: "Topology", failed: "Could not save port alert settings" },
    ja: { heading: "重要ポート監視", toggle: "リンクダウン通知", on: "有効", off: "無効",
        auto: "幹線リンク", failed: "重要ポート監視設定を保存できませんでした" },
};

interface DeviceDetail {
    id?: number | null;
    display_name?: string | null;
    tags?: string[];
    name?: string;
    ip?: string;
    status?: string;
    error?: string;
    interfaces?: DeviceInterface[];
    if_series?: InterfaceSeries[];
    metrics?: SystemMetric[];
    hardware_sensors?: HardwareSensor[];
    template_metrics?: TemplateMetric[];
    template_metrics_error?: string | null;
    sys_object_id?: string | null;
    snmp_profile?: ProfileSelection | null;
    spikes?: InterfaceSpike[];
    alerts?: AlertRow[];
}

let snmpProbePending = false;
let snmpProbeError = "";

function renderSnmpProfile(device: DeviceDetail): void {
    const root = document.getElementById("device-snmp-profile");
    if (!root) return;
    const ja = localStorage.getItem("tracepulse-lang") === "ja";
    const oid = device.sys_object_id;
    const profile = device.snmp_profile;
    const ip = device.ip || window.DEVICE_IP || "";
    const settings = oid ? `/settings/snmp?sys_object_id=${encodeURIComponent(oid)}` : "/settings/snmp";
    const scopeOpen = root.querySelector<HTMLDetailsElement>("details")?.open ?? false;
    const controls = "button, a, summary";
    const focusedIndex = Array.from(root.querySelectorAll<HTMLElement>(controls)).findIndex(element => element === document.activeElement);
    root.setAttribute("aria-label", ja ? "SNMPプロファイル" : "SNMP profile");
    root.innerHTML = `<div class="snmp-profile-bar">
        <div class="snmp-profile-info">
            <span class="snmp-profile-label">${ja ? "SNMPプロファイル" : "SNMP Profile"}</span>
            ${profile ? `<strong>${escapeHtml(profile.name)}</strong><span class="snmp-profile-source">${escapeHtml(profileSource(profile.source))}</span>` : `<span>${ja ? "適用プロファイルを確認できません" : "Profile selection unavailable"}</span>`}
            <span class="snmp-profile-oid"><span>sysObjectID:</span> <code>${escapeHtml(oid || (ja ? "未取得" : "Not collected"))}</code></span>
        </div>
        <div class="snmp-profile-actions">
            <button type="button" id="device-snmp-probe" ${snmpProbePending ? "disabled" : ""}>${oid ? (ja ? "sysObjectIDを再取得" : "Refetch sysObjectID") : (ja ? "sysObjectIDを取得" : "Fetch sysObjectID")}</button>
            <a href="${settings}" aria-label="${ja ? "SNMP定義を確認・カスタマイズ" : "Review and customize SNMP definitions"}">${ja ? "SNMP定義" : "SNMP definitions"}</a>
            <a href="/diagnostics?ip=${encodeURIComponent(ip)}" aria-label="${ja ? "SNMP診断を開く" : "Open SNMP diagnostics"}">${ja ? "SNMP診断" : "SNMP diagnostics"}</a>
            <details class="snmp-profile-scope"${scopeOpen ? " open" : ""}>
                <summary>${ja ? "適用仕様・影響範囲" : "Scope &amp; behavior"}</summary>
                <div class="snmp-profile-scope-content">
                    ${profile ? `<p>${ja ? "プロファイルID" : "Profile ID"}: <code>${escapeHtml(profile.id)}</code></p>` : ""}
                    <p>${ja ? "表示は最後に取得した識別情報に基づきます。項目の取得成功を保証するものではありません。" : "Based on the last collected identity; selection does not guarantee successful readings."}</p>
                    <p>${ja ? "定義の編集・保存はこの機器だけでなく、同じプレフィックスに一致するすべての機器に影響します。" : "Editing and saving a profile affects all devices matching its prefix, not just this device."}</p>
                </div>
            </details>
        </div>
        ${snmpProbeError ? `<p role="alert" id="device-snmp-probe-error">${ja ? "sysObjectID取得失敗" : "sysObjectID retrieval failed"}: ${escapeHtml(snmpProbeError)}</p>` : ""}
    </div>`;
    if (focusedIndex >= 0) root.querySelectorAll<HTMLElement>(controls)[focusedIndex]?.focus({ preventScroll: true });
    const probe = root.querySelector<HTMLButtonElement>("#device-snmp-probe");
    if (probe) probe.onclick = async () => {
        if (snmpProbePending) return;
        snmpProbePending = true;
        snmpProbeError = "";
        renderSnmpProfile(device);
        try {
            const response = await fetch("/api/snmp/probe-sysobjectid", {
                method: "POST", headers: { "Content-Type": "application/json", ...window.tracepulseRequestHeaders?.() },
                body: JSON.stringify({ ip, community: "" }),
            });
            const result = await response.json() as { ok?: boolean; error?: string };
            if (!response.ok || !result.ok) throw new Error(result.error || `HTTP ${response.status}`);
            if (deviceDetailLoading) refreshAfterProbe = true;
            else loadDeviceDetail();
        } catch (reason) {
            snmpProbeError = String(reason);
        } finally {
            snmpProbePending = false;
            if (lastDeviceDetail) renderSnmpProfile(lastDeviceDetail);
        }
    };
}

interface SettingsResponse {
    polling?: {
        interval_seconds?: number;
    };
    display?: {
        timezone?: string;
    };
    alert?: {
        spike_threshold?: number;
    };
}

interface InterfaceMetrics {
    in_errors?: number;
    in_errors_delta?: number;
    out_errors?: number;
    out_errors_delta?: number;
    in_discards?: number;
    in_discards_delta?: number;
    out_discards?: number;
    out_discards_delta?: number;
    late_collisions?: number;
    late_collisions_delta?: number;
    bandwidth_utilization?: number;
}

interface PredictiveStatus {
    dom_warning?: boolean;
    trend_warning?: boolean;
    rx_optical_power_dbm?: number | null;
}

interface HardwareSensor {
    sensor_type?: string;
    value?: string | number | null;
    status?: string | number | null;
    status_text?: string | null;
    unit?: string | null;
    name?: string | null;
    source?: string | null;
    index?: string | number | null;
    is_alarm?: boolean;
    status_kind?: "normal" | "warning" | "critical" | "";
}

interface TemplateMetric {
    key: string;
    label: string;
    unit: string;
    data_type: "gauge" | "counter";
    oid: string;
    value: number | null;
    value_text?: string | null;
    error?: string | null;
}

interface InterfaceSpike {
    latest_sampled_at?: string;
    if_name?: string;
    if_index?: number;
    link_status?: string;
    in_errors_delta?: number;
    out_errors_delta?: number;
    in_discards_delta?: number;
    out_discards_delta?: number;
    total_delta?: number;
}

interface AlertRow {
    at?: string;
    interface?: string;
    type?: string;
    severity?: string;
    details?: string;
}

interface ChartPoint {
    t: string;
    v: number;
}

interface ChartSeries {
    label: string;
    color: string;
    points: ChartPoint[];
}

interface InterfaceSeriesPoint {
    t: string;
    bw?: number;
    in_err?: number;
    in_dis?: number;
}

interface InterfaceSeries {
    if_index: number;
    points: InterfaceSeriesPoint[];
}

interface SystemMetric {
    t: string;
    cpu?: number | null;
    memory?: number | null;
    memory_bytes?: number | null;
}

function t(key: string): string {
    return typeof window.t === "function" ? window.t(key) : key;
}

function ifaceSelectionKey(): string {
    return `tracepulse-iface-selection:${window.DEVICE_IP || ""}`;
}

function saveSelectedInterfaces(): void {
    try {
        localStorage.setItem(ifaceSelectionKey(), JSON.stringify(Array.from(ifaceSelected)));
    } catch {
        // Ignore unavailable localStorage.
    }
}

function syncSelectedInterfaces(ifaces: DeviceInterface[]): void {
    const known = new Set(ifaces.map((iface) => String(iface.if_index)));
    if (!ifaceSelectionReady) {
        let stored: unknown = null;
        try {
            stored = JSON.parse(localStorage.getItem(ifaceSelectionKey()) || "null");
        } catch {
            stored = null;
        }

        ifaceSelected = new Set();
        if (Array.isArray(stored) && stored.length > 0) {
            stored.forEach((value) => {
                const key = String(value);
                if (known.has(key)) ifaceSelected.add(key);
            });
        }

        if (ifaceSelected.size === 0) {
            known.forEach((value) => ifaceSelected.add(value));
        }
        ifaceSelectionReady = true;
    } else {
        Array.from(ifaceSelected).forEach((value) => {
            if (!known.has(String(value))) ifaceSelected.delete(value);
        });
    }

    saveSelectedInterfaces();
}

export function isInterfaceSelected(ifIndex: unknown): boolean {
    return ifaceSelected.has(String(ifIndex));
}

export function selectAllInterfaces(checked: boolean): void {
    const ifaces = lastDeviceDetail?.interfaces || [];
    ifaceSelected = new Set();
    if (checked) {
        ifaces.forEach((iface) => ifaceSelected.add(String(iface.if_index)));
    }
    saveSelectedInterfaces();
    if (lastDeviceDetail) renderDetail(lastDeviceDetail);
}

export function toggleInterfaceSelection(ifIndex: unknown, checked: boolean): void {
    const key = String(ifIndex);
    if (checked) {
        ifaceSelected.add(key);
    } else {
        ifaceSelected.delete(key);
    }
    saveSelectedInterfaces();
    if (lastDeviceDetail) renderDetail(lastDeviceDetail);
}

function renderInterfaceSelection(ifaces: DeviceInterface[] = []): void {
    const box = document.getElementById("iface-filter");
    const note = document.getElementById("iface-filter-note");
    if (!box) return;

    box.innerHTML = ifaces
        .map((iface) => {
            const id = `iface-select-${iface.if_index}`;
            const label = iface.if_name || `if-${iface.if_index}`;
            const checked = isInterfaceSelected(iface.if_index) ? " checked" : "";
            return `<label class='iface-filter-item' for='${id}'><input id='${id}' type='checkbox' value='${iface.if_index}'${checked} onchange='toggleInterfaceSelection(this.value,this.checked)'><span>${escapeHtml(label)} (if-${iface.if_index})</span></label>`;
        })
        .join("");

    if (note) {
        note.textContent = ifaces.length ? `${Array.from(ifaceSelected).length} / ${ifaces.length} ${t("selected")}` : `0 / 0 ${t("selected")}`;
    }
}

function includeTrafficItem(item: ProtocolShare | TopTalker | null | undefined): boolean {
    if (!item) return false;
    if (!Object.prototype.hasOwnProperty.call(item, "if_index")) return true;
    if (typeof window.isInterfaceSelected !== "function") return true;
    return window.isInterfaceSelected(item.if_index);
}

function trafficProtocolsEmptyHtml(): string {
    return `<p class='traffic-empty'>${t("traffic_protocols_empty")}</p>`;
}

export function renderTrafficProtocols(data: FlowAnalytics | null): void {
    const box = document.getElementById("traffic-protocols");
    const section = document.getElementById("traffic-protocols-section");
    if (!box || !section) return;

    const focused = document.activeElement;
    const focusedWindow = focused instanceof HTMLButtonElement && box.contains(focused) ? focused.dataset.window : undefined;
    const focusedId = focused instanceof HTMLElement && box.contains(focused) &&
        ["traffic-pause", "traffic-refresh-interval"].includes(focused.id) ? focused.id : "";
    analyticsData = data;
    const allProtocols = Array.isArray(data?.protocols) ? data.protocols : [];
    const allTalkers = Array.isArray(data?.top_talkers) ? data.top_talkers : [];
    if (allProtocols.length || allTalkers.length) analyticsHasData = true;
    section.style.display = analyticsHasData || analyticsError ? "block" : "none";
    if (section.style.display === "none") return;

    const protocols = allProtocols.filter(includeTrafficItem);
    const talkers = allTalkers.filter(includeTrafficItem);
    let cursor = 0;
    const stops = protocols.map((item, index) => {
        const start = cursor;
        cursor += Number(item.percentage || 0);
        return `${palette[index % palette.length]} ${start}% ${cursor}%`;
    });

    const legend = protocols
        .map((item, index) => {
            const color = palette[index % palette.length];
            const percent = Number(item.percentage || 0).toFixed(1);
            return `<div class='traffic-legend-item'><span class='traffic-legend-swatch' style='background:${color}'></span>${escapeHtml(item.protocol)} ${percent}% (${formatBps(item.bps)})</div>`;
        })
        .join("");

    const rows = talkers
        .map((item) => {
            const flags = (item.tcp_flags || []).join(", ");
            const ingress = item.ingress_if_index === null || item.ingress_if_index === undefined ? "-" : item.ingress_if_index;
            const egress = item.egress_if_index === null || item.egress_if_index === undefined ? "-" : item.egress_if_index;
            return `<tr><td>${escapeHtml(item.source_ip)}:${item.source_port || 0}</td><td>${escapeHtml(item.destination_ip)}:${item.destination_port || 0}</td><td>${escapeHtml(item.protocol)}</td><td>${escapeHtml(item.app_name || "-")}</td><td>${formatBps(item.bps)}</td><td>${formatBps(item.pps)}</td><td>${escapeHtml(flags || "-")}</td><td>${escapeHtml(item.ingress_if_name || `if-${ingress}`)}</td><td>${escapeHtml(item.egress_if_name || `if-${egress}`)}</td></tr>`;
        })
        .join("");

    const summary = data?.summary || {};
    const applications = (data?.applications || []).map((item) => {
        const percentage = Number(item.percentage || 0);
        return `<div class='traffic-share-item'><div class='traffic-share-label'><span>${escapeHtml(item.app_name)}</span><span>${percentage.toFixed(1)}% · ${formatBps(item.bps)}</span></div><div class='traffic-share-track'><span style='width:${Math.min(100, Math.max(0, percentage))}%'></span></div></div>`;
    }).join("");
    const endpoints = (items: FlowEndpoint[]) => items.map((item) => `<div class='traffic-legend-item'><span>${escapeHtml(item.ip)}</span><span>${Number(item.percentage || 0).toFixed(1)}% · ${formatBps(item.bps)}</span></div>`).join("");
    const timeseries = (data?.timeseries || []).map((item) => `<tr><td>${escapeHtml(item.timestamp)}</td><td>${formatBps(item.udp_bps)}</td><td>${formatBps(item.tcp_bps)}</td><td>${formatBps(item.icmp_bps)}</td></tr>`).join("");

    const windowButton = (window: string, label: string): string =>
        `<button type='button' data-window='${window}' aria-pressed='${analyticsWindow === window}'>${t(label)}</button>`;
    const controls = `<div class='traffic-controls'><span class='traffic-card-label'>${t("traffic_protocols_window")}</span>${windowButton("60s", "traffic_protocols_live")}${windowButton("5m", "traffic_protocols_last_5m")}${windowButton("1h", "traffic_protocols_last_1h")}${windowButton("24h", "traffic_protocols_last_24h")}<button type='button' id='traffic-pause'>${analyticsPaused ? t("traffic_protocols_resume") : t("traffic_protocols_pause")}</button><label class='traffic-card-label' for='traffic-refresh-interval'>${t("traffic_protocols_refresh_interval")}</label><select id='traffic-refresh-interval' class='traffic-refresh-select'>${analyticsRefreshOptions.map((seconds) => `<option value='${seconds}'${analyticsPollingMs === seconds * 1000 ? " selected" : ""}>${seconds}s</option>`).join("")}</select><span class='traffic-card-label'>${t("traffic_protocols_auto_refresh").replace("{seconds}", String(analyticsPollingMs / 1000))}</span></div>`;
    const empty = analyticsError
        ? `<p class='traffic-error' role='alert'>${escapeHtml(t("traffic_protocols_error"))}: ${escapeHtml(analyticsError)}</p>`
        : analyticsLoading
            ? `<p class='traffic-empty' role='status'>${t("traffic_protocols_loading")}</p>`
            : trafficProtocolsEmptyHtml();
    box.innerHTML = protocols.length === 0 && talkers.length === 0
        ? `<section class='traffic-card traffic-summary-card'>${controls}${empty}</section>`
        : `<section class='traffic-card traffic-summary-card'>${controls}<h3>${t("traffic_protocols_summary")} (${escapeHtml(analyticsWindow)})</h3><div class='traffic-kpi-row'><div><span>${t("traffic_protocols_total_bps")}</span><strong>${formatBps(summary.total_bps)}</strong></div><div><span>${t("traffic_protocols_packet_rate")}</span><strong>${formatBps(summary.total_pps)} pps</strong></div><div><span>${t("traffic_protocols_active_flows")}</span><strong>${fmtNum(summary.active_flows)}</strong></div><div><span>${t("traffic_protocols_top_protocol")}</span><strong>${escapeHtml(summary.top_protocol || "-")}</strong></div></div></section>` +
        `<section class='traffic-card traffic-timeseries-card'><h3>${t("traffic_protocols_timeseries")}</h3><div class='traffic-table-scroll traffic-timeseries-scroll'><table class='talker-table'><thead><tr><th>${t("traffic_protocols_time")}</th><th>UDP</th><th>TCP</th><th>ICMP</th></tr></thead><tbody>${timeseries}</tbody></table></div></section>` +
        `<section class='traffic-card traffic-protocol-card'><h3>${t("traffic_protocols_share")}</h3><div class='traffic-donut-wrap'><div class='traffic-donut' style='background:conic-gradient(${stops.join(",") || "#334155 0 100%"})'></div><div class='traffic-legend'>${legend}</div></div></section>` +
        `<section class='traffic-card traffic-applications-card'><h3>${t("traffic_protocols_applications")}</h3><div class='traffic-scroll-panel traffic-share-list'>${applications || trafficProtocolsEmptyHtml()}</div></section>` +
        `<section class='traffic-card traffic-endpoints-card'><h3>${t("traffic_protocols_top_sources")}</h3><div class='traffic-scroll-panel traffic-legend'>${endpoints(data?.top_sources || []) || trafficProtocolsEmptyHtml()}</div></section>` +
        `<section class='traffic-card traffic-endpoints-card'><h3>${t("traffic_protocols_top_destinations")}</h3><div class='traffic-scroll-panel traffic-legend'>${endpoints(data?.top_destinations || []) || trafficProtocolsEmptyHtml()}</div></section>` +
        `<section class='traffic-card traffic-talkers-card'><h3>${t("traffic_protocols_top_talkers")}</h3><div class='traffic-table-scroll'><table class='talker-table traffic-talkers-table'><thead><tr><th>${t("traffic_protocols_source")}</th><th>${t("traffic_protocols_destination")}</th><th>${t("traffic_protocols_protocol")}</th><th>${t("traffic_protocols_application")}</th><th>bps</th><th>pps</th><th>${t("traffic_protocols_tcp_flags")}</th><th>${t("traffic_protocols_in_if")}</th><th>${t("traffic_protocols_out_if")}</th></tr></thead><tbody>${rows}</tbody></table></div></section>`;
    box.querySelectorAll<HTMLButtonElement>("[data-window]").forEach((button) => button.addEventListener("click", () => {
        analyticsWindow = button.dataset.window || "60s";
        analyticsError = "";
        analyticsLoading = true;
        renderTrafficProtocols(null);
        refreshTrafficProtocols(true);
    }));
    box.querySelector<HTMLButtonElement>("#traffic-pause")?.addEventListener("click", () => {
        analyticsPaused = !analyticsPaused;
        scheduleAnalyticsPolling();
        renderTrafficProtocols(analyticsData);
        if (!analyticsPaused) refreshTrafficProtocols(true);
    });
    box.querySelector<HTMLSelectElement>("#traffic-refresh-interval")?.addEventListener("change", (event) => {
        const seconds = Number((event.target as HTMLSelectElement).value);
        if (!analyticsRefreshOptions.includes(seconds)) return;
        analyticsPollingMs = seconds * 1000;
        saveAnalyticsPollingMs(analyticsPollingMs);
        scheduleAnalyticsPolling();
        renderTrafficProtocols(data);
    });
    const nextFocus = focusedWindow
        ? Array.from(box.querySelectorAll<HTMLButtonElement>("[data-window]")).find(button => button.dataset.window === focusedWindow)
        : focusedId ? box.querySelector<HTMLElement>(`#${focusedId}`) : null;
    nextFocus?.focus({ preventScroll: true });
}

export function refreshTrafficProtocols(force = false): void {
    if ((!force && analyticsPaused) || document.visibilityState === "hidden") return;
    if (analyticsRequest && !force) return;
    analyticsRequest?.abort();
    const controller = new AbortController();
    analyticsRequest = controller;
    fetch(`/api/flow/analytics?window=${encodeURIComponent(analyticsWindow)}&limit=10`, { cache: "no-store", signal: controller.signal })
        .then(async (response) => {
            const body: unknown = await response.json();
            if (!body || typeof body !== "object") throw new Error("Invalid analytics response");
            const data = body as FlowAnalytics & { error?: string };
            if (!response.ok || data.error) throw new Error(data.error || `HTTP ${response.status}`);
            if (!Array.isArray(data.protocols) || !Array.isArray(data.top_talkers)) throw new Error("Invalid analytics response");
            return data;
        })
        .then((data) => {
            if (analyticsRequest !== controller) return;
            analyticsError = "";
            analyticsLoading = false;
            renderTrafficProtocols(data);
        })
        .catch((error: unknown) => {
            if (analyticsRequest !== controller) return;
            analyticsError = error instanceof Error ? error.message : String(error);
            analyticsLoading = false;
            renderTrafficProtocols(null);
        })
        .finally(() => {
            if (analyticsRequest === controller) analyticsRequest = null;
        });
}

function scheduleAnalyticsPolling(): void {
    if (analyticsTimer !== null) window.clearInterval(analyticsTimer);
    analyticsTimer = analyticsPaused ? null : window.setInterval(refreshTrafficProtocols, analyticsPollingMs);
}

function counterClass(delta: number, spikeThreshold: number): string {
    if (delta >= spikeThreshold) return "crit";
    if (delta > 0) return "warn";
    return "none";
}

function formatCounter(total: unknown, delta: unknown): string {
    const numericDelta = Number(delta || 0);
    const totalText = `<span class='counter-total'>${fmtNum(total)}</span>`;
    if (!numericDelta) return totalText;
    return `${totalText}<span class='counter-delta ${counterClass(numericDelta, window.TRACEPULSE_SPIKE_THRESHOLD || 10)}'> (+${fmtNum(numericDelta)})</span>`;
}

function formatLateCollisions(total: unknown, delta: unknown): string {
    const numericDelta = Number(delta || 0);
    const totalText = `<span class='counter-total'>${fmtNum(total)}</span>`;
    if (!numericDelta) return totalText;
    return `${totalText}<span class='counter-delta duplex'> (+${fmtNum(numericDelta)})</span>`;
}

let activeErrorPopover: { trigger: HTMLElement; popup: HTMLElement } | undefined;
let dismissedErrorPopoverTrigger: HTMLElement | undefined;
let errorPopoverTimer: number | undefined;
let errorPopoverSequence = 0;

function closeErrorPopover(): void {
    window.clearTimeout(errorPopoverTimer);
    if (!activeErrorPopover) return;
    const { trigger, popup } = activeErrorPopover;
    if (typeof popup.hidePopover === "function" && popup.matches(":popover-open")) popup.hidePopover();
    popup.classList.remove("is-open");
    popup.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    trigger.classList.remove("flip");
    if (trigger.isConnected) trigger.append(popup); else popup.remove();
    activeErrorPopover = undefined;
}

function positionErrorPopover(): void {
    if (!activeErrorPopover) return;
    const { trigger, popup } = activeErrorPopover;
    const bounds = trigger.getBoundingClientRect();
    const scrollRegion = trigger.closest(".table-scroll")?.getBoundingClientRect();
    if (!trigger.isConnected || bounds.bottom < 0 || bounds.top > window.innerHeight || (scrollRegion && (bounds.bottom <= scrollRegion.top || bounds.top >= scrollRegion.bottom || bounds.right <= scrollRegion.left || bounds.left >= scrollRegion.right))) {
        closeErrorPopover();
        return;
    }
    const margin = 8, gap = 6;
    popup.style.maxHeight = `${Math.max(0, window.innerHeight - margin * 2)}px`;
    const naturalHeight = popup.getBoundingClientRect().height;
    const below = window.innerHeight - bounds.bottom - gap - margin;
    const above = bounds.top - gap - margin;
    const row = trigger.closest("tr");
    const lastRows = row?.closest("tbody")?.rows;
    const preferAbove = row && lastRows && row.sectionRowIndex >= lastRows.length - 2
        && above >= Math.min(naturalHeight, 120);
    const openBelow = !preferAbove && (naturalHeight <= below || below >= above);
    trigger.classList.toggle("flip", !openBelow);
    popup.style.maxHeight = `${Math.max(1, openBelow ? below : above)}px`;
    const size = popup.getBoundingClientRect();
    const top = openBelow ? bounds.bottom + gap : bounds.top - size.height - gap;
    popup.style.left = `${Math.max(margin, Math.min(bounds.left, window.innerWidth - size.width - margin))}px`;
    popup.style.top = `${Math.max(margin, Math.min(top, window.innerHeight - size.height - margin))}px`;
}

function bindErrorPopovers(container: HTMLElement): void {
    container.querySelectorAll<HTMLElement>(".err-cell").forEach(trigger => {
        const popup = trigger.querySelector<HTMLElement>(".err-pop")!;
        popup.id = `interface-error-breakdown-${++errorPopoverSequence}`;
        trigger.setAttribute("aria-describedby", popup.id);
        const show = (): void => {
            window.clearTimeout(errorPopoverTimer);
            if (activeErrorPopover?.trigger === trigger) return;
            closeErrorPopover();
            document.body.append(popup);
            activeErrorPopover = { trigger, popup };
            popup.hidden = false;
            popup.classList.add("is-open");
            if (typeof popup.showPopover === "function") {
                popup.setAttribute("popover", "manual");
                popup.showPopover();
            }
            trigger.setAttribute("aria-expanded", "true");
            positionErrorPopover();
        };
        const leave = (event: MouseEvent): void => {
            const target = event.relatedTarget;
            if (target instanceof Node && (trigger.contains(target) || popup.contains(target))) return;
            errorPopoverTimer = window.setTimeout(() => {
                if (document.activeElement !== trigger && !trigger.matches(":hover") && !popup.matches(":hover")) closeErrorPopover();
            }, 120);
        };
        trigger.addEventListener("mouseenter", () => { if (dismissedErrorPopoverTrigger !== trigger) show(); });
        trigger.addEventListener("mousemove", () => {
            if (dismissedErrorPopoverTrigger !== trigger) return;
            dismissedErrorPopoverTrigger = undefined;
            show();
        });
        trigger.addEventListener("mouseleave", leave);
        trigger.addEventListener("focus", show);
        trigger.addEventListener("blur", closeErrorPopover);
        trigger.addEventListener("click", show);
        trigger.addEventListener("keydown", event => {
            if (event.key === "Enter" || event.key === " ") { event.preventDefault(); show(); }
        });
        popup.addEventListener("mouseenter", () => window.clearTimeout(errorPopoverTimer));
        popup.addEventListener("mouseleave", leave);
    });
}

window.addEventListener("scroll", event => {
    if (event.target instanceof Node && activeErrorPopover?.popup.contains(event.target)) return;
    positionErrorPopover();
}, true);
window.addEventListener("resize", closeErrorPopover);
document.addEventListener("keydown", event => {
    if (event.key !== "Escape") return;
    dismissedErrorPopoverTrigger = activeErrorPopover?.trigger;
    closeErrorPopover();
});
document.addEventListener("pointerdown", event => {
    if (event.target instanceof Node && activeErrorPopover && !activeErrorPopover.trigger.contains(event.target) && !activeErrorPopover.popup.contains(event.target)) closeErrorPopover();
});

function errorBreakdownPopoverHtml(errorBreakdown: ErrorBreakdown = {}, metrics: InterfaceMetrics = {}): string {
    return "<div class='err-pop' role='tooltip' hidden>" +
        `<div class='err-pop-title'>${t("error_breakdown_hover_title")}</div>` +
        `<div class='err-pop-row'><span class='n'>${t("in_errors")}</span><span class='v'>+${fmtNum(metrics.in_errors_delta)}</span></div>` +
        `<div class='err-pop-row'><span class='n'>${t("out_errors")}</span><span class='v'>+${fmtNum(metrics.out_errors_delta)}</span></div>` +
        `<div class='err-pop-row'><span class='n'>${t("in_discards")}</span><span class='v'>+${fmtNum(metrics.in_discards_delta)}</span></div>` +
        `<div class='err-pop-row'><span class='n'>${t("out_discards")}</span><span class='v'>+${fmtNum(metrics.out_discards_delta)}</span></div>` +
        `<div class='err-pop-row'><span class='n'>${t("late_collisions")}</span><span class='v'>+${fmtNum(metrics.late_collisions_delta)}</span></div>` +
        `<div class='err-pop-divider'></div>` +
        `<div class='err-pop-row'><span class='n'>${t("error_breakdown_fcs_errors")}</span><span class='v'>+${fmtNum(errorBreakdown.fcs_errors_delta)}</span></div>` +
        `<div class='err-pop-row'><span class='n'>${t("error_breakdown_alignment_errors")}</span><span class='v'>+${fmtNum(errorBreakdown.alignment_errors_delta)}</span></div>` +
        `<div class='err-pop-row'><span class='n'>${t("error_breakdown_frame_too_longs")}</span><span class='v'>+${fmtNum(errorBreakdown.frame_too_longs_delta)}</span></div>` +
        `<div class='err-pop-row'><span class='n'>${t("error_breakdown_internal_mac_receive_errors")}</span><span class='v'>+${fmtNum(errorBreakdown.internal_mac_receive_errors_delta)}</span></div>` +
        "</div>";
}

function formatCounterWithBreakdown(total: unknown, delta: unknown, errorBreakdown?: ErrorBreakdown, metrics?: InterfaceMetrics): string {
    return `<span class='err-cell' tabindex='0' role='button' aria-expanded='false' aria-label='${escapeHtml(t("error_breakdown_hover_title"))}'>${formatCounter(total, delta)}${errorBreakdownPopoverHtml(errorBreakdown, metrics)}</span>`;
}

function diagnosticBadge(status: string | undefined): string {
    const diagnostics = {
        healthy: { className: "healthy", translation: "diagnostic_healthy" },
        l1_error: { className: "l1_error", translation: "diagnostic_l1_error" },
        duplex_mismatch: { className: "duplex_mismatch", translation: "diagnostic_duplex_mismatch" },
        congestion: { className: "congestion", translation: "diagnostic_congestion" },
        down: { className: "down", translation: "diagnostic_down" },
    } as const;
    const diagnostic = status === undefined
        ? diagnostics.healthy
        : Object.prototype.hasOwnProperty.call(diagnostics, status)
            ? diagnostics[status as keyof typeof diagnostics]
            : diagnostics.down;
    return `<span class='diagnostic-badge ${diagnostic.className}'>${escapeHtml(t(diagnostic.translation))}</span>`;
}

export function renderInterfaces(ifaces: DeviceInterface[] = []): void {
    const tbody = document.getElementById("if-tbody");
    if (!tbody) return;
    closeErrorPopover();
    if (ifaces.length === 0) {
        tbody.innerHTML = `<tr><td colspan=14 class=no-data>${t("no_interface_data")}</td></tr>`;
        return;
    }
    const spikeThreshold = window.TRACEPULSE_SPIKE_THRESHOLD || 10;
    const copy = portAlertCopy[document.documentElement.lang === "ja" ? "ja" : "en"];
    const heading = document.querySelector<HTMLElement>("[data-port-alert-heading]");
    if (heading) heading.textContent = copy.heading;
    tbody.innerHTML = ifaces
        .map(iface => {
            const metrics = iface.metrics || {};
            const port = iface.port_alert;
            const importantDown = (port?.link_down_alert_enabled || port?.topology_link) &&
                port.if_admin_status === 1 && port.if_oper_status === 2;
            const linkClass = importantDown ? "status-critical" : interfaceStatusClass(iface.link_status);
            const errorDelta = Math.max(metrics.in_errors_delta || 0, metrics.out_errors_delta || 0);
            const discardDelta = Math.max(metrics.in_discards_delta || 0, metrics.out_discards_delta || 0);
            const rowClass = importantDown || errorDelta >= spikeThreshold || discardDelta >= spikeThreshold ? " row-crit" : errorDelta > 0 || discardDelta > 0 ? " row-warn" : "";
            const predictiveStatus = iface.predictive_status;
            const predictiveBadge = predictiveStatus && (predictiveStatus.dom_warning || predictiveStatus.trend_warning) ? "<span class='pred-badge'>[PRED]</span>" : "";
            return `<tr class='${rowClass.trim()}'>` +
                `<td>${iface.if_index}</td>` +
                `<td>${escapeHtml(iface.if_name)}${predictiveBadge}</td>` +
                `<td><span class=${linkClass}>${escapeHtml(iface.link_status)}</span></td>` +
                `<td>${diagnosticBadge(iface.health_status)}</td>` +
                `<td>${formatCounterWithBreakdown(metrics.in_errors, metrics.in_errors_delta, iface.error_breakdown, metrics)}</td>` +
                `<td>${formatCounterWithBreakdown(metrics.out_errors, metrics.out_errors_delta, iface.error_breakdown, metrics)}</td>` +
                `<td>${formatCounter(metrics.in_discards, metrics.in_discards_delta)}</td>` +
                `<td>${formatCounter(metrics.out_discards, metrics.out_discards_delta)}</td>` +
                `<td>${formatLateCollisions(metrics.late_collisions, metrics.late_collisions_delta)}</td>` +
                `<td>${Number(metrics.bandwidth_utilization || 0).toFixed(1)}%</td>` +
                `<td>${opticalPowerHtml(iface.tx_power_dbm)}</td>` +
                `<td>${opticalPowerHtml(iface.rx_power_dbm === undefined ? predictiveStatus?.rx_optical_power_dbm : iface.rx_power_dbm)}</td>` +
                `<td>${fmtTime(iface.sampled_at)}</td>` +
                `<td><button type='button' class='btn port-alert-toggle' data-if-index='${iface.if_index}' aria-label='${escapeHtml(copy.toggle + " " + (iface.if_name || iface.if_index))}' aria-pressed='${port?.link_down_alert_enabled === true}' ${document.body.dataset.role && document.body.dataset.role !== "admin" ? "disabled" : ""}>${port?.link_down_alert_enabled ? copy.on : copy.off}</button>${port?.topology_link ? `<span class='port-alert-auto'> ${copy.auto}</span>` : ""}</td>` +
                "</tr>";
        })
        .join("");
    bindErrorPopovers(tbody);
    tbody.querySelectorAll<HTMLButtonElement>(".port-alert-toggle").forEach(button => {
        button.onclick = async () => {
            const iface = ifaces.find(item => item.if_index === Number(button.dataset.ifIndex));
            const deviceId = lastDeviceDetail?.id;
            if (!iface || !deviceId) return;
            button.disabled = true;
            const error = document.getElementById("port-alert-error");
            if (error) error.textContent = "";
            try {
                const response = await fetch(`/api/devices/${deviceId}/interfaces/${iface.if_index}/alert`, {
                    method: "PUT", headers: { "Content-Type": "application/json", ...window.tracepulseRequestHeaders?.() },
                    body: JSON.stringify({ link_down_alert_enabled: !iface.port_alert?.link_down_alert_enabled }),
                });
                const data = await response.json() as PortAlertState & { error?: string };
                if (!response.ok || data.error) throw new Error(data.error || `HTTP ${response.status}`);
                iface.port_alert = data;
                renderInterfaces(ifaces);
            } catch (reason) {
                if (error) error.textContent = `${copy.failed}: ${String(reason)}`;
                button.disabled = false;
            }
        };
    });
}

window.addEventListener("tracepulse-role-change", () => { if (lastDeviceDetail) renderInterfaces(lastDeviceDetail.interfaces || []); });
window.addEventListener("tracepulse-language-change", () => { if (lastDeviceDetail) { renderInterfaces(lastDeviceDetail.interfaces || []); renderSnmpProfile(lastDeviceDetail); } });

function opticalPowerHtml(value?: number | null): string {
    if (typeof value !== "number" || !Number.isFinite(value)) return "N/A";
    return `<span class="${value <= -20 ? "status-warning" : ""}">${value.toFixed(1)} dBm</span>`;
}

export function renderHardwareStatus(sensors: HardwareSensor[] = []): void {
    const box = document.getElementById("hardware-status");
    if (!box) return;
    const visible = sensors.filter((sensor) => {
        const type = (sensor.sensor_type || "").toLowerCase();
        const hasValue = sensor.value !== null && sensor.value !== undefined || sensor.status !== null && sensor.status !== undefined;
        return (type === "temperature" || type === "power" || type === "fan") && hasValue;
    });
    if (visible.length === 0) {
        box.innerHTML = "<span class=no-data>No Sensors Detected</span>";
        return;
    }
    box.innerHTML = visible
        .map((sensor) => {
            const cls = sensor.is_alarm || sensor.status_kind === "critical" ? "hardware-card crit" : sensor.status_kind === "warning" ? "hardware-card warn" : sensor.status_kind === "normal" ? "hardware-card" : sensor.status !== null && sensor.status !== undefined && sensor.status !== 0 ? "hardware-card warn" : "hardware-card";
            const label = sensor.name || (sensor.source === "entity-physical" ? `component ${sensor.index}` : `sensor ${sensor.index}`);
            const displayValue = sensor.status_text
                ? sensor.status_text
                : sensor.value !== null && sensor.value !== undefined
                    ? `${sensor.value}${sensor.unit ? ` ${sensor.unit}` : ""}`
                    : sensor.status !== null && sensor.status !== undefined
                        ? sensor.status
                        : "N/A";
            const hasNumericValue = sensor.value !== null && sensor.value !== undefined;
            const stateClass = sensor.status_text || !hasNumericValue
                ? cls.endsWith("crit") ? "status-critical" : cls.endsWith("warn") ? "status-warning" : sensor.status_kind === "normal" ? "status-online" : "status-unknown"
                : "";
            return `<div class='${cls}'><div class='label'>${escapeHtml(label)}</div><div class='value ${stateClass}'>${escapeHtml(displayValue)}</div></div>`;
        })
        .join("");
}

export function renderTemplateMetrics(metrics: TemplateMetric[] = [], error?: string | null): void {
    const box = document.getElementById("template-metrics");
    if (!box) return;
    if (error) {
        box.innerHTML = `<span class='no-data' role='alert'>${escapeHtml(error)}</span>`;
        return;
    }
    if (metrics.length === 0) {
        box.innerHTML = `<span class='no-data'>${t("template_metrics_empty")}</span>`;
        return;
    }
    box.innerHTML = metrics.map((metric) => {
        const value = metric.value === null ? "N/A" : `${metric.value_text ?? metric.value} ${metric.unit}`.trim();
        const note = metric.error ? `<div role='alert'>${escapeHtml(metric.error)}</div>` : "";
        return `<div class='hardware-card' data-metric-key='${escapeHtml(metric.key)}'>` +
            `<div class='label'>${escapeHtml(metric.label)}</div>` +
            `<div class='value'>${escapeHtml(value)}</div>${note}</div>`;
    }).join("");
}

export function renderErrorBreakdownCard(ifaces: DeviceInterface[] = []): void {
    const box = document.getElementById("error-breakdown");
    if (!box) return;
    if (ifaces.length === 0) {
        box.innerHTML = `<p class='no-data'>${t("error_breakdown_no_data")}</p>`;
        return;
    }

    if (errorBreakdownSelectedIf === null || !ifaces.some((iface) => iface.if_index === errorBreakdownSelectedIf)) {
        errorBreakdownSelectedIf = ifaces[0].if_index;
    }

    const options = ifaces
        .map((iface) => {
            const selected = iface.if_index === errorBreakdownSelectedIf ? " selected" : "";
            return `<option value='${iface.if_index}'${selected}>${escapeHtml(iface.if_name || `if-${iface.if_index}`)} (if-${iface.if_index})</option>`;
        })
        .join("");

    const selected = ifaces.find((iface) => iface.if_index === errorBreakdownSelectedIf) || ifaces[0];
    const eb = selected.error_breakdown || {};
    const fcs = eb.fcs_errors_delta || 0;
    const align = eb.alignment_errors_delta || 0;
    const toolong = eb.frame_too_longs_delta || 0;
    const macrx = eb.internal_mac_receive_errors_delta || 0;
    const total = fcs + align + toolong + macrx;
    const pct = (value: number) => total > 0 ? value / total * 100 : 0;

    const bar =
        "<div class='breakdown-bar'>" +
        `<div class='breakdown-bar-seg fcs' style='width:${pct(fcs)}%'></div>` +
        `<div class='breakdown-bar-seg alignment' style='width:${pct(align)}%'></div>` +
        `<div class='breakdown-bar-seg frametoolong' style='width:${pct(toolong)}%'></div>` +
        `<div class='breakdown-bar-seg macreceive' style='width:${pct(macrx)}%'></div>` +
        "</div>";

    const legend =
        "<div class='breakdown-legend'>" +
        `<span><span class='swatch' style='background:#f87171'></span>${t("error_breakdown_fcs_errors")}</span>` +
        `<span><span class='swatch' style='background:#fbbf24'></span>${t("error_breakdown_alignment_errors")}</span>` +
        `<span><span class='swatch' style='background:#a78bfa'></span>${t("error_breakdown_frame_too_longs")}</span>` +
        `<span><span class='swatch' style='background:#38bdf8'></span>${t("error_breakdown_internal_mac_receive_errors")}</span>` +
        "</div>";

    const table =
        "<table class='breakdown-table'><thead><tr>" +
        `<th>${t("error_breakdown_fcs_errors")}</th>` +
        `<th>${t("error_breakdown_alignment_errors")}</th>` +
        `<th>${t("error_breakdown_frame_too_longs")}</th>` +
        `<th>${t("error_breakdown_internal_mac_receive_errors")}</th>` +
        "</tr></thead><tbody><tr>" +
        `<td>${fmtNum(eb.fcs_errors)} <span class='counter-delta warn'>(+${fmtNum(fcs)})</span></td>` +
        `<td>${fmtNum(eb.alignment_errors)} <span class='counter-delta warn'>(+${fmtNum(align)})</span></td>` +
        `<td>${fmtNum(eb.frame_too_longs)} <span class='counter-delta warn'>(+${fmtNum(toolong)})</span></td>` +
        `<td>${fmtNum(eb.internal_mac_receive_errors)} <span class='counter-delta warn'>(+${fmtNum(macrx)})</span></td>` +
        "</tr></tbody></table>";

    box.innerHTML =
        `<div class='error-breakdown-select'><label for='error-breakdown-if'>${t("error_breakdown_select_hint")}</label>` +
        `<select id='error-breakdown-if' onchange='onErrorBreakdownIfaceChange(this.value)'>${options}</select></div>` +
        bar + legend + table;
}

export function onErrorBreakdownIfaceChange(value: string): void {
    errorBreakdownSelectedIf = parseInt(value, 10);
    if (window.LAST_DEVICE_DETAIL) renderErrorBreakdownCard(window.LAST_DEVICE_DETAIL.interfaces || []);
}

export function renderSpikes(spikes: InterfaceSpike[] = []): void {
    const tbody = document.getElementById("spike-tbody");
    if (!tbody) return;
    if (spikes.length === 0) {
        tbody.innerHTML = `<tr><td colspan=8 class=no-data>${t("no_interface_spikes")}</td></tr>`;
        return;
    }
    tbody.innerHTML = spikes
        .map((spike) => {
            const linkClass = interfaceStatusClass(spike.link_status);
            return "<tr>" +
                `<td>${fmtTime(spike.latest_sampled_at)}</td>` +
                `<td>${escapeHtml(spike.if_name)} (if-${spike.if_index || 0})</td>` +
                `<td><span class=${linkClass}>${escapeHtml(spike.link_status)}</span></td>` +
                `<td>${fmtNum(spike.in_errors_delta)}</td>` +
                `<td>${fmtNum(spike.out_errors_delta)}</td>` +
                `<td>${fmtNum(spike.in_discards_delta)}</td>` +
                `<td>${fmtNum(spike.out_discards_delta)}</td>` +
                `<td>${fmtNum(spike.total_delta)}</td>` +
                "</tr>";
        })
        .join("");
}

export function renderAlerts(alerts: AlertRow[] = []): void {
    const tbody = document.getElementById("alert-tbody");
    if (!tbody) return;
    if (alerts.length === 0) {
        tbody.innerHTML = `<tr><td colspan=5 class=no-data>${t("no_alerts")}</td></tr>`;
        return;
    }
    const severityClasses: Record<string, string> = { warning: "sev-warning", critical: "sev-critical", info: "sev-info" };
    tbody.innerHTML = alerts
        .map((alert) => {
            const severity = alert.severity || "";
            const severityClass = severityClasses[severity] || "";
            const iface = alert.interface || "-";
            return `<tr><td>${fmtTime(alert.at)}</td><td>${escapeHtml(iface)}</td><td>${escapeHtml(alert.type)}</td><td><span class=${severityClass}>${escapeHtml(severity)}</span></td><td>${escapeHtml(alert.details)}</td></tr>`;
        })
        .join("");
}

function formatAxisValue(value: number, yLabel: string): string {
    if (yLabel === "bytes") {
        const units = ["B", "KB", "MB", "GB", "TB"];
        let displayValue = value;
        let index = 0;
        while (displayValue >= 1024 && index + 1 < units.length) {
            displayValue /= 1024;
            index++;
        }
        return `${index === 0 ? Math.round(displayValue) : displayValue.toFixed(1)} ${units[index]}`;
    }
    if (yLabel === "%") {
        if (value < 1) return value.toFixed(2);
        if (value < 10) return value.toFixed(1);
    }
    return Math.round(value).toString();
}

export function sparkline(svgId: string, series: ChartSeries[], yLabel: string): void {
    const svg = document.getElementById(svgId) as SVGElement | null;
    if (!svg) return;
    const rect = svg.getBoundingClientRect();
    const width = Math.max(200, Math.round(rect.width) || 800);
    const height = Math.max(80, Math.round(rect.height) || 160);
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
    const fontSize = width < 420 ? 8 : 9;
    const paddingLeft = width < 420 ? 30 : 40;
    const paddingRight = 8;
    const paddingTop = 8;
    const paddingBottom = 20;
    const chartWidth = width - paddingLeft - paddingRight;
    const chartHeight = height - paddingTop - paddingBottom;

    const allPoints = series.flatMap((item) => (item.points || []).filter((point) => point && point.v !== null && point.v !== undefined && !Number.isNaN(point.v)));
    if (allPoints.length === 0) {
        svg.classList.add("chart-empty");
        svg.innerHTML = `<text x='${width / 2}' y='${height / 2}' text-anchor='middle' fill='#64748b' font-size='13'>N/A</text>`;
        return;
    }
    svg.classList.remove("chart-empty");

    const times = allPoints.map((point) => parseTracePulseTime(point.t).getTime());
    const values = allPoints.map((point) => point.v);
    let timeMin = Math.min(...times);
    let timeMax = Math.max(...times);
    const valueMin = 0;
    const valueMax = yLabel === "%" ? 100 : Math.max(...values) * 1.15 || 1;
    if (timeMin === timeMax) {
        timeMin -= 30_000;
        timeMax += 30_000;
    }

    const tx = (time: string) => paddingLeft + (parseTracePulseTime(time).getTime() - timeMin) / (timeMax - timeMin) * chartWidth;
    const ty = (value: number) => paddingTop + chartHeight - (value - valueMin) / (valueMax - valueMin) * chartHeight;
    let output = "";

    for (let index = 0; index <= 4; index++) {
        const gridY = paddingTop + index * chartHeight / 4;
        const gridValue = (valueMax - valueMin) * (1 - index / 4) + valueMin;
        output += `<line x1='${paddingLeft}' y1='${gridY}' x2='${width - paddingRight}' y2='${gridY}' stroke='#1e293b' stroke-width='1'/>`;
        output += `<text x='${paddingLeft - 4}' y='${gridY + 4}' text-anchor='end' fill='#64748b' font-size='${fontSize}'>${formatAxisValue(gridValue, yLabel)}</text>`;
    }

    for (let index = 0; index <= 3; index++) {
        const labelTime = timeMin + (timeMax - timeMin) * index / 3;
        const x = paddingLeft + (labelTime - timeMin) / (timeMax - timeMin) * chartWidth;
        let anchor = "middle";
        let labelX = x;
        if (index === 0) {
            anchor = "start";
            labelX = paddingLeft + 2;
        } else if (index === 3) {
            anchor = "end";
            labelX = width - paddingRight - 2;
        }
        output += `<text x='${labelX}' y='${height - 4}' text-anchor='${anchor}' fill='#475569' font-size='${fontSize}'>${formatTracePulseClock(new Date(labelTime))}</text>`;
    }

    series.forEach((item) => {
        if (item.points.length === 0) return;
        if (item.points.length === 1) {
            const point = item.points[0];
            output += `<circle cx='${tx(point.t).toFixed(1)}' cy='${ty(point.v).toFixed(1)}' r='2.5' fill='${item.color}'/>`;
            return;
        }
        const path = item.points.map((point, index) => `${index === 0 ? "M" : "L"}${tx(point.t).toFixed(1)} ${ty(point.v).toFixed(1)}`).join(" ");
        output += `<path d='${path}' fill='none' stroke='${item.color}' stroke-width='1.5' stroke-linejoin='round'/>`;
    });
    svg.innerHTML = output;
}

function interfaceLabel(ifIndex: number): string {
    return window.IFACE_LABELS?.[String(ifIndex)] || `if-${ifIndex}`;
}

export function renderBwChart(ifSeries: InterfaceSeries[] = []): void {
    const legend = document.getElementById("bw-legend");
    if (legend) legend.innerHTML = "";
    const ordered = [...ifSeries].sort((a, b) => a.if_index - b.if_index);
    const filtered = ordered.filter((series) => window.isInterfaceSelected?.(series.if_index));
    const chartSeries = filtered.map((series, index) => {
        const color = chartColors[index % chartColors.length];
        const label = interfaceLabel(series.if_index);
        if (legend) legend.innerHTML += `<span style='color:${color};margin-right:.5rem'>&#9632; ${escapeHtml(label)}</span>`;
        return { label, color, points: series.points.map((point) => ({ t: point.t, v: point.bw || 0 })) };
    });
    sparkline("bw-chart", chartSeries, "%");
}

export function renderErrChart(ifSeries: InterfaceSeries[] = []): void {
    const legend = document.getElementById("err-legend");
    if (legend) legend.innerHTML = "";
    const ordered = [...ifSeries].sort((a, b) => a.if_index - b.if_index);
    const chartSeries: ChartSeries[] = [];
    ordered.filter((series) => window.isInterfaceSelected?.(series.if_index)).forEach((series, index) => {
        const color = chartColors[index % chartColors.length];
        const label = interfaceLabel(series.if_index);
        if (legend && index < 4) legend.innerHTML += `<span style='color:${color};margin-right:.5rem'>&#9632; ${escapeHtml(label)}</span>`;
        chartSeries.push({
            label: `${label} in_err`,
            color,
            points: series.points.map((point) => ({ t: point.t, v: (point.in_err || 0) + (point.in_dis || 0) })),
        });
    });
    sparkline("err-chart", chartSeries, "count");
}

export function renderCpuChart(metrics: SystemMetric[] = []): void {
    sparkline("cpu-chart", [{
        label: "CPU %",
        color: "#38bdf8",
        points: metrics.filter((metric) => metric.cpu !== null && metric.cpu !== undefined && metric.cpu >= 0).map((metric) => ({ t: metric.t, v: metric.cpu || 0 })),
    }], "%");
}

export function renderMemoryChart(metrics: SystemMetric[] = []): void {
    const memSeries: ChartSeries = { label: "Memory Usage (%)", color: "#a78bfa", points: [] };
    metrics.forEach((metric) => {
        if (metric && metric.memory !== null && metric.memory !== undefined && !Number.isNaN(metric.memory)) {
            memSeries.points.push({ t: metric.t, v: metric.memory });
        }
    });

    if (memSeries.points.length === 0 && metrics.length > 0) {
        const maxBytes = metrics.reduce((max, metric) => metric.memory_bytes && metric.memory_bytes > max ? metric.memory_bytes : max, 0);
        if (maxBytes > 0) {
            metrics.forEach((metric) => {
                if (metric.memory_bytes !== null && metric.memory_bytes !== undefined && metric.memory_bytes > 0) {
                    memSeries.points.push({ t: metric.t, v: Math.round(metric.memory_bytes / maxBytes * 100) });
                }
            });
        }
    }

    sparkline("memory-chart", [memSeries], "%");
}

export function renderSysChart(metrics: SystemMetric[] = []): void {
    renderCpuChart(metrics);
    renderMemoryChart(metrics);
}

function renderHeader(device: DeviceDetail): void {
    const title = document.getElementById("dev-title");
    if (title) {
        title.textContent = device.display_name?.trim() || device.name?.trim() || "-";
        title.title = title.textContent;
        let metadata = document.getElementById("device-identity");
        if (!metadata) {
            metadata = document.createElement("div");
            metadata.id = "device-identity";
            title.parentElement!.after(metadata);
        }
        const alias = device.display_name?.trim() || "";
        metadata.innerHTML = `<div id="device-identity-meta">
            <div class="device-meta-item device-meta-ip"><span class="device-meta-label">${escapeHtml(t("ip_address"))}</span><div class="device-meta-ip-scroll" role="region" aria-label="${escapeHtml(t("ip_address"))}" tabindex="0"><span class="device-meta-ip-value">${escapeHtml(device.ip || "-")}</span></div></div>
            <div class="device-meta-item"><span class="device-meta-label">${escapeHtml(t("device_name_label"))}</span><span id="device-meta-name" class="device-meta-value${alias ? "" : " is-unset"}">${escapeHtml(alias || t("not_set"))}</span></div>
            <div class="device-meta-item"><span class="device-meta-label">${escapeHtml(t("host_name_label"))}</span><span id="device-meta-host" class="device-meta-value">${escapeHtml(device.name || "-")}</span></div>
            </div><div class="device-identity-actions">
            <button type="button" id="edit-device-metadata">${escapeHtml(metadataText("edit"))}</button>
            <div class="device-tags">${(device.tags || []).map((tag) => `<span class="device-tag">${escapeHtml(tag)}</span>`).join("")}</div></div>`;
        metadata.querySelector<HTMLButtonElement>("button")!.onclick = () => {
            if (lastDeviceDetail) editDeviceMetadata(lastDeviceDetail, updated => {
                if (updated && lastDeviceDetail) {
                    lastDeviceDetail = { ...lastDeviceDetail, ...updated };
                    window.LAST_DEVICE_DETAIL = lastDeviceDetail;
                    renderHeader(lastDeviceDetail);
                } else {
                    loadDeviceDetail();
                }
            });
        };
    }
    const status = document.getElementById("dev-status");
    if (status) {
        const classMap: Record<string, string> = { online: "status-online", offline: "status-offline", warning: "status-warning", critical: "status-critical" };
        status.className = classMap[device.status || ""] || "status-unknown";
        status.textContent = device.status || "unknown";
    }
    document.title = `TracePulse - ${deviceLabel(device) || "Device"}`;
}

function updateLastRefreshed(): void {
    if (refreshText) {
        refreshText.textContent = `${t("device_auto_refresh").replace("{seconds}", String(deviceRefreshSeconds))} • ${t("updated")}: ${formatTracePulseClock(new Date())}`;
    }
}

function scheduleDeviceRefresh(): void {
    if (deviceRefreshTimer !== null) window.clearInterval(deviceRefreshTimer);
    deviceRefreshTimer = window.setInterval(loadDeviceDetail, deviceRefreshSeconds * 1000);
}

export function renderDetail(device: DeviceDetail): void {
    lastDeviceDetail = device;
    window.LAST_DEVICE_DETAIL = device;
    renderHeader(device);
    renderSnmpProfile(device);
    const ifaces = device.interfaces || [];
    window.IFACE_LABELS = {};
    ifaces.forEach((iface) => {
        window.IFACE_LABELS![String(iface.if_index)] = iface.if_name || `if-${iface.if_index}`;
    });
    syncSelectedInterfaces(ifaces);
    renderInterfaceSelection(ifaces);
    renderInterfaces(ifaces);
    renderErrorBreakdownCard(ifaces);
    refreshTrafficProtocols();
    renderMonitoringCharts();
    renderHardwareStatus(device.hardware_sensors || []);
    renderTemplateMetrics(device.template_metrics || [], device.template_metrics_error);
    renderSpikes(device.spikes || []);
    renderAlerts(device.alerts || []);
    updateLastRefreshed();
}

let deviceDetailLoading = false;
let refreshAfterProbe = false;

export function loadDeviceDetail(): void {
    if (deviceDetailLoading) return;
    const refreshing = lastDeviceDetail !== null;
    deviceDetailLoading = true;
    const stopProgress = showRefreshIndicator();
    Promise.all([
        fetch("/api/settings", { cache: "no-store" }).then((response) => response.json() as Promise<SettingsResponse>).catch(() => null),
        fetch(`/api/device/${encodeURIComponent(window.DEVICE_IP || "")}`, { cache: "no-store" }).then((response) => {
            if (!response.ok) throw new Error(`HTTP ${response.status}`);
            return response.json() as Promise<DeviceDetail>;
        }),
    ])
        .then(([settings, device]) => {
            const configuredInterval = Number(settings?.polling?.interval_seconds);
            if (Number.isFinite(configuredInterval) && configuredInterval >= 5 && configuredInterval <= 600) {
                deviceRefreshSeconds = configuredInterval;
                scheduleDeviceRefresh();
            }
            if (settings?.display?.timezone) {
                try {
                    localStorage.setItem("tracepulse-timezone", settings.display.timezone);
                } catch {
                    // Ignore unavailable localStorage.
                }
            }
            if (settings?.alert && typeof settings.alert.spike_threshold === "number") {
                window.TRACEPULSE_SPIKE_THRESHOLD = settings.alert.spike_threshold;
            }
            if (device.error) {
                const title = document.getElementById("dev-title");
                if (title) title.textContent = device.error;
                return;
            }
            renderDetail(device);
            if (refreshing || !monitoringHistory) void loadMonitoringHistory();
        })
        .catch((error: unknown) => {
            const title = document.getElementById("dev-title");
            if (title) title.textContent = `Error: ${String(error)}`;
        })
        .finally(() => {
            if (!lastDeviceDetail) {
                const tbody = document.getElementById("if-tbody");
                if (tbody) tbody.innerHTML = `<tr><td colspan="14">${t("no_interface_data")}</td></tr>`;
            }
            if (!historyLoading) document.querySelectorAll(".chart-wrap.is-loading").forEach(element => element.classList.remove("is-loading"));
            stopProgress();
            deviceDetailLoading = false;
            if (refreshAfterProbe) { refreshAfterProbe = false; loadDeviceDetail(); }
        });
}

window.esc = escapeHtml;
window.fmtNum = fmtNum;
window.fmtTime = fmtTime;
window.formatBps = formatBps;
window.formatTracePulseClock = formatTracePulseClock;
window.formatTracePulseTime = formatTracePulseTime;
window.isInterfaceSelected = isInterfaceSelected;
window.loadDeviceDetail = loadDeviceDetail;
window.onErrorBreakdownIfaceChange = onErrorBreakdownIfaceChange;
window.parseTracePulseTime = parseTracePulseTime;
window.renderAlerts = renderAlerts;
window.renderBwChart = renderBwChart;
window.renderCpuChart = renderCpuChart;
window.renderErrChart = renderErrChart;
window.renderErrorBreakdownCard = renderErrorBreakdownCard;
window.renderHardwareStatus = renderHardwareStatus;
window.renderInterfaces = renderInterfaces;
window.renderDetail = renderDetail;
window.renderMemoryChart = renderMemoryChart;
window.renderSpikes = renderSpikes;
window.renderSysChart = renderSysChart;
window.renderTrafficProtocols = renderTrafficProtocols;
window.refreshTrafficProtocols = refreshTrafficProtocols;
window.selectAllInterfaces = selectAllInterfaces;
window.sparkline = sparkline;
window.toggleInterfaceSelection = toggleInterfaceSelection;
window.tracePulseTimeZone = tracePulseTimeZone;
window.applyPageLanguage = () => {
    initializeHistoryControls();
    if (lastDeviceDetail) {
        renderHeader(lastDeviceDetail);
        renderSnmpProfile(lastDeviceDetail);
    }
    updateLastRefreshed();
    if (analyticsPaused) renderTrafficProtocols(analyticsData);
    else refreshTrafficProtocols();
};

initializeHistoryControls();
void loadMonitoringHistory();
loadDeviceDetail();
scheduleDeviceRefresh();
scheduleAnalyticsPolling();
document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
        refreshTrafficProtocols();
        scheduleAnalyticsPolling();
    } else if (analyticsTimer !== null) {
        window.clearInterval(analyticsTimer);
        analyticsTimer = null;
    }
});
window.addEventListener("resize", () => {
    if (resizeTimer !== null) window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => {
        if (lastDeviceDetail) renderDetail(lastDeviceDetail);
    }, 200);
});
