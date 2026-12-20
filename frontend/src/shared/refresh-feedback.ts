type RefreshState = "idle" | "loading" | "success" | "error";

const css = `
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

export function createRefreshFeedback(button: HTMLButtonElement, onChange: () => void, iconOnly = false, announcements?: Partial<Record<Exclude<RefreshState, "idle">, () => string>>): {
    readonly pending: boolean;
    run: (action: () => Promise<boolean>) => Promise<void>;
    translate: () => void;
} {
    if (!document.getElementById("refresh-feedback-styles")) {
        const style = document.createElement("style"); style.id = "refresh-feedback-styles"; style.textContent = css; document.head.append(style);
    }
    button.querySelector(":scope > i, :scope > svg")?.remove();
    button.classList.add("refresh-feedback");
    if (iconOnly) button.dataset.refreshIconOnly = "";
    const icons = document.createElement("span"); icons.className = "refresh-feedback-icon"; icons.setAttribute("aria-hidden", "true");
    for (const [name, path] of [
        ["refresh", "M20 7v5h-5M4 17v-5h5M5.5 9a7 7 0 0 1 11.6-2L20 12M4 12l2.9 5a7 7 0 0 0 11.6-2"],
        ["success", "M5 12l4 4L19 6"],
        ["error", "M12 3 2 21h20L12 3zm0 6v5m0 3v1"],
    ]) {
        const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
        svg.setAttribute("viewBox", "0 0 24 24"); svg.setAttribute("fill", "none");
        svg.setAttribute("stroke", "currentColor"); svg.setAttribute("stroke-width", "2");
        svg.dataset.refreshIcon = name;
        const line = document.createElementNS("http://www.w3.org/2000/svg", "path"); line.setAttribute("d", path); svg.append(line); icons.append(svg);
    }
    button.prepend(icons);
    const live = document.createElement("span"); live.className = "refresh-feedback-live"; live.setAttribute("aria-live", "polite"); button.after(live);
    let state: RefreshState = "idle", timer: number | undefined;
    function translate(): void {
        const ja = localStorage.getItem("tracepulse-lang") === "ja";
        live.textContent = state !== "idle" && announcements?.[state] ? announcements[state]!()
            : state === "loading" ? ja ? "更新中" : "Refreshing" : state === "success" ? ja ? "更新完了" : "Updated" : state === "error" ? ja ? "更新に失敗しました" : "Refresh failed" : "";
    }
    function setState(next: RefreshState): void {
        state = next; button.dataset.refreshState = next; button.setAttribute("aria-busy", String(next === "loading")); translate(); onChange();
    }
    button.dataset.refreshState = state;
    return {
        get pending() { return state === "loading"; },
        translate,
        async run(action) {
            if (state === "loading") return;
            window.clearTimeout(timer);
            const started = performance.now(); setState("loading");
            let success = false;
            try { success = await action(); }
            finally {
                const remaining = Math.max(0, 400 - (performance.now() - started));
                if (remaining) await new Promise<void>(resolve => window.setTimeout(resolve, remaining));
                setState(success ? "success" : "error");
                if (success) timer = window.setTimeout(() => setState("idle"), 1500);
            }
        },
    };
}
