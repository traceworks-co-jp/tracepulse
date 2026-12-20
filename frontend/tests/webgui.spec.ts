import { expect, test, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

type DiscoveryReply = { status?: number; json?: unknown; abort?: boolean };
async function registrationFixture(page: Page) {
    const devices = Array.from({ length: 5 }, (_, index) => ({ ip: `198.51.100.${index + 201}`, name: `registration-${index + 1}`, status: "online" }));
    let scanDevices = devices;
    let scans = 0;
    let finish: ((reply: DiscoveryReply) => void) | undefined;
    const payloads: Array<Array<{ ip: string; name: string; community: string }>> = [];
    await page.route("**/api/discovery/scan", route => {
        scans++;
        return route.fulfill({ json: { job_id: `registration-${scans}`, total: scanDevices.length } });
    });
    await page.route("**/api/discovery/scan/registration-*", route => route.fulfill({ json: { status: "done", scanned: scanDevices.length, total: scanDevices.length, elapsed: 1, devices: scanDevices } }));
    await page.route("**/api/discovery/register", async route => {
        expect(route.request().headers()["x-request-extension"]).toBe("registration-extension");
        payloads.push(route.request().postDataJSON());
        const reply = await new Promise<DiscoveryReply>(resolve => { finish = resolve; });
        if (reply.abort) await route.abort("failed");
        else await route.fulfill({ status: reply.status ?? 200, json: reply.json });
    });
    await page.goto("/discovery");
    await page.evaluate(ip => { window.tracepulseRequestHeaders = () => ({ "X-Request-Extension": "registration-extension" }); window.DISCOVERY_EXISTING = new Set([ip]); }, devices[0].ip);
    const scan = async (next = devices, community = "scan-only-secret") => {
        scanDevices = next;
        await page.locator("#community").fill(community);
        await page.locator("#cidr").fill("198.51.100.192/28");
        await page.locator("#scan-btn").click();
        await expect(page.locator("#results-body tr")).toHaveCount(next.length);
        await expect(page.locator("#results-body tr").first()).toContainText(next[0].ip);
    };
    await scan();
    return { devices, payloads, scan, get scans() { return scans; }, reply: (reply: DiscoveryReply) => finish!(reply), row: (index: number) => page.locator("#results-body tr").filter({ hasText: devices[index].ip }) };
}

for (const [width, language, theme] of [[1280, "en", "light"], [1280, "ja", "dark"], [375, "en", "dark"], [375, "ja", "light"]] as const) {
    test(`discovery individual registration and partial bulk results at ${width} ${language} ${theme}`, async ({ page }) => {
        await page.setViewportSize({ width, height: 900 });
        await page.addInitScript(lang => { localStorage.setItem("tracepulse-onboarding-v1", "done"); localStorage.setItem("tracepulse-lang", lang); }, language);
        const setup = await registrationFixture(page);
        await page.locator("#theme-select").selectOption(theme);
        expect(setup.payloads).toHaveLength(0);
        await expect(setup.row(0).locator(".badge-registered")).toHaveText(language === "ja" ? "登録済み" : "Registered");
        await expect(setup.row(0).locator("input")).toBeDisabled();
        await expect(page.locator(".register-device")).toHaveCount(4);
        const rowHeight = await setup.row(1).evaluate(row => row.getBoundingClientRect().height);
        expect(rowHeight).toBeGreaterThanOrEqual(36);
        expect(rowHeight).toBeLessThanOrEqual(42);
        await expect(setup.row(1).locator(".discovery-ip")).toHaveText(setup.devices[1].ip);
        await expect(setup.row(1).locator(".discovery-status")).toHaveText(language === "ja" ? "正常" : "Online");
        await setup.row(1).locator(".register-device").focus();
        await expect(setup.row(1).locator(".register-device")).toHaveCSS("opacity", "1");
        await page.locator("#select-all").check();
        await page.locator("#community").fill("changed-after-scan-secret");
        const originalButton = await setup.row(1).locator(".register-device").elementHandle();
        await setup.row(1).locator(".register-device").click();
        await expect(setup.row(1).getByRole("progressbar")).toBeVisible();
        await expect(setup.row(1).getByRole("status")).toHaveText(language === "ja" ? "登録中…" : "Registering…");
        await expect(page.locator("#results-section .operation-progress").getByRole("status")).toHaveText(language === "ja" ? /経過 [1-9]\d*秒/ : /[1-9]\d*s elapsed/);
        await originalButton!.evaluate(button => button.dispatchEvent(new MouseEvent("click")));
        await page.locator("#register-btn").dispatchEvent("click");
        expect(setup.payloads).toHaveLength(1);
        expect(setup.payloads[0]).toEqual([{ ip: setup.devices[1].ip, name: setup.devices[1].name, community: "scan-only-secret" }]);
        setup.reply({ json: { registered: [setup.devices[1].ip], skipped: [], errors: [] } });
        await expect(setup.row(1).locator(".badge-registered")).toBeVisible();
        await expect(setup.row(1).locator("input")).not.toBeChecked();
        await expect(setup.row(1).locator("input")).toBeDisabled();
        await expect(page.locator("#select-count")).toContainText("3");
        await page.locator("#register-btn").click();
        await expect.poll(() => setup.payloads.length).toBe(2);
        expect(setup.payloads[1].map(device => device.ip)).toEqual(setup.devices.slice(2).map(device => device.ip));
        expect(setup.payloads[1].every(device => device.community === "scan-only-secret")).toBeTruthy();
        setup.reply({ json: { registered: [setup.devices[2].ip], skipped: [setup.devices[3].ip], errors: [`${setup.devices[4].ip}: Device registration limit reached; scan-only-secret internal-stack-marker`] } });
        await expect(page.locator("#results-body .badge-registered")).toHaveCount(4);
        await expect(setup.row(4).getByRole("alert")).toHaveText(language === "ja" ? "機器の登録上限に達しています。" : "The device registration limit has been reached.");
        await expect(setup.row(4).locator("input")).toBeChecked();
        await expect(setup.row(4).locator(".register-device")).toBeEnabled();
        await expect(page.locator("#select-count")).toContainText("1");
        for (const [reply, message] of [
            [{ status: 403, json: { error: "private-token internal-stack-marker" } }, language === "ja" ? "登録が許可されていません。権限とセッションを確認してください。" : "Registration is not permitted. Check your permissions and session."],
            [{ abort: true }, language === "ja" ? "サーバーに接続できませんでした。再試行してください。" : "Could not reach the server. Please retry."],
            [{ json: { registered: [], skipped: [], errors: [] } }, language === "ja" ? "登録に失敗しました。再試行してください。" : "Registration failed. Please retry."],
        ] as Array<[DiscoveryReply, string]>) {
            const before = setup.payloads.length;
            await setup.row(4).locator(".register-device").click();
            await expect.poll(() => setup.payloads.length).toBe(before + 1);
            setup.reply(reply);
            await expect(setup.row(4).getByRole("alert")).toHaveText(message);
            await expect(setup.row(4).locator(".register-device")).toBeEnabled();
        }
        await expect(page.locator("body")).not.toContainText("scan-only-secret");
        await expect(page.locator("body")).not.toContainText("internal-stack-marker");
        await expect(page.locator("body")).not.toContainText("private-token");
        if (width === 375) {
            expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBeTruthy();
            expect(await page.locator(".discovery-results-scroll").evaluate(element => element.scrollWidth > element.clientWidth)).toBeTruthy();
        }
        await setup.row(4).screenshot({ path: `test-results/discovery-row-register-${width}-${language}-${theme}.png` });
        await setup.row(4).locator(".register-device").click();
        await expect.poll(() => setup.payloads.length).toBe(6);
        setup.reply({ json: { registered: [], skipped: [setup.devices[4].ip], errors: [] } });
        await expect(page.locator("#results-body .badge-registered")).toHaveCount(5);
        await expect(page.locator("#select-all")).toBeDisabled();
        await expect(page.locator("#select-all")).not.toBeChecked();
        await expect(page.locator("#register-action")).toBeHidden();
        await expect(page.locator("#results-section .operation-progress")).toHaveCount(0);
        expect(setup.scans).toBe(1);
        const known = await page.evaluate(() => [...window.DISCOVERY_EXISTING!]);
        expect(known.sort()).toEqual(setup.devices.map(device => device.ip).sort());
        await page.locator("#lang-select").selectOption(language === "ja" ? "en" : "ja");
        await expect(setup.row(4).locator(".badge-registered")).toHaveText(language === "ja" ? "Registered" : "登録済み");
    });
}

test("discovery search preserves selection and limits select-all to visible results", async ({ page }) => {
    await page.addInitScript(() => { localStorage.setItem("tracepulse-onboarding-v1", "done"); localStorage.setItem("tracepulse-lang", "en"); });
    const setup = await registrationFixture(page);
    await setup.row(1).locator("input").check();
    const search = page.locator("#discovery-search");
    await search.fill("registration-3");
    await expect(setup.row(1)).toBeHidden();
    await expect(setup.row(2)).toBeVisible();
    await expect(page.locator("#select-count")).toContainText("1 outside the filter");
    await page.locator("#select-all").check();
    await expect(setup.row(2).locator("input")).toBeChecked();
    await expect(page.locator("#select-count")).toContainText("2 selected");
    await page.locator("#register-btn").click();
    await expect.poll(() => setup.payloads.length).toBe(1);
    expect(setup.payloads[0].map(device => device.ip)).toEqual([setup.devices[1].ip, setup.devices[2].ip]);
    setup.reply({ json: { registered: [], skipped: [], errors: setup.devices.slice(1, 3).map(device => `${device.ip}: failed`) } });
    await expect(setup.row(2).getByRole("alert")).toBeVisible();
    await search.fill("no-match");
    await expect(page.locator("#discovery-no-matches")).toBeVisible();
    await expect(page.locator("#select-all")).toBeDisabled();
    await page.getByRole("button", { name: "Clear search" }).click();
    await expect(search).toBeFocused();
    await expect(setup.row(1).locator("input")).toBeChecked();
    await expect(setup.row(2).locator("input")).toBeChecked();
    await expect(page.locator("#select-all")).toHaveJSProperty("indeterminate", true);
    await page.locator("#lang-select").selectOption("ja");
    await expect(setup.row(1).locator(".discovery-status")).toHaveText("正常");
    await expect(search).toHaveAttribute("aria-label", "IP・機器名・状態でスキャン結果を検索");
    await expect(page.locator("#select-all")).toHaveAttribute("aria-label", "表示中の機器をすべて選択");
});

test("discovery registration ignores stale row failures after rescan and keeps scan credentials", async ({ page }) => {
    await page.addInitScript(() => { localStorage.setItem("tracepulse-onboarding-v1", "done"); localStorage.setItem("tracepulse-lang", "en"); });
    const setup = await registrationFixture(page);
    await setup.row(1).locator(".register-device").click();
    await expect.poll(() => setup.payloads.length).toBe(1);
    const replacement = [{ ip: setup.devices[1].ip, name: "rescanned-device", status: "online" }];
    await setup.scan(replacement, "new-scan-secret");
    setup.reply({ json: { registered: [], skipped: [], errors: [`${setup.devices[1].ip}: internal-stack-marker`] } });
    await expect(page.locator("#results-body .register-device")).toBeEnabled();
    await expect(page.locator("#results-body [role=alert]")).toHaveCount(0);
    await expect(page.locator("#results-body")).toContainText("rescanned-device");
    await page.locator(".register-device").click();
    await expect.poll(() => setup.payloads.length).toBe(2);
    expect(setup.payloads[0][0].community).toBe("scan-only-secret");
    expect(setup.payloads[1][0]).toEqual({ ip: replacement[0].ip, name: replacement[0].name, community: "new-scan-secret" });
    setup.reply({ json: { registered: [replacement[0].ip], skipped: [], errors: [] } });
    await expect(page.locator("#results-body .badge-registered")).toBeVisible();
    await setup.scan([setup.devices[2]], "third-scan-secret");
    await page.locator(".register-device").click();
    await expect.poll(() => setup.payloads.length).toBe(3);
    await setup.scan([setup.devices[3]], "fourth-scan-secret");
    setup.reply({ json: { registered: [setup.devices[2].ip], skipped: [], errors: [] } });
    await expect(page.locator(".register-device")).toBeEnabled();
    await expect(page.locator("#results-body .badge-registered")).toHaveCount(0);
    expect(await page.evaluate(ip => window.DISCOVERY_EXISTING!.has(ip), setup.devices[2].ip)).toBeTruthy();
    expect(await page.evaluate(ip => window.DISCOVERY_EXISTING!.has(ip), setup.devices[3].ip)).toBeFalsy();
});

test("discovery registration rejects malformed success responses and clears progress", async ({ page }) => {
    await page.addInitScript(() => { localStorage.setItem("tracepulse-onboarding-v1", "done"); localStorage.setItem("tracepulse-lang", "en"); });
    const setup = await registrationFixture(page);
    await setup.row(1).locator(".register-device").click();
    await expect.poll(() => setup.payloads.length).toBe(1);
    setup.reply({ json: { registered: "internal-stack-marker", skipped: [], errors: [] } });
    await expect(setup.row(1).getByRole("alert")).toHaveText("Registration failed. Please retry.");
    await expect(setup.row(1).locator(".register-device")).toBeEnabled();
    await expect(page.locator("#results-section .operation-progress")).toHaveCount(0);
    await expect(setup.row(1).locator(".badge-registered")).toHaveCount(0);
});

test.describe("interface error breakdown overlay", () => {
    test.use({ hasTouch: true });
    test.beforeEach(async ({ page, request }) => {
        page.on("pageerror", error => { throw error; });
        await page.route("**/static/js/device-detail.js*", route => route.fulfill({ path: "frontend/dist/device-detail.js", contentType: "application/javascript" }));
        await request.post("/api/discovery/register", { data: [{ ip: "192.0.2.250", name: "tooltip-test", community: "public" }] });
    });
    test.afterEach(async ({ request }) => { await request.delete("/api/device/192.0.2.250"); });
    for (const [width, height] of [[1280, 900], [375, 667], [800, 240]]) {
        test(`all breakdown rows remain accessible outside clipped tables at ${width}x${height}`, async ({ page }) => {
            await page.setViewportSize({ width, height });
            await page.addInitScript(() => {
                localStorage.setItem("tracepulse-onboarding-v1", "done");
                localStorage.setItem("tracepulse-lang", "ja");
            });
            const interfaces = Array.from({ length: 4 }, (_, index) => ({
                if_index: index + 1, if_name: `Gi0/${index + 1}`, link_status: "up", sampled_at: "2026-11-02T00:00:00Z",
                metrics: { in_errors: 12, out_errors: 3, in_errors_delta: 1, out_errors_delta: 2, in_discards_delta: 3, out_discards_delta: 4, late_collisions_delta: 5 },
                error_breakdown: { fcs_errors_delta: 6, alignment_errors_delta: 7, frame_too_longs_delta: 8, internal_mac_receive_errors_delta: 9 },
            }));
            await page.route("**/api/device/192.0.2.250", route => route.fulfill({ json: { ip: "192.0.2.250", name: "tooltip-test", status: "online", interfaces, metrics: [], if_series: [], alerts: [], spikes: [] } }));
            for (const theme of ["dark", "light"]) {
                await page.goto("/device/192.0.2.250");
                await page.locator("#theme-select").selectOption(theme);
                await expect(page.locator("#if-tbody tr")).toHaveCount(4);
                const wrapper = page.locator(".interface-table-scroll");
                await wrapper.evaluate(element => {
                    Object.assign((element as HTMLElement).style, { overflow: "auto", height: "180px", maxWidth: "360px", marginLeft: "auto" });
                });
                for (const row of [1, 3]) {
                    const trigger = page.locator("#if-tbody tr").nth(row).locator(".err-cell").first();
                    await trigger.scrollIntoViewIfNeeded();
                    await trigger.hover();
                    if (row === 3 && height === 900) {
                        await trigger.evaluate(element => window.scrollBy(0, element.getBoundingClientRect().top - 360));
                    }
                    const popup = page.locator("body > .err-pop.is-open");
                    await expect(popup).toBeVisible();
                    await expect(popup.locator(".err-pop-row")).toHaveCount(9);
                    if (row === 3 && height === 900) {
                        await expect(trigger).toHaveClass(/flip/);
                    }
                    const bounds = (await popup.boundingBox())!;
                    if (row === 3 && height === 900) expect(bounds.y + bounds.height).toBeLessThan((await trigger.boundingBox())!.y);
                    expect(bounds.x).toBeGreaterThanOrEqual(7);
                    expect(bounds.y).toBeGreaterThanOrEqual(7);
                    expect(bounds.x + bounds.width).toBeLessThanOrEqual(width - 7);
                    expect(bounds.y + bounds.height).toBeLessThanOrEqual(height - 7);
                    const last = popup.locator(".err-pop-row").last();
                    await last.scrollIntoViewIfNeeded();
                    await expect(last.locator(".v")).toHaveText("+9");
                    expect(await last.evaluate(element => {
                        const rect = element.getBoundingClientRect();
                        return element.contains(document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2));
                    })).toBeTruthy();
                    await popup.screenshot({ path: `test-results/interface-errors-${width}-${height}-${theme}-row${row}.png` });
                    await page.keyboard.press("Escape");
                    await expect(popup).toHaveCount(0);
                    await trigger.focus();
                    await expect(popup).toBeVisible();
                    await page.keyboard.press("Escape");
                    await trigger.press("Enter");
                    await expect(popup).toBeVisible();
                    await page.keyboard.press("Escape");
                    await trigger.tap();
                    await expect(popup).toBeVisible();
                    await page.evaluate(() => window.renderInterfaces?.([]));
                    await expect(popup).toHaveCount(0);
                    await page.evaluate(data => window.renderInterfaces?.(data), interfaces);
                }
            }
        });
    }
});

test("interface table fits its rows and keeps unbroken headers visible while scrolling", async ({ page, request }) => {
    const ip = "192.0.2.247";
    await request.post("/api/discovery/register", { data: [{ ip, name: "interface-layout", community: "public" }] });
    try {
        await page.addInitScript(() => {
            localStorage.setItem("tracepulse-onboarding-v1", "done");
            localStorage.setItem("tracepulse-lang", "en");
        });
        const interfaces = Array.from({ length: 24 }, (_, index) => ({
            if_index: index + 1, if_name: `Gi0/${index + 1}`, link_status: "up", metrics: {},
        }));
        await page.route(`**/api/device/${ip}`, route => route.fulfill({
            json: { ip, name: "interface-layout", status: "online", interfaces, metrics: [], alerts: [], spikes: [] },
        }));
        await page.goto(`/device/${ip}`);
        const wrapper = page.locator(".interface-table-scroll");
        const headers = page.locator("#if-table thead th");
        await expect(page.locator("#if-tbody tr")).toHaveCount(24);
        for (const [width, height] of [[1280, 900], [390, 844]]) {
            await page.setViewportSize({ width, height });
            for (const theme of ["dark", "light"]) {
                await page.locator("#theme-select").selectOption(theme);
                await wrapper.evaluate(element => { element.scrollTop = 0; element.scrollLeft = 0; });
                const layout = await wrapper.evaluate(element => {
                    const box = element.getBoundingClientRect();
                    const style = getComputedStyle(element);
                    const rows = [...element.querySelectorAll("tbody tr")];
                    return {
                        maxHeight: style.maxHeight,
                        overflowX: style.overflowX,
                        overflowY: style.overflowY,
                        height: box.height,
                        visibleRows: rows.filter(row => row.getBoundingClientRect().bottom <= box.bottom).length,
                        scrollWidth: element.scrollWidth,
                        clientWidth: element.clientWidth,
                    };
                });
                expect(layout.height).toBeCloseTo(Math.max(380, Math.min(height * .52, 620)), 0);
                expect(layout.overflowX).toBe("auto");
                expect(layout.overflowY).toBe("auto");
                expect(layout.visibleRows, `${width}x${height} ${theme}: ${JSON.stringify(layout)}`).toBeGreaterThanOrEqual(8);
                if (width === 390) expect(layout.scrollWidth).toBeGreaterThan(layout.clientWidth);
                const headerStyles = await headers.evaluateAll(elements => elements.map(element => {
                    const style = getComputedStyle(element);
                    return { whiteSpace: style.whiteSpace, wordBreak: style.wordBreak, background: style.backgroundColor, position: style.position, zIndex: style.zIndex, fits: element.scrollWidth <= element.clientWidth };
                }));
                for (const header of headerStyles) {
                    expect(header).toEqual({ whiteSpace: "nowrap", wordBreak: "normal", background: theme === "light" ? "rgb(241, 245, 249)" : "rgb(15, 23, 42)", position: "sticky", zIndex: "2", fits: true });
                }
                await wrapper.evaluate(element => { element.scrollTop = 300; element.scrollLeft = element.scrollWidth; });
                const sticky = await wrapper.evaluate(element => ({
                    scrolled: element.scrollTop,
                    top: element.querySelector("th")!.getBoundingClientRect().top - element.getBoundingClientRect().top,
                }));
                expect(sticky.scrolled).toBeGreaterThan(0);
                expect(Math.abs(sticky.top)).toBeLessThanOrEqual(1);
                await page.evaluate(items => window.renderInterfaces?.(items), interfaces.slice(0, 1));
                const shortTable = await wrapper.evaluate(element => ({
                    wrapper: element.getBoundingClientRect().height,
                    table: element.querySelector("table")!.getBoundingClientRect().height,
                }));
                expect(Math.abs(shortTable.wrapper - shortTable.table)).toBeLessThanOrEqual(1);
                expect(shortTable.wrapper).toBeLessThan(layout.height);
                await page.evaluate(items => window.renderInterfaces?.(items), interfaces);
            }
        }
    } finally { await request.delete(`/api/device/${ip}`); }
});

for (const [width, theme, language] of [[1280, "light", "en"], [375, "dark", "ja"]] as const) {
    test(`device detail refresh indicators do not shift content at ${width} ${theme} ${language}`, async ({ page, request }) => {
        const ip = "192.0.2.245";
        await request.post("/api/discovery/register", { data: [{ ip, name: "detail-progress", community: "public" }] });
        try {
            await page.setViewportSize({ width, height: 900 });
            await page.addInitScript(({ language, theme }) => {
                localStorage.setItem("tracepulse-onboarding-v1", "done");
                localStorage.setItem("tracepulse-lang", language);
                localStorage.setItem("tracepulse-theme", theme);
            }, { language, theme });
            await page.route("**/api/settings", route => route.fulfill({ json: { polling: { interval_seconds: 600 } } }));
            let finish: ((success: boolean) => void) | undefined;
            let finishHistory: (() => void) | undefined;
            let requests = 0;
            let historyRequests = 0;
            await page.route(`**/api/device/${ip}/history?*`, async route => {
                if (++historyRequests === 1) await new Promise<void>(resolve => { finishHistory = resolve; });
                await route.fulfill({ json: { start: "2026-01-01T00:00:00Z", end: "2026-01-02T00:00:00Z", if_series: [], metrics: [] } });
            });
            await page.route(`**/api/device/${ip}`, async route => {
                requests++;
                const success = await new Promise<boolean>(resolve => { finish = resolve; });
                await route.fulfill(success ? { json: { ip, name: "detail-progress", status: "online", interfaces: Array.from({ length: 8 }, (_, index) => ({ if_index: index + 1, if_name: `port-${index + 1}` })), metrics: [], hardware_sensors: [], alerts: [], spikes: [] } } : { status: 500, json: { error: "Detail failed" } });
            });
            await page.goto(`/device/${ip}`);
            await page.locator("#theme-select").selectOption(theme);
            const progress = page.locator("#device-refresh .refresh-status");
            const section = page.locator("#if-table").locator("xpath=ancestor::section");
            await expect(progress).toBeVisible();
            await expect(progress).toHaveText(language === "ja" ? "更新中…" : "Updating…");
            await expect(page.locator(".refresh-top")).toBeVisible();
            expect(await page.locator(".refresh-top").evaluate(element => {
                const style = getComputedStyle(element);
                return [style.position, style.top, style.height, style.zIndex, style.pointerEvents];
            })).toEqual(["fixed", "0px", "2.5px", "1200", "none"]);
            expect(await progress.locator(".refresh-spinner").evaluate(element => {
                const style = getComputedStyle(element);
                return [style.width, style.height];
            })).toEqual(["12px", "12px"]);
            await expect(page.locator("#if-tbody .loading-skeleton")).toBeVisible();
            await expect(page.locator(".chart-wrap.is-loading")).toHaveCount(4);
            const initialTop = await section.evaluate(element => element.getBoundingClientRect().top);
            const chartHeight = await page.locator("#bw-chart").evaluate(element => element.getBoundingClientRect().height);
            await page.evaluate(() => { window.loadDeviceDetail?.(); window.loadDeviceDetail?.(); });
            expect(requests).toBe(1);
            finish!(true);
            await expect(page.locator("#dev-title")).toHaveText("detail-progress");
            await expect(progress).toBeVisible();
            await expect(page.locator(".chart-wrap.is-loading")).toHaveCount(4);
            await expect.poll(() => typeof finishHistory).toBe("function");
            finishHistory!();
            await expect(progress).toBeHidden();
            await expect(page.locator(".chart-wrap.is-loading")).toHaveCount(0);
            await expect(page.locator("#if-tbody .loading-skeleton")).toHaveCount(0);
            const before = await section.evaluate(element => element.getBoundingClientRect().top);
            expect(before).toBe(initialTop);
            const tableHeight = await page.locator(".interface-table-scroll").evaluate(element => element.getBoundingClientRect().height);
            expect(await page.locator("#bw-chart").evaluate(element => element.getBoundingClientRect().height)).toBe(chartHeight);
            await page.evaluate(() => window.loadDeviceDetail?.());
            await expect(progress).toBeVisible();
            expect(await section.evaluate(element => element.getBoundingClientRect().top)).toBe(before);
            expect(await page.locator(".interface-table-scroll").evaluate(element => element.getBoundingClientRect().height)).toBe(tableHeight);
            await expect(page.locator("#dev-title")).toHaveText("detail-progress");
            await expect.poll(() => requests).toBe(2);
            finish!(false);
            await expect(progress).toBeHidden();
            await expect(page.locator("#dev-title")).toContainText("HTTP 500");
            await page.evaluate(() => window.loadDeviceDetail?.());
            await expect.poll(() => requests).toBe(3);
            finish!(true);
            await expect(progress).toBeHidden();
            await expect(page.locator("#dev-title")).toHaveText("detail-progress");
            expect(await section.evaluate(element => element.getBoundingClientRect().top)).toBe(before);
            expect(await page.locator(".interface-table-scroll").evaluate(element => element.getBoundingClientRect().height)).toBe(tableHeight);
        } finally { await request.delete(`/api/device/${ip}`); }
    });
}

test("device auto-refresh spinner moves with reduced motion and when CSS animation stalls", async ({ page, request }) => {
    const ip = "192.0.2.244";
    await request.post("/api/discovery/register", { data: [{ ip, name: "refresh-motion", community: "public" }] });
    try {
        await page.emulateMedia({ reducedMotion: "reduce" });
        await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
        await page.route("**/api/settings", route => route.fulfill({ json: { polling: { interval_seconds: 5 } } }));
        await page.route(`**/api/device/${ip}/history?*`, route => route.fulfill({ json: { start: "2026-01-01T00:00:00Z", end: "2026-01-02T00:00:00Z", if_series: [], metrics: [] } }));
        let requests = 0;
        let finishInitial: (() => void) | undefined;
        let finish: (() => void) | undefined;
        await page.route(`**/api/device/${ip}`, async route => {
            if (++requests === 1) await new Promise<void>(resolve => { finishInitial = resolve; });
            else await new Promise<void>(resolve => { finish = resolve; });
            await route.fulfill({ json: { ip, name: "refresh-motion", status: "online", interfaces: [], metrics: [], alerts: [], spikes: [] } });
        });
        await page.goto(`/device/${ip}`);
        const progress = page.locator("#device-refresh .refresh-status");
        const spinner = progress.locator(".refresh-spinner");
        await expect(spinner).toBeVisible();
        await expect(spinner).toHaveCSS("animation-name", "refresh-spin");
        const initialLoadTransform = await spinner.evaluate(element => getComputedStyle(element).transform);
        await expect.poll(() => spinner.evaluate(element => getComputedStyle(element).transform)).not.toBe(initialLoadTransform);
        await expect.poll(() => typeof finishInitial).toBe("function");
        finishInitial!();
        await expect(page.locator("#dev-title")).toHaveText("refresh-motion");
        await expect.poll(() => typeof finish, { timeout: 8000 }).toBe("function");
        await expect(spinner).toBeVisible();
        await expect(spinner).toHaveCSS("animation-name", "refresh-spin");
        const initialTransform = await spinner.evaluate(element => getComputedStyle(element).transform);
        await expect.poll(() => spinner.evaluate(element => getComputedStyle(element).transform)).not.toBe(initialTransform);
        await page.emulateMedia({ reducedMotion: "no-preference" });
        await expect(spinner).toHaveCSS("animation-name", "refresh-spin");
        await page.emulateMedia({ reducedMotion: "reduce" });
        await expect(spinner).toHaveCSS("animation-name", "refresh-spin");
        const reducedTransform = await spinner.evaluate(element => getComputedStyle(element).transform);
        await expect.poll(() => spinner.evaluate(element => getComputedStyle(element).transform)).not.toBe(reducedTransform);
        expect(await page.locator(".refresh-top").evaluate(element => getComputedStyle(element, "::before").animationName)).toBe("none");
        await page.addStyleTag({ content: ".refresh-spinner { animation-play-state: paused !important; }" });
        await expect.poll(() => spinner.evaluate(element => (element as HTMLElement).style.transform)).not.toBe("");
        const fallbackTransform = await spinner.evaluate(element => (element as HTMLElement).style.transform);
        await expect.poll(() => spinner.evaluate(element => (element as HTMLElement).style.transform)).not.toBe(fallbackTransform);
        const spinnerElement = (await spinner.elementHandle())!;
        finish!();
        await expect(progress).toBeHidden();
        expect(await spinnerElement.evaluate(element => (element as HTMLElement).style.transform)).toBe("");
    } finally { await request.delete(`/api/device/${ip}`); }
});

test("dashboard refresh uses an inline indicator without moving the table", async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
    let finish: (() => void) | undefined;
    await page.route("**/api/devices", async route => {
        await new Promise<void>(resolve => { finish = resolve; });
        await route.fulfill({ json: [] });
    });
    await page.goto("/");
    const table = page.locator("#dash-table");
    const before = await table.evaluate(element => element.getBoundingClientRect().top);
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#last-refreshed .refresh-status")).toBeVisible();
    await expect.poll(() => typeof finish).toBe("function");
    expect(await table.evaluate(element => element.getBoundingClientRect().top)).toBe(before);
    const spinner = page.locator("#last-refreshed .refresh-spinner");
    await expect(spinner).toHaveCSS("animation-name", "refresh-spin");
    const initialTransform = await spinner.evaluate(element => getComputedStyle(element).transform);
    await expect.poll(() => spinner.evaluate(element => getComputedStyle(element).transform)).not.toBe(initialTransform);
    expect(await page.locator(".refresh-top").evaluate(element => getComputedStyle(element, "::before").animationName)).toBe("none");
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await expect(spinner).toHaveCSS("animation-name", "refresh-spin");
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.addStyleTag({ content: ".refresh-spinner { animation-play-state: paused !important; }" });
    await expect.poll(() => spinner.evaluate(element => (element as HTMLElement).style.transform)).not.toBe("");
    const fallbackTransform = await spinner.evaluate(element => (element as HTMLElement).style.transform);
    await expect.poll(() => spinner.evaluate(element => (element as HTMLElement).style.transform)).not.toBe(fallbackTransform);
    const spinnerElement = (await spinner.elementHandle())!;
    finish!();
    await expect(page.locator("#last-refreshed .refresh-status")).toBeHidden();
    await expect(page.locator(".refresh-top")).toHaveCount(0);
    expect(await spinnerElement.evaluate(element => (element as HTMLElement).style.transform)).toBe("");
    expect(await table.evaluate(element => element.getBoundingClientRect().top)).toBe(before);
});

test("dashboard manual refresh and contextual search preserve data on failure", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
    let fail = false;
    const devices = [{ id: 1, ip: "192.0.2.1", name: "switch-one", status: "online" }];
    await page.route("**/api/devices", route => route.fulfill(fail
        ? { status: 503, json: { error: "fixture unavailable" } } : { json: devices }));
    await page.goto("/");
    const refresh = page.locator("#dashboard-refresh");
    const before = await page.locator("#last-refreshed").innerText();
    await page.waitForTimeout(1100);
    await refresh.click();
    await expect(refresh).toHaveAttribute("data-refresh-state", "loading");
    await expect(refresh).toBeDisabled();
    await expect(refresh).toHaveAttribute("data-refresh-state", "success");
    await expect(page.locator("#last-refreshed")).not.toHaveText(before);
    await expect(page.locator("#dash-tbody")).toContainText("192.0.2.1");
    const rowHeight = (await page.locator("#dash-tbody tr").first().boundingBox())!.height;
    expect(rowHeight).toBeGreaterThanOrEqual(36);
    expect(rowHeight).toBeLessThanOrEqual(42);
    await expect(page.locator("#dashboard-selection")).toBeHidden();
    await page.locator("#dash-tbody input[type=checkbox]").first().check();
    await expect(page.locator("#dashboard-selection")).toBeVisible();
    await page.locator("#device-search").fill("not-present");
    await page.locator("#device-search-clear").click();
    await expect(page.locator("#device-search")).toHaveValue("");
    await expect(page.locator("#device-search")).toBeFocused();
    fail = true;
    await refresh.click();
    await expect(refresh).toHaveAttribute("data-refresh-state", "error");
    await expect(page.locator("#device-load-error")).toContainText("fixture unavailable");
    await expect(page.locator("#dash-tbody")).toContainText("192.0.2.1");
    await expect(page.locator("#dashboard-selection")).toBeVisible();
    await page.locator("#dashboard-clear-selection").click();
    await expect(page.locator("#dashboard-selection")).toBeHidden();
});

test("dashboard attention panel prioritizes critical devices and sorts names naturally", async ({ page }) => {
    await page.addInitScript(() => {
        localStorage.setItem("tracepulse-onboarding-v1", "done");
        localStorage.setItem("tracepulse-lang", "ja");
    });
    await page.route("**/api/devices", route => route.fulfill({ json: [
        { id: 1, ip: "192.0.2.37", name: "CISCO-C2960X-37", status: "critical" },
        { id: 2, ip: "192.0.2.21", name: "CISCO-C2960X-21", status: "critical" },
        { id: 3, ip: "192.0.2.42", name: "CISCO-C2960X-42", status: "warning" },
        { id: 4, ip: "192.0.2.5", name: "CISCO-C2960X-05", status: "warning" },
    ] }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    const panel = page.locator("#device-attention");
    await expect(panel).toBeVisible();
    await expect(panel.locator("h2")).toContainText("異常・警告のある機器");
    const names = await panel.locator(".attention-item").evaluateAll(nodes => nodes.map(node => node.textContent || ""));
    expect(names[0]).toContain("CISCO-C2960X-21");
    expect(names[1]).toContain("CISCO-C2960X-37");
    await expect(panel.locator(".attention-critical").first()).toHaveCSS("border-top-color", "rgba(244, 63, 94, 0.45)");
    await expect(panel.locator(".attention-warning").first()).toBeVisible();
    await expect(page.locator("#dashboard-refresh")).toHaveCSS("height", "32px");
});

test("dashboard status filters combine with search, selection and print", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
    await page.route("**/api/devices", route => route.fulfill({ json: [
        { id: 1, ip: "192.0.2.1", name: "online-switch", status: "online" },
        { id: 2, ip: "192.0.2.2", name: "warn-switch", status: "warning" },
        { id: 3, ip: "192.0.2.3", name: "unknown-switch", status: null },
    ] }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#dash-tbody tr")).toHaveCount(3);
    await expect(page.locator("#summary-cards .card")).toHaveCount(6);
    await expect(page.locator("#summary-cards .card").nth(0)).toContainText("3");
    await expect(page.locator("#summary-cards .card").nth(1)).toContainText("1");
    await expect(page.locator("#summary-cards .card").nth(2)).toContainText("1");
    await expect(page.locator("#summary-cards .card").nth(3)).toHaveClass(/is-zero/);
    await expect(page.locator("#summary-cards .card").nth(4)).toHaveClass(/is-zero/);
    await expect(page.locator("#summary-cards .card").nth(5)).toHaveClass(/is-zero/);
    await page.locator("[data-status-filter=warning]").click();
    await expect(page.locator("#dash-tbody tr")).toHaveCount(1);
    await expect(page.locator("#dash-tbody")).toContainText("warn-switch");
    await page.locator("#select-visible-devices").check();
    await expect(page.locator("#device-selection-count")).toContainText("1");
    await page.locator("#device-search").fill("no-match");
    await page.locator("#dashboard-clear-filters").click();
    await expect(page.locator("[data-status-filter=all]")).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(3);
    await page.locator("[data-status-filter=unknown]").click();
    await expect(page.locator("#dash-tbody")).toContainText("unknown-switch");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(1);
    await page.reload();
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("[data-status-filter=unknown]")).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator("#dash-tbody")).toContainText("unknown-switch");
    await page.setViewportSize({ width: 794, height: 1123 });
    await page.emulateMedia({ media: "print" });
    await expect(page.locator("#dashboard-status-filter")).toBeHidden();
    await expect(page.locator("#dash-table")).toBeVisible();
    expect(await page.locator(".dashboard-table-scroll").evaluate(node => getComputedStyle(node).overflowX)).toBe("visible");
    expect((await page.locator("#dash-table").boundingBox())!.width).toBeLessThanOrEqual(794);
});

for (const [width, language, theme] of [[1280, "en", "light"], [375, "ja", "dark"]] as const) {
    test(`remaining discovery registration progress at ${width} ${language}`, async ({ page }) => {
        await page.setViewportSize({ width, height: 900 });
        await page.addInitScript(lang => {
            localStorage.setItem("tracepulse-onboarding-v1", "done");
            localStorage.setItem("tracepulse-lang", lang);
        }, language);
        const devices = [1, 2, 3].map(id => ({ ip: `198.51.100.${id}`, name: `register-${id}`, status: "online" }));
        await page.route("**/api/discovery/scan", route => route.fulfill({ json: { job_id: "progress", total: 3 } }));
        await page.route("**/api/discovery/scan/progress", route => route.fulfill({ json: { status: "done", scanned: 3, total: 3, elapsed: 1, devices } }));
        let finish: ((success: boolean) => void) | undefined;
        let requests = 0;
        await page.route("**/api/discovery/register", async route => {
            requests++;
            expect(route.request().postDataJSON()).toHaveLength(3);
            const success = await new Promise<boolean>(resolve => { finish = resolve; });
            await route.fulfill(success ? { json: { registered: devices.map(device => device.ip), skipped: [], errors: [] } } : { status: 500, json: { error: "Registration failed" } });
        });
        await page.goto("/discovery");
        await page.locator("#theme-select").selectOption(theme);
        await page.locator("#cidr").fill("198.51.100.0/29");
        await page.locator("#scan-btn").click();
        await expect(page.locator("#results-body tr")).toHaveCount(3);
        await page.locator("#select-all").check();
        await page.locator("#register-btn").click();
        const progress = page.locator("#results-section .operation-progress");
        await expect(progress).toBeInViewport();
        await expect(progress.getByRole("status")).toHaveText(language === "ja" ? /3台の機器を登録.*経過 [1-9]\d*秒/ : /Registering 3 devices.*[1-9]\d*s elapsed/);
        await expect(page.locator("#register-btn")).toBeDisabled();
        await expect(page.locator("#select-all")).toBeDisabled();
        await expect(page.locator(".row-cb").first()).toBeDisabled();
        await page.locator("#register-btn").dispatchEvent("click");
        expect(requests).toBe(1);
        await progress.screenshot({ path: `test-results/discovery-register-progress-${width}-${theme}.png` });
        finish!(false);
        await expect(progress).toHaveCount(0);
        await expect(page.locator("#register-result")).toBeVisible();
        await expect(page.locator("#register-result")).toContainText(language === "ja" ? "失敗: 3台" : "Failed: 3");
        await expect(page.locator(".registration-error").first()).toHaveText(language === "ja" ? "登録に失敗しました。再試行してください。" : "Registration failed. Please retry.");
        await expect(page.locator("#register-btn")).toBeEnabled();
        await expect(page.locator("#select-all")).toBeEnabled();
        await page.locator("#register-btn").click();
        await expect.poll(() => requests).toBe(2);
        finish!(true);
        await expect(progress).toHaveCount(0);
        await expect(page.locator("#register-result")).toHaveClass("reg-success");
        await expect(page.locator("#register-result")).toContainText(language === "ja" ? "登録: 3台" : "Registered: 3");
        await expect(page.locator("#results-body .badge-registered")).toHaveCount(3);
        await expect(page.locator("#select-all")).toBeDisabled();
    });
}

for (const [width, language, theme] of [[1280, "en", "light"], [375, "ja", "dark"]] as const) {
    test(`monitoring graph time ranges filter all charts at ${width} ${language}`, async ({ page, request }, testInfo) => {
        const ip = "192.0.2.246";
        await request.post("/api/discovery/register", { data: [{ ip, name: "history-test", community: "public" }] });
        try {
            const actual = await request.get(`/api/device/${ip}/history?range=1h`);
            expect(actual.ok()).toBeTruthy();
            expect((await actual.json()).metrics).toEqual([]);
            expect((await request.get(`/api/device/${ip}/history?range=bad`)).status()).toBe(400);
            await page.setViewportSize({ width, height: 900 });
            await page.addInitScript(lang => {
                localStorage.setItem("tracepulse-onboarding-v1", "done");
                localStorage.setItem("tracepulse-lang", lang);
            }, language);
            await page.route("**/api/settings", route => route.fulfill({ json: { polling: { interval_seconds: 600 }, display: { timezone: "utc" } } }));
            await page.route(`**/api/device/${ip}`, route => route.fulfill({
                json: {
                    ip, name: "history-test", status: "online", interfaces: [{ if_index: 1, if_name: "Gi0/1", link_status: "up", metrics: { bandwidth_utilization: 77.29 } }],
                    metrics: [{ t: "2020-01-01T00:00:00Z", cpu: 99, memory: 99 }], alerts: [], spikes: [],
                }
            }));
            const queries: URLSearchParams[] = [];
            let fail = false, empty = false, delay = false, single = false;
            let finishOld: (() => void) | undefined;
            await page.route(`**/api/device/${ip}/history?*`, async route => {
                const params = new URL(route.request().url()).searchParams;
                queries.push(params);
                const range = params.get("range")!;
                if (delay && range === "6h") await new Promise<void>(resolve => { finishOld = resolve; });
                if (fail) { await route.fulfill({ status: 500, json: { error: "History failed" } }); return; }
                const end = range === "custom" ? params.get("end")! : "2026-01-10T12:00:00Z";
                const start = range === "custom" ? params.get("start")! : new Date(new Date(end).getTime() - ({ "1h": 3600, "6h": 21600, "24h": 86400, "7d": 604800 }[range] || 86400) * 1000).toISOString();
                const first = new Date(new Date(end).getTime() - 20 * 60_000).toISOString();
                const last = new Date(new Date(end).getTime() - 10 * 60_000).toISOString();
                const times = single ? [last] : [first, last];
                await route.fulfill({
                    json: {
                        start, end, max_points_per_series: 600,
                        if_series: empty ? [] : [{ if_index: 1, points: times.map((t, i) => ({ t, bw: i ? 77.29 : 7.72, in_err: 1, in_dis: 2 })) }],
                        metrics: empty ? [] : times.map((t, i) => ({ t, cpu: i ? 50 : 0, memory: i ? 60 : 20 })),
                    }
                });
            });
            await page.goto(`/device/${ip}`);
            await page.locator("#theme-select").selectOption(theme);
            const controls = page.locator("#monitoring-history-controls");
            const range = page.locator("#monitoring-range");
            await expect(range).toHaveValue("24h");
            for (const id of ["bw-chart", "err-chart", "cpu-chart", "memory-chart"]) {
                const chart = page.locator(`#${id}`);
                await expect(chart.locator("path")).toHaveCount(1);
                const bounds = await chart.evaluate(svg => {
                    const width = svg.viewBox.baseVal.width;
                    const path = svg.querySelector("path")!.getAttribute("d")!;
                    const positions = [...path.matchAll(/[ML]([\d.]+)/g)].map(match => Number(match[1]));
                    return { width, positions };
                });
                expect(bounds.positions).toEqual([width < 420 ? 30 : 40, bounds.width - 8]);
                await expect(chart).toContainText("11:40:00");
                await expect(chart).toContainText("11:50:00");
            }
            single = true;
            await page.locator("#monitoring-history-refresh").click();
            for (const id of ["bw-chart", "err-chart", "cpu-chart", "memory-chart"]) {
                const chart = page.locator(`#${id}`);
                await expect(chart.locator("circle")).toHaveCount(1);
                await expect(chart).toContainText("11:49:30");
                await expect(chart).toContainText("11:50:30");
            }
            single = false;
            await page.locator("#monitoring-history-refresh").click();
            await expect(page.locator("#bw-chart path")).toHaveCount(1);
            for (const value of ["1h", "6h", "24h", "7d"]) {
                await range.selectOption(value);
                await expect.poll(() => queries.at(-1)?.get("range")).toBe(value);
                await expect(page.locator("#monitoring-history-progress .operation-progress")).toHaveCount(0);
            }
            await range.selectOption("custom");
            await page.locator("#monitoring-start").fill("2026-01-02T10:00");
            await page.locator("#monitoring-end").fill("2026-01-02T09:00");
            const before = queries.length;
            await controls.locator("[type=submit]").click();
            await expect(page.locator("#monitoring-history-error")).not.toBeEmpty();
            expect(queries).toHaveLength(before);
            await page.locator("#monitoring-end").fill("2026-03-02T10:00");
            await controls.locator("[type=submit]").click();
            expect(queries).toHaveLength(before);
            await page.locator("#monitoring-end").fill("2026-01-02T12:00");
            await controls.locator("[type=submit]").click();
            await expect.poll(() => queries.at(-1)?.get("range")).toBe("custom");
            const query = queries.at(-1)!;
            expect(new Date(query.get("end")!).getTime() - new Date(query.get("start")!).getTime()).toBe(7200000);
            await expect(page.locator("#monitoring-history-error")).toBeEmpty();
            await expect(page.locator("#if-tbody tr td").nth(9)).toHaveText("77.3%");
            await page.locator("#iface-select-1").uncheck();
            await expect(page.locator("#bw-chart path")).toHaveCount(0);
            await page.locator("#iface-select-1").check();
            await expect(page.locator("#bw-chart path")).toHaveCount(1);
            await controls.screenshot({ path: testInfo.outputPath(`monitoring-range-${width}-${theme}.png`) });
            expect(await controls.evaluate(element => element.scrollWidth <= element.clientWidth)).toBeTruthy();
            fail = true;
            await page.locator("#monitoring-history-refresh").click();
            await expect(page.locator("#monitoring-history-error")).toContainText("History failed");
            await expect(page.locator("#monitoring-history-progress .operation-progress")).toHaveCount(0);
            fail = false; empty = true;
            await page.locator("#monitoring-history-refresh").click();
            for (const id of ["bw-chart", "err-chart", "cpu-chart", "memory-chart"]) await expect(page.locator(`#${id}`)).toContainText("N/A");
            empty = false; delay = true;
            await range.selectOption("6h");
            await expect.poll(() => typeof finishOld).toBe("function");
            await range.selectOption("1h");
            await expect.poll(() => queries.at(-1)?.get("range")).toBe("1h");
            finishOld!();
            await expect(page.locator("#monitoring-history-period")).toContainText("11:00");
            await expect(range).toHaveValue("1h");
            for (const id of ["bw-chart", "err-chart", "cpu-chart", "memory-chart"]) await expect(page.locator(`#${id} path`)).toHaveCount(1);
        } finally { await request.delete(`/api/device/${ip}`); }
    });
}

test("recent alert heading aligns with table content across themes and viewport sizes", async ({ page }) => {
    await page.addInitScript(() => {
        localStorage.setItem("tracepulse-onboarding-v1", "done");
        localStorage.setItem("tracepulse-lang", "ja");
    });
    await page.route("**/api/devices", route => route.fulfill({ json: [] }));
    await page.goto("/");
    const section = page.locator(".dashboard-recent-alerts");
    const heading = section.getByRole("heading", { name: "最近のアラート", exact: true });
    for (const width of [1280, 375]) {
        await page.setViewportSize({ width, height: 900 });
        for (const theme of ["dark", "light"]) {
            await page.locator("#theme-select").selectOption(theme);
            await expect(heading).toHaveCSS("padding-left", "16px");
            await expect(heading).toHaveCSS("padding-right", "16px");
            const spacing = await section.evaluate(element => {
                const title = element.querySelector("h2")!;
                const header = element.querySelector("th")!;
                const range = document.createRange();
                range.selectNodeContents(title);
                return {
                    top: parseFloat(getComputedStyle(title).paddingTop),
                    titleLeft: range.getBoundingClientRect().left,
                    cellLeft: header.getBoundingClientRect().left + parseFloat(getComputedStyle(header).paddingLeft),
                    sectionLeft: element.getBoundingClientRect().left,
                };
            });
            expect(spacing.top).toBeGreaterThanOrEqual(12);
            expect(spacing.titleLeft - spacing.sectionLeft).toBeGreaterThanOrEqual(16);
            expect(Math.abs(spacing.titleLeft - spacing.cellLeft)).toBeLessThanOrEqual(1);
            await section.screenshot({ path: `test-results/recent-alerts-${width}-${theme}.png` });
        }
    }
});

test("DOM power columns show dBm and bandwidth uses percentage values without rescaling", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.goto("/");
    await page.evaluate(() => {
        document.body.insertAdjacentHTML("beforeend", "<table><tbody id='if-tbody'></tbody></table>");
    });
    await page.addScriptTag({ url: "/static/js/device-detail.js" });
    await page.addScriptTag({
        content: `TracePulseDeviceDetail.renderInterfaces([
        {if_index:7,if_name:"xe-0/0/0",link_status:"up",tx_power_dbm:-4.2,rx_power_dbm:-3.5,metrics:{bandwidth_utilization:77.29}},
        {if_index:8,if_name:"ge-0/0/1",link_status:"up",tx_power_dbm:null,rx_power_dbm:null,predictive_status:{rx_optical_power_dbm:-5},metrics:{bandwidth_utilization:7.72}},
        {if_index:9,if_name:"weak",link_status:"up",tx_power_dbm:-20,rx_power_dbm:-40,metrics:{bandwidth_utilization:0}},
        {if_index:10,if_name:"zero",link_status:"up",tx_power_dbm:0,rx_power_dbm:-19.99,metrics:{bandwidth_utilization:100}}
    ]);` });
    const rows = page.locator("#if-tbody tr");
    await expect(rows).toHaveCount(4);
    await expect(rows.nth(0).locator("td").nth(9)).toHaveText("77.3%");
    await expect(rows.nth(1).locator("td").nth(9)).toHaveText("7.7%");
    await expect(rows.nth(2).locator("td").nth(9)).toHaveText("0.0%");
    await expect(rows.nth(3).locator("td").nth(9)).toHaveText("100.0%");
    await expect(rows.nth(0).locator("td").nth(10)).toHaveText("-4.2 dBm");
    await expect(rows.nth(0).locator("td").nth(11)).toHaveText("-3.5 dBm");
    await expect(rows.nth(0).locator(".status-warning")).toHaveCount(0);
    await expect(rows.nth(1).locator("td").nth(10)).toHaveText("N/A");
    await expect(rows.nth(1).locator("td").nth(11)).toHaveText("N/A");
    await expect(rows.nth(2).locator(".status-warning")).toHaveCount(2);
    await expect(rows.nth(2).locator("td").nth(11)).toHaveText("-40.0 dBm");
    await expect(rows.nth(2).locator(".status-warning").first()).toHaveCSS("color", "rgb(251, 191, 36)");
    await expect(rows.nth(3).locator("td").nth(10)).toHaveText("0.0 dBm");
    await expect(rows.nth(3).locator(".status-warning")).toHaveCount(0);
    await page.addScriptTag({ content: "TracePulseDeviceDetail.renderInterfaces([]);" });
    await expect(page.locator("#if-tbody td")).toHaveAttribute("colspan", "14");
});

test("vendor hardware states render normal power and critical failures correctly", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.goto("/");
    await page.evaluate(() => {
        document.body.insertAdjacentHTML("beforeend", "<div id='hardware-status'></div>");
    });
    await page.addScriptTag({ url: "/static/js/device-detail.js" });
    await page.addScriptTag({
        content: `TracePulseDeviceDetail.renderHardwareStatus([
        {name:"Cisco PSU 1",sensor_type:"power",status:2,status_text:"On",status_kind:"normal",is_alarm:false},
        {name:"Cisco PSU 2",sensor_type:"power",status:8,status_text:"Failed",status_kind:"critical",is_alarm:true},
        {name:"Juniper Fan",sensor_type:"fan",status:6,status_text:"Online",status_kind:"normal",is_alarm:false},
        {name:"Unknown FRU",sensor_type:"power",status:1,status_text:"Unknown",status_kind:"warning",is_alarm:false},
        {name:"RE Temperature",sensor_type:"temperature",value:42,unit:"C",status:null,is_alarm:false}
    ]);` });
    const cards = page.locator("#hardware-status .hardware-card");
    await expect(cards).toHaveCount(5);
    await expect(cards.nth(0)).toHaveClass("hardware-card");
    await expect(cards.nth(0)).toContainText("On");
    await expect(cards.nth(1)).toHaveClass("hardware-card crit");
    await expect(cards.nth(1)).toContainText("Failed");
    await expect(cards.nth(2)).toHaveClass("hardware-card");
    await expect(cards.nth(3)).toHaveClass("hardware-card warn");
    await expect(cards.nth(4)).toHaveClass("hardware-card");
    await expect(cards.nth(4)).toContainText("42 C");
});

test("hardware status cards use readable colors in light mode and retain dark mode styling", async ({ page }) => {
    await page.request.post("/api/discovery/register", { data: [{ ip: "192.0.2.251", name: "hardware-color-test", community: "public" }] });
    await page.route("**/api/device/192.0.2.251", route => route.fulfill({
        json: {
            ip: "192.0.2.251", name: "hardware-color-test", status: "online", metrics: [], alerts: [], spikes: [],
            interfaces: ["up", "down", "unknown", "testing", "dormant", "notPresent", "lowerLayerDown"].map((link_status, index) => ({ if_index: index + 1, if_name: `Gi0/${index + 1}`, link_status })),
            hardware_sensors: [
                { index: 1, name: "Power Supply 1", sensor_type: "power", status: 2, status_text: "On", status_kind: "normal", is_alarm: false },
                { index: 2, name: "Fan 1", sensor_type: "fan", status: 1, status_text: "Warning", status_kind: "warning", is_alarm: false },
                { index: 3, name: "Power Supply 2", sensor_type: "power", status: 8, status_text: "Failed", status_kind: "critical", is_alarm: true },
                { index: 4, name: "Temperature", sensor_type: "temperature", value: 42, unit: "C", status: null, is_alarm: false },
            ],
        }
    }));
    await page.goto("/device/192.0.2.251");
    const cards = page.locator("#hardware-status .hardware-card");
    await expect(cards).toHaveCount(4);
    await page.locator("#theme-select").selectOption("light");
    await expect(cards.nth(0)).toHaveCSS("background-color", "rgb(248, 250, 252)");
    await expect(cards.nth(0).locator(".label")).toHaveCSS("color", "rgb(100, 116, 139)");
    await expect(cards.nth(0).locator(".value")).toHaveCSS("color", "rgb(21, 128, 61)");
    await expect(cards.nth(1).locator(".value")).toHaveCSS("color", "rgb(180, 83, 9)");
    await expect(cards.nth(2).locator(".value")).toHaveCSS("color", "rgb(185, 28, 28)");
    await expect(cards.nth(3).locator(".value")).toHaveCSS("color", "rgb(15, 23, 42)");
    await expect(cards.nth(3)).toContainText("42 C");
    const links = page.locator("#if-tbody tr td:nth-child(3) span");
    await expect(links).toHaveText(["up", "down", "unknown", "testing", "dormant", "notPresent", "lowerLayerDown"]);
    for (const [index, color] of ["rgb(21, 128, 61)", "rgb(185, 28, 28)", "rgb(100, 116, 139)", "rgb(180, 83, 9)", "rgb(100, 116, 139)", "rgb(100, 116, 139)", "rgb(185, 28, 28)"].entries()) {
        await expect(links.nth(index)).toHaveCSS("color", color);
    }
    await expect(cards.nth(1)).toHaveCSS("background-color", "rgb(255, 247, 237)");
    await expect(cards.nth(1)).toHaveCSS("border-top-color", "rgb(253, 186, 116)");
    await expect(cards.nth(2)).toHaveCSS("background-color", "rgb(254, 242, 242)");
    await expect(cards.nth(2)).toHaveCSS("border-top-color", "rgb(252, 165, 165)");
    await page.locator("#theme-select").selectOption("dark");
    await expect(cards.nth(0)).toHaveCSS("background-color", "rgb(15, 23, 42)");
    await expect(cards.nth(0).locator(".value")).toHaveCSS("color", "rgb(74, 222, 128)");
    await expect(cards.nth(1).locator(".value")).toHaveCSS("color", "rgb(251, 191, 36)");
    await expect(cards.nth(2).locator(".value")).toHaveCSS("color", "rgb(248, 113, 113)");
    await expect(cards.nth(3).locator(".value")).toHaveCSS("color", "rgb(248, 250, 252)");
    for (const [index, color] of ["rgb(74, 222, 128)", "rgb(248, 113, 113)", "rgb(148, 163, 184)", "rgb(251, 191, 36)", "rgb(148, 163, 184)", "rgb(148, 163, 184)", "rgb(248, 113, 113)"].entries()) {
        await expect(links.nth(index)).toHaveCSS("color", color);
    }
    for (const width of [1280, 375]) {
        await page.setViewportSize({ width, height: 900 });
        for (const theme of ["light", "dark"]) {
            await page.locator("#theme-select").selectOption(theme);
            await page.locator("#hardware-status").screenshot({ path: `test-results/hardware-state-${width}-${theme}.png` });
        }
    }
    await page.request.delete("/api/device/192.0.2.251");
});

test("interface selection uses light-theme colors and retains dark-theme styling", async ({ page }) => {
    await page.request.post("/api/discovery/register", { data: [{ ip: "192.0.2.252", name: "interface-filter-test", community: "public" }] });
    await page.route("**/api/device/192.0.2.252", route => route.fulfill({
        json: {
            ip: "192.0.2.252", name: "interface-filter-test", status: "online", metrics: [], alerts: [], spikes: [],
            interfaces: Array.from({ length: 4 }, (_, index) => ({ if_index: index + 1, if_name: `Gi0/${index + 1}`, link_status: "up", metrics: {} })),
        }
    }));
    await page.goto("/device/192.0.2.252");
    const filter = page.locator("#iface-filter");
    const items = filter.locator(".iface-filter-item");
    await expect(items).toHaveCount(4);
    await page.locator("#theme-select").selectOption("light");
    await expect(filter).toHaveCSS("background-color", "rgb(248, 250, 252)");
    await expect(filter).toHaveCSS("border-top-color", "rgb(203, 213, 225)");
    await expect(items.first()).toHaveCSS("color", "rgb(51, 65, 85)");
    await expect(items.first().locator("input")).toHaveCSS("accent-color", "rgb(20, 143, 131)");
    await page.locator("#theme-select").selectOption("dark");
    await expect(filter).toHaveCSS("background-color", "rgb(15, 23, 42)");
    await expect(items.first()).toHaveCSS("color", "rgb(203, 213, 225)");
    await expect(items.first().locator("input")).toHaveCSS("accent-color", "rgb(56, 189, 248)");
    await page.request.delete("/api/device/192.0.2.252");
});

test("device traffic and error breakdown panels adapt to light mode", async ({ page }) => {
    await page.request.post("/api/discovery/register", { data: [{ ip: "192.0.2.253", name: "light-theme-test", community: "public" }] });
    await page.route("**/api/device/192.0.2.253", route => route.fulfill({
        json: {
            ip: "192.0.2.253", name: "light-theme-test", status: "online", metrics: [], alerts: [], spikes: [],
            interfaces: [{ if_index: 1, if_name: "Gi0/1", link_status: "up", metrics: { in_errors: 1, in_errors_delta: 1 }, error_breakdown: { fcs_errors: 1, fcs_errors_delta: 1 } }],
        }
    }));
    await page.route("**/api/flow/analytics*", route => route.fulfill({
        json: {
            summary: { total_bps: 800, total_pps: 1, active_flows: 1, top_protocol: "TCP" },
            protocols: [{ protocol: "TCP", bytes: 100, percentage: 100, bps: 800, pps: 1 }],
            applications: [], top_sources: [], top_destinations: [], top_talkers: [], timeseries: [],
        }
    }));
    await page.goto("/device/192.0.2.253");
    const trafficCard = page.locator("#traffic-protocols .traffic-card").first();
    await expect(trafficCard).toBeVisible();
    await page.locator("#theme-select").selectOption("light");
    await expect(trafficCard).toHaveCSS("background-color", "rgb(255, 255, 255)");
    await expect(trafficCard.locator("h3").first()).toHaveCSS("color", "rgb(21, 35, 55)");
    await expect(page.locator("#traffic-protocols .traffic-controls button").first()).toHaveCSS("background-color", "rgb(237, 243, 246)");
    await expect(page.locator("#error-breakdown-if")).toHaveCSS("background-color", "rgb(255, 255, 255)");
    await expect(page.locator("#if-tbody .err-pop").first()).toHaveCSS("background-color", "rgb(255, 255, 255)");
    await page.locator("#theme-select").selectOption("dark");
    await expect(trafficCard).toHaveCSS("background-color", "rgba(15, 23, 42, 0.6)");
    await page.request.delete("/api/device/192.0.2.253");
});

test("traffic window controls remain available for empty results and errors", async ({ page }) => {
    const ip = "192.0.2.240";
    await page.request.post("/api/discovery/register", { data: [{ ip, name: "traffic-window-test", community: "public" }] });
    try {
        await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
        await page.route(`**/api/device/${ip}`, route => route.fulfill({ json: {
            ip, name: "traffic-window-test", status: "online", metrics: [], alerts: [], spikes: [],
            interfaces: [{ if_index: 1, if_name: "Gi0/1", link_status: "up", metrics: {} }],
        } }));
        const windows: string[] = [];
        let failedRequests = 0;
        await page.route("**/api/flow/analytics*", route => {
            const window = new URL(route.request().url()).searchParams.get("window") || "";
            windows.push(window);
            if (window === "5m") return route.fulfill(++failedRequests === 1
                ? { status: 500, json: { error: "Flow query failed" } }
                : { json: { error: "Repository unavailable" } });
            return route.fulfill({ json: {
                summary: { total_bps: 800, total_pps: 1, active_flows: 1, top_protocol: "TCP" },
                protocols: window === "1h" ? [] : [{ protocol: "TCP", percentage: 100, bps: 800, if_index: 1 }],
                applications: [], top_sources: [], top_destinations: [], top_talkers: [], timeseries: [],
            } });
        });
        await page.goto(`/device/${ip}`);
        const section = page.locator("#traffic-protocols-section");
        await expect(section).toBeVisible();
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).toContainText("TCP");

        await section.locator("[data-window='1h']").focus();
        await page.keyboard.press("Enter");
        await expect(section).toBeVisible();
        await expect(section.locator(".traffic-empty")).toHaveText("No flow records for the selected window or interfaces.");
        await expect(section.locator("[data-window='1h']")).toHaveAttribute("aria-pressed", "true");
        await expect(section.locator("[data-window='1h']")).toBeFocused();
        await section.locator("[data-window='5m']").click();
        await expect(section.locator("[role='alert']")).toContainText("Flow query failed");
        await section.locator("[data-window='5m']").click();
        await expect(section.locator("[role='alert']")).toContainText("Repository unavailable");
        await expect(section.locator("[data-window='24h']")).toBeVisible();
        await section.locator("[data-window='24h']").click();
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).toContainText("TCP");
        await expect(section.locator("h3").first()).toContainText("24h");

        await section.locator("#traffic-pause").click();
        await expect(section.locator("#traffic-pause")).toHaveText("Resume");
        await section.locator("[data-window='1h']").click();
        await expect(section.locator(".traffic-empty")).toBeVisible();
        expect(windows.filter(window => window === "1h")).toHaveLength(2);
        await section.locator("#traffic-pause").click();
        await expect(section.locator("#traffic-pause")).toHaveText("Pause");
        await section.locator("[data-window='24h']").click();
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).toContainText("TCP");

        await page.evaluate(() => window.selectAllInterfaces?.(false));
        await page.evaluate(() => window.refreshTrafficProtocols?.());
        await expect(section.locator(".traffic-empty")).toBeVisible();
        await expect(section.locator("[data-window='60s']")).toBeVisible();
        await page.evaluate(() => window.selectAllInterfaces?.(true));
        await page.evaluate(() => window.refreshTrafficProtocols?.());
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).toContainText("TCP");
    } finally {
        await page.request.delete(`/api/device/${ip}`);
    }
});

test("traffic panel appears after flow data arrives", async ({ page }) => {
    const ip = "192.0.2.242";
    await page.request.post("/api/discovery/register", { data: [{ ip, name: "traffic-empty-test", community: "public" }] });
    try {
        await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
        await page.route(`**/api/device/${ip}`, route => route.fulfill({ json: {
            ip, name: "traffic-empty-test", status: "online", metrics: [], alerts: [], spikes: [], interfaces: [],
        } }));
        let hasData = false;
        let requests = 0;
        await page.route("**/api/flow/analytics*", route => {
            requests++;
            return route.fulfill({ json: {
                protocols: hasData ? [{ protocol: "TCP", percentage: 100, bps: 800 }] : [],
                top_talkers: [], applications: [], top_sources: [], top_destinations: [], timeseries: [],
            } });
        });
        await page.goto(`/device/${ip}`);
        await expect.poll(() => requests).toBeGreaterThan(0);
        const section = page.locator("#traffic-protocols-section");
        await expect(section).toBeHidden();
        hasData = true;
        await expect.poll(async () => {
            await page.evaluate(() => window.refreshTrafficProtocols?.());
            return section.isVisible();
        }).toBe(true);
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).toContainText("TCP");
    } finally {
        await page.request.delete(`/api/device/${ip}`);
    }
});

test("traffic window changes ignore a delayed response for an older selection", async ({ page }) => {
    const ip = "192.0.2.241";
    await page.request.post("/api/discovery/register", { data: [{ ip, name: "traffic-race-test", community: "public" }] });
    try {
        await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
        await page.route(`**/api/device/${ip}`, route => route.fulfill({ json: {
            ip, name: "traffic-race-test", status: "online", metrics: [], alerts: [], spikes: [], interfaces: [],
        } }));
        let releaseOld: (() => void) | undefined;
        let oldFinished = false;
        await page.route("**/api/flow/analytics*", async route => {
            const window = new URL(route.request().url()).searchParams.get("window");
            if (window === "1h") await new Promise<void>(resolve => { releaseOld = resolve; });
            try {
                await route.fulfill({ json: {
                    protocols: [{ protocol: window === "1h" ? "OLD" : "TCP", percentage: 100, bps: 800 }],
                    top_talkers: [], applications: [], top_sources: [], top_destinations: [], timeseries: [],
                } });
            } finally {
                if (window === "1h") oldFinished = true;
            }
        });
        await page.goto(`/device/${ip}`);
        const section = page.locator("#traffic-protocols-section");
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).toContainText("TCP");
        await section.locator("[data-window='1h']").click();
        await expect.poll(() => typeof releaseOld).toBe("function");
        await section.locator("[data-window='24h']").click();
        await expect(section.locator("[data-window='24h']")).toHaveAttribute("aria-pressed", "true");
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).toContainText("TCP");
        releaseOld!();
        await expect.poll(() => oldFinished).toBe(true);
        await expect(section.locator(".traffic-protocol-card .traffic-legend")).not.toContainText("OLD");
        await expect(section.locator("h3").first()).toContainText("24h");
    } finally {
        await page.request.delete(`/api/device/${ip}`);
    }
});

test("discovery progress and result banners use light status colors", async ({ page }) => {
    await page.goto("/discovery");
    await page.evaluate(() => {
        const progress = document.querySelector<HTMLElement>("#scan-progress")!;
        progress.style.display = "block";
        const error = document.querySelector<HTMLElement>("#scan-error")!;
        error.style.display = "block";
        const result = document.querySelector<HTMLElement>("#register-result")!;
        result.className = "reg-success";
        result.style.display = "block";
    });
    await page.locator("#theme-select").selectOption("light");
    await expect(page.locator(".progress-bar-track")).toHaveCSS("background-color", "rgb(226, 232, 240)");
    await expect(page.locator("#progress-stats")).toHaveCSS("color", "rgb(51, 65, 85)");
    await expect(page.locator("#scan-error")).toHaveCSS("background-color", "rgb(254, 242, 242)");
    await expect(page.locator("#register-result")).toHaveCSS("background-color", "rgb(240, 253, 244)");
    await page.locator("#theme-select").selectOption("dark");
    await expect(page.locator(".progress-bar-track")).toHaveCSS("background-color", "rgb(15, 23, 42)");
});

test("active diagnostics panel and port dialog adapt to light mode", async ({ page }) => {
    await page.goto("/diagnostics");
    await page.locator("#theme-select").selectOption("light");
    await page.evaluate(() => window.openActiveDiagnostic?.("127.0.0.1", "ping"));
    const panel = page.locator("#active-diagnostic-panel");
    await expect(panel).toHaveCSS("background-color", "rgb(255, 255, 255)");
    await expect(panel.locator("#active-diagnostic-output")).toHaveCSS("color", "rgb(51, 65, 85)");
    await page.evaluate(() => window.openActiveDiagnosticWithPortPrompt?.("127.0.0.1", "port", 80));
    const dialog = page.locator(".diag-port-dialog");
    await expect(dialog).toHaveCSS("background-color", "rgb(255, 255, 255)");
    await expect(dialog.locator("input")).toHaveCSS("color", "rgb(21, 35, 55)");
    await page.locator(".diag-port-dialog [data-cancel]").click();
});

test("numeric template metrics render exact values and explicit errors safely", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.route("**/api/device/*", (route) => route.fulfill({ json: { interfaces: [], metrics: [] } }));
    await page.goto("/");
    await page.evaluate(() => {
        document.body.insertAdjacentHTML("beforeend", "<div id='template-metrics'></div>");
    });
    await page.addScriptTag({ url: "/static/js/device-detail.js" });
    await expect(page.locator("#template-metrics")).toHaveText("No numeric metrics configured for this device.");
    await page.addScriptTag({
        content: `TracePulseDeviceDetail.renderTemplateMetrics([
        {key:"cpu",label:"<img src=x onerror=alert(1)>",unit:"percent",data_type:"gauge",oid:"1.3.6.1.2.1.1.3.0",value:0,value_text:"0"},
        {key:"packets",label:"Packets",unit:"count",data_type:"counter",oid:"1.3.6.1.2.1.1.3.0",value:9007199254740992,value_text:"9007199254740993"},
        {key:"missing",label:"Missing",unit:"celsius",data_type:"gauge",oid:"1.3.6.1.2.1.1.3.0",value:null,error:"OID <unavailable>"}
    ]);` });
    const metrics = page.locator("#template-metrics");
    await expect(metrics.locator(".hardware-card")).toHaveCount(3);
    await expect(metrics.locator("[data-metric-key='cpu']")).toContainText("0 percent");
    await expect(metrics.locator("[data-metric-key='cpu']")).toContainText("<img src=x onerror=alert(1)>");
    await expect(metrics.locator("img")).toHaveCount(0);
    await expect(metrics.locator("[data-metric-key='packets']")).toContainText("9007199254740993 count");
    await expect(metrics.locator("[data-metric-key='missing']")).toContainText("N/A");
    await expect(metrics.getByRole("alert")).toHaveText("OID <unavailable>");
    await page.addScriptTag({ content: `TracePulseDeviceDetail.renderTemplateMetrics([], "SNMP unavailable");` });
    await expect(metrics.getByRole("alert")).toHaveText("SNMP unavailable");
    await page.addScriptTag({ content: `TracePulseDeviceDetail.renderTemplateMetrics([]);` });
    await expect(metrics).toHaveText("No numeric metrics configured for this device.");
});

test("SNMP settings show the template disclaimer in English and Japanese", async ({ page }) => {
    await page.goto("/settings/snmp");
    const disclaimer = page.locator("[data-i18n='snmp_template_disclaimer']");
    await expect(disclaimer).toContainText("TraceWorks Co., Ltd. assumes no liability");
    await page.evaluate(() => window.setLanguage?.("ja"));
    await expect(disclaimer).toContainText("EULA");
    await expect(disclaimer).toContainText("無許可アクセス");
});

test("setup guide appears only for empty monitoring and remembers Skip", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.goto("/");
    const guide = page.locator("#setup-guide");
    await expect(guide).toBeVisible();
    await expect(guide.locator("h2")).toHaveText("Choose Language");
    await expect(guide).not.toContainText("言語");
    await guide.locator("#setup-language").selectOption("en");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(guide.locator("h2")).toHaveText("Welcome to TracePulse");
    expect(await page.evaluate(() => localStorage.getItem("tracepulse-lang"))).toBe("en");
    const bounds = await guide.boundingBox();
    expect(bounds!.x + bounds!.width / 2).toBeCloseTo(page.viewportSize()!.width / 2, 0);
    expect(bounds!.y + bounds!.height / 2).toBeCloseTo(page.viewportSize()!.height / 2, 0);
    await guide.getByRole("button", { name: "Skip", exact: true }).click();
    await expect(guide).not.toBeVisible();
    await expect(page.locator(".setup-launch")).toBeHidden();
    expect(await page.evaluate(() => localStorage.getItem("tracepulse-onboarding-v1"))).toBe("done");
    await page.reload();
    await expect(guide).not.toBeVisible();
    await expect(page.locator(".setup-launch")).toBeHidden();
    await page.goto("/settings");
    const launch = page.getByRole("button", { name: "Setup Guide", exact: true });
    await launch.click();
    await expect(guide).toBeVisible();
    await expect(guide.locator("#setup-language")).toHaveCount(0);
    await expect(guide.locator("h2")).toHaveText("Welcome to TracePulse");
    await page.keyboard.press("Escape");
    await expect(guide).not.toBeVisible();
    await expect(launch).toBeFocused();
});

test("setup guide does not interrupt configured devices or failed initial checks", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [{ ip: "192.0.2.1" }] }));
    await page.goto("/");
    await expect(page.locator(".setup-launch")).toBeVisible();
    await expect(page.locator("#setup-guide")).not.toBeVisible();
    await page.route("**/api/devices", (route) => route.fulfill({ status: 500, json: { error: "unavailable" } }));
    await page.reload();
    await expect(page.locator(".setup-launch")).toBeVisible();
    await expect(page.locator("#setup-guide")).not.toBeVisible();
    await page.getByRole("button", { name: "Setup Guide", exact: true }).click();
    await expect(page.locator("#setup-guide h2")).toHaveText("Welcome to TracePulse");
    await expect(page.locator("#setup-language")).toHaveCount(0);
});

test("setup guide discovers and registers only selected devices then finishes", async ({ page }) => {
    let registered: unknown;
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.route("**/api/discovery/scan", async (route) => {
        const body = new URLSearchParams(route.request().postData() || "");
        expect(body.get("cidr")).toBe("192.0.2.0/24");
        expect(body.get("community")).toBe("test-secret");
        expect(body.get("max_hosts")).toBe("254");
        await route.fulfill({ json: { job_id: "setup-test" } });
    });
    await page.route("**/api/discovery/scan/setup-test", (route) => route.fulfill({ json: { status: "done", scanned: 254, total: 254, devices: [{ ip: "192.0.2.1", name: "<router>" }, { ip: "192.0.2.2", name: "switch" }] } }));
    await page.route("**/api/discovery/register", async (route) => {
        registered = route.request().postDataJSON();
        await route.fulfill({ json: { registered: ["192.0.2.1"], skipped: [], errors: [] } });
    });
    await page.goto("/");
    const guide = page.locator("#setup-guide");
    await guide.locator("#setup-language").selectOption("en");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await guide.getByRole("button", { name: "Next", exact: true }).click();
    await guide.locator("#setup-cidr").fill("192.0.2.0/24");
    await guide.locator("#setup-community").fill("test-secret");
    await guide.getByRole("button", { name: "Discover", exact: true }).click();
    await expect(guide.locator(".setup-device")).toHaveCount(2);
    await expect(guide.locator(".setup-device").first()).toContainText("<router>");
    await guide.locator(".setup-device input").nth(1).uncheck();
    await guide.getByRole("button", { name: "Register selected devices" }).click();
    await expect(guide.locator("h2")).toHaveText("Alerts (optional)");
    expect(registered).toEqual([{ ip: "192.0.2.1", name: "<router>", community: "test-secret" }]);
    await expect(guide).toContainText("Configure Slack, Teams, Syslog, Webhook, or SMTP delivery in Settings");
    await guide.getByRole("button", { name: "Finish", exact: true }).click();
    await expect(page.locator(".setup-launch")).toBeHidden();
    await page.reload();
    await expect(guide).not.toBeVisible();
    await expect(page.locator(".setup-launch")).toBeHidden();
    expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain("test-secret");
});

test("setup guide validates ranges and recovers from discovery and registration failures", async ({ page }) => {
    let attempts = 0;
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.route("**/api/discovery/scan", (route) => {
        attempts++;
        return route.fulfill(attempts === 1 ? { status: 500, json: { error: "scan unavailable" } } : { json: { job_id: "retry" } });
    });
    await page.route("**/api/discovery/scan/retry", (route) => route.fulfill({ json: { status: "done", devices: [{ ip: "192.0.2.1" }, { ip: "192.0.2.2" }] } }));
    let registrations = 0;
    await page.route("**/api/discovery/register", (route) => {
        registrations++;
        return route.fulfill(registrations === 1 ? { json: { registered: ["192.0.2.1"], skipped: [], errors: ["device limit reached"] } } : { json: { registered: [], skipped: ["192.0.2.2"], errors: [] } });
    });
    await page.goto("/");
    const guide = page.locator("#setup-guide");
    await guide.locator("#setup-language").selectOption("en");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await guide.getByRole("button", { name: "Next", exact: true }).click();
    await guide.locator("#setup-cidr").fill("999.0.0.0/24");
    await guide.getByRole("button", { name: "Discover", exact: true }).click();
    await expect(guide.getByRole("alert")).toContainText("valid IPv4 CIDR");
    expect(attempts).toBe(0);
    await guide.locator("#setup-cidr").fill("192.0.2.0/24");
    await guide.getByRole("button", { name: "Discover", exact: true }).click();
    await expect(guide.getByRole("alert")).toContainText("scan unavailable");
    await guide.getByRole("button", { name: "Discover", exact: true }).click();
    await expect(guide.locator(".setup-device")).toHaveCount(2);
    await guide.getByRole("button", { name: "Register selected devices" }).click();
    await expect(guide.getByRole("alert")).toContainText("device limit reached");
    await expect(guide.locator("h2")).toHaveText("Discover and register devices");
    await expect(guide.locator(".setup-device")).toHaveCount(1);
    await expect(guide.locator(".setup-device")).toContainText("192.0.2.2");
    await guide.getByRole("button", { name: "Register selected devices" }).click();
    await expect(guide.locator("h2")).toHaveText("Alerts (optional)");
});

test("setup guide can be skipped during polling without stale results", async ({ page }) => {
    let polls = 0;
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.route("**/api/discovery/scan", (route) => route.fulfill({ json: { job_id: "running" } }));
    await page.route("**/api/discovery/scan/running", (route) => { polls++; return route.fulfill({ json: { status: "running", scanned: 1, total: 254 } }); });
    await page.goto("/");
    const guide = page.locator("#setup-guide");
    await guide.locator("#setup-language").selectOption("en");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await guide.getByRole("button", { name: "Next", exact: true }).click();
    await guide.locator("#setup-cidr").fill("192.0.2.0/24");
    await guide.getByRole("button", { name: "Discover", exact: true }).click();
    await expect(guide.locator("#setup-status")).toContainText("1 / 254");
    await guide.getByRole("button", { name: "Skip", exact: true }).click();
    await expect(page.locator(".setup-launch")).toBeHidden();
    await page.goto("/settings");
    await page.getByRole("button", { name: "Setup Guide", exact: true }).click();
    await expect(guide.locator("h2")).toHaveText("Welcome to TracePulse");
    await page.clock.install();
    await page.clock.fastForward(5000);
    expect(polls).toBe(1);
    await expect(guide.locator("h2")).toHaveText("Welcome to TracePulse");
});

test("setup guide supports Japanese and small viewports with keyboard focus", async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 667 });
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.goto("/");
    const guide = page.locator("#setup-guide");
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(guide.locator("#setup-language")).toBeFocused();
    await expect(guide.locator("h2")).toHaveText("Choose Language");
    await expect(guide).not.toContainText("言語");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(guide.locator("h2")).toHaveText("Choose Language");
    await guide.locator("#setup-language").selectOption("ja");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "ja");
    await expect(page.locator("nav")).toContainText("ダッシュボード");
    await expect(page.locator("#dash-tbody")).toContainText("探索");
    expect(await page.evaluate(() => localStorage.getItem("tracepulse-lang"))).toBe("ja");
    await expect(guide.locator("h2")).toHaveText("TracePulseへようこそ");
    await expect(guide.getByRole("button", { name: "戻る", exact: true })).toBeVisible();
    await guide.getByRole("button", { name: "戻る", exact: true }).click();
    await expect(guide.locator("h2")).toHaveText("Choose Language");
    await expect(guide.getByLabel("Language", { exact: true })).toBeVisible();
    await expect(guide.getByRole("button", { name: "Continue", exact: true })).toBeVisible();
    await guide.locator("#setup-language").selectOption("en");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(guide.locator("h2")).toHaveText("Welcome to TracePulse");
    await guide.getByRole("button", { name: "Back", exact: true }).click();
    await guide.locator("#setup-language").selectOption("ja");
    await guide.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(page.locator("html")).toHaveAttribute("lang", "ja");
    await expect(guide.locator("h2")).toHaveText("TracePulseへようこそ");
    await guide.getByRole("button", { name: "次へ", exact: true }).click();
    await page.keyboard.press("Tab");
    await expect(guide.locator("#setup-cidr")).toBeFocused();
    await expect(guide.locator("#setup-community")).toHaveAttribute("type", "password");
    const bounds = await guide.boundingBox();
    expect(bounds!.x).toBeGreaterThanOrEqual(0);
    expect(bounds!.y).toBeGreaterThan(0);
    expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(375);
    expect(await guide.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBeTruthy();
    await guide.getByRole("button", { name: "登録せずに次へ", exact: true }).click();
    await guide.getByRole("link", { name: "アラート設定へ" }).click();
    await expect(page).toHaveURL(/\/settings$/);
    await expect(guide).not.toBeVisible();
    await page.getByRole("button", { name: "セットアップガイド", exact: true }).click();
    await expect(guide.locator("h2")).toHaveText("TracePulseへようこそ");
    await expect(guide.locator("#setup-language")).toHaveCount(0);
});

test("setup guide language selection can be dismissed without changing the language", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.goto("/");
    const guide = page.locator("#setup-guide");
    await expect(guide.locator("#setup-language")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(guide).not.toBeVisible();
    expect(await page.evaluate(() => localStorage.getItem("tracepulse-lang"))).toBeNull();
    await page.reload();
    await expect(page.locator(".setup-launch")).toBeHidden();
    await expect(guide).not.toBeVisible();
    await page.goto("/settings");
    await page.getByRole("button", { name: "Setup Guide", exact: true }).click();
    await expect(guide.locator("h2")).toHaveText("Welcome to TracePulse");
    await expect(guide.locator("#setup-language")).toHaveCount(0);
});

test("setup guide closes a manual dashboard launch without leaving focus on a hidden button", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [{ ip: "192.0.2.1" }] }));
    await page.goto("/");
    await page.getByRole("button", { name: "Setup Guide", exact: true }).click();
    await page.keyboard.press("Escape");
    await expect(page.locator(".setup-launch")).toBeHidden();
    await expect(page.locator("main h1")).toBeFocused();
    await page.reload();
    await expect(page.locator(".setup-launch")).toBeHidden();
});

test("dashboard loads compiled frontend assets without console errors", async ({ page }) => {
    const consoleErrors: string[] = [];
    page.on("console", (message) => {
        if (message.type() === "error") consoleErrors.push(message.text());
    });

    const response = await page.goto("/");
    expect(response?.ok()).toBeTruthy();
    await expect(page.locator("body")).toHaveAttribute("data-title-key", "dashboard_title");
    await expect(page.locator("#dash-table")).toBeVisible();
    await expect(page.locator("nav .brand")).toHaveAttribute("href", "/");
    await expect(page.locator("nav .brand")).toHaveAttribute("aria-label", "TracePulse");
    await expect(page.locator("nav .brand-logo-dark")).toHaveAttribute("src", "/static/brand/tracepulse-logo.svg?v=4");
    await expect(page.locator("nav .brand-logo-light")).toHaveAttribute("src", "/static/brand/tracepulse-logo-light.svg?v=4");
    await expect(page.locator("nav .brand-logo-dark")).toHaveCSS("height", "30px");
    await expect(page.locator("nav .brand-name")).toHaveText("TracePulse");
    await expect(page.locator("nav .brand-name-trace")).toHaveCSS("color", "rgb(0, 210, 255)");
    await expect(page.locator("nav .brand-name-pulse")).toHaveCSS("color", "rgb(16, 185, 129)");
    await expect(page.locator("nav .brand")).toHaveCSS("gap", "10px");
    await expect(page.locator("nav .brand-name")).toHaveCSS("font-size", "19px");
    await expect(page.locator("nav .brand-name")).toHaveCSS("font-weight", "700");
    await page.evaluate(() => { document.documentElement.dataset.theme = "dark"; });
    await expect(page.locator("nav .brand-logo-dark")).toBeVisible();
    await expect(page.locator("nav .brand-logo-light")).toBeHidden();
    await expect(page.locator("nav .brand-logo-dark")).toHaveCSS("filter", "none");
    await page.evaluate(() => { document.documentElement.dataset.theme = "light"; });
    await expect(page.locator("nav .brand-logo-dark")).toBeHidden();
    await expect(page.locator("nav .brand-logo-light")).toBeVisible();
    await expect(page.locator("nav .brand-logo-light")).toHaveCSS("filter", "none");
    await expect(page.locator("nav .brand-name-trace")).toHaveCSS("color", "rgb(30, 41, 59)");
    await expect(page.locator("nav .brand-name-pulse")).toHaveCSS("color", "rgb(0, 184, 148)");
    await expect(page.locator("link[rel='icon'][type='image/svg+xml']")).toHaveAttribute("href", "/favicon.svg?v=3");
    await expect(page.locator("link[rel='icon'][media='(prefers-color-scheme: light)']")).toHaveAttribute("href", "/favicon.ico?v=3");
    await expect(page.locator("link[rel='icon'][media='(prefers-color-scheme: dark)']")).toHaveAttribute("href", "/favicon-dark.ico?v=3");
    await expect(page.locator("link[rel='apple-touch-icon']")).toHaveAttribute("href", "/apple-touch-icon.png?v=3");
    await expect(page.locator("script[src^='/static/js/dashboard.js']")).toHaveCount(1);
    await expect(page.locator("script[src^='/static/js/i18n.js']")).toHaveCount(1);
    expect((await page.request.get("/favicon.ico?v=3")).headers()["content-type"]).toContain("image/x-icon");
    expect((await page.request.get("/favicon-dark.ico?v=3")).headers()["content-type"]).toContain("image/x-icon");
    const svgFavicon = await page.request.get("/favicon.svg");
    expect(svgFavicon.headers()["content-type"]).toContain("image/svg+xml");
    expect(await svgFavicon.text()).toContain("prefers-color-scheme: dark");
    expect((await page.request.get("/apple-touch-icon.png")).headers()["content-type"]).toContain("image/png");
    expect((await page.request.get("/static/brand/tracepulse-logo.svg")).headers()["content-type"]).toContain("image/svg+xml");
    const lightLogo = await page.request.get("/static/brand/tracepulse-logo-light.svg");
    expect(lightLogo.headers()["content-type"]).toContain("image/svg+xml");
    expect(await lightLogo.text()).toContain("#00B894");
    expect(consoleErrors).toEqual([]);
});

test("favicon assets contain the new symbol and render in both color schemes", async ({ page }) => {
    await page.goto("/");
    for (const filename of ["favicon.ico", "favicon-dark.ico"]) {
        const response = await page.request.get(`/${filename}?v=3`);
        expect(response.ok()).toBeTruthy();
        const ico = await response.body();
        expect(ico.readUInt16LE(2)).toBe(1);
        expect(ico.readUInt16LE(4)).toBe(3);
        expect([0, 1, 2].map(index => ico.readUInt8(6 + index * 16))).toEqual([16, 32, 48]);
    }
    const touch = await (await page.request.get("/apple-touch-icon.png?v=3")).body();
    expect(touch.readUInt32BE(16)).toBe(180);
    expect(touch.readUInt32BE(20)).toBe(180);
    for (const theme of ["light", "dark"] as const) {
        await page.emulateMedia({ colorScheme: theme });
        await page.evaluate(value => window.setTheme?.(value), theme);
        const coloredPixels = await page.evaluate(async theme => {
            const image = new Image();
            image.src = "/favicon.svg?v=3";
            await image.decode();
            const canvas = document.createElement("canvas");
            canvas.width = canvas.height = 64;
            const context = canvas.getContext("2d")!;
            context.drawImage(image, 0, 0, 64, 64);
            const pixels = context.getImageData(0, 0, 64, 64).data;
            const expected = theme === "light" ? [0, 184, 148] : [16, 185, 129];
            let count = 0;
            for (let index = 0; index < pixels.length; index += 4) {
                if (pixels[index] === expected[0] && pixels[index + 1] === expected[1]
                    && pixels[index + 2] === expected[2] && pixels[index + 3] === 255) count++;
            }
            return count;
        }, theme);
        expect(coloredPixels).toBeGreaterThan(0);
    }
});

test("Community logos render in both themes without changing navigation size", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
    await page.goto("/");
    for (const width of [1280, 375]) {
        await page.setViewportSize({ width, height: 900 });
        let brandWidth: number | undefined;
        for (const theme of ["dark", "light"]) {
            await page.evaluate((value) => window.setTheme?.(value), theme);
            const logo = page.locator(`nav .brand-logo-${theme}`);
            await expect(logo).toBeVisible();
            await expect(logo).toHaveCSS("height", width === 375 ? "26px" : "30px");
            await expect.poll(() => logo.evaluate(element => (element as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
            const bounds = await page.locator("nav .brand").boundingBox();
            if (brandWidth === undefined) brandWidth = bounds!.width;
            else expect(bounds!.width).toBe(brandWidth);
            const controls = await page.locator("nav .nav-controls").boundingBox();
            expect(bounds!.x).toBeGreaterThanOrEqual(0);
            expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(controls!.x);
            expect(controls!.x + controls!.width).toBeLessThanOrEqual(width);
        }
    }
});

test("interface diagnostic badges reject untrusted status values", async ({ page }) => {
    await page.goto("/");
    await page.addScriptTag({ url: "/static/js/device-detail.js" });
    const markup = await page.evaluate(() => {
        const tbody = document.createElement("tbody");
        tbody.id = "if-tbody";
        document.body.append(tbody);
        window.renderInterfaces?.([
            { if_index: 1, if_name: "uplink", link_status: "up", health_status: "l1_error" },
            { if_index: 2, if_name: "untrusted", link_status: "up", health_status: "unknown' onmouseover='alert(1)" },
        ]);
        return tbody.innerHTML;
    });
    expect(markup).toContain("diagnostic-badge l1_error");
    expect(markup).toContain("L1 Error");
    expect(markup).toContain("diagnostic-badge down");
    expect(markup).not.toContain("onmouseover");
    expect(markup).not.toContain("diagnostic-badge unknown");
    await expect(page.locator("#if-tbody [onmouseover]")).toHaveCount(0);
    await expect(page.locator("#if-tbody .diagnostic-badge.down")).toHaveText("Down");
});

test("Community settings expose standard notification destinations", async ({ page, request }) => {
    await page.goto("/settings");
    await page.locator("[data-settings-tab-button='notifications']").click();
    await expect(page.locator(".destination-grid")).toBeVisible();
    for (const language of ["ja", "en"]) {
        await page.evaluate(value => window.applyLanguage?.(value), language);
        await expect(page.locator(".destination-card").first()).toContainText(language === "ja" ? "無効" : "Disabled");
        await expect(page.locator(".destination-card")).toHaveCount(5);
        await expect(page.locator("#smtp_starttls")).toBeHidden();
        await page.locator("#smtp_enabled").check();
        await expect(page.locator("#smtp_starttls")).toBeVisible();
        await page.locator("#smtp_enabled").uncheck();
        await expect(page.locator("#smtp_starttls")).toBeHidden();
    }
    await expect(page.locator("script[src='/static/js/notifications.js']")).toHaveCount(1);
    expect((await request.get("/static/js/notifications.js")).status()).toBe(200);
    const response = await request.get("/api/notifications");
    expect(response.status()).toBe(200);
    const settings = await response.json();
    for (const channel of ["slack", "teams", "syslog", "webhook", "smtp"]) {
        expect(settings[channel]).toBeDefined();
    }
});

test("dashboard alert table scrolls within the mobile viewport", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/");
    await expect(page.locator(".dashboard-alert-scroll")).toHaveCSS("overflow-x", "auto");
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});

test("threshold validation shows field errors and a fixed toast at the focused input", async ({ page }) => {
    await page.addInitScript(() => {
        localStorage.setItem("tracepulse-onboarding-v1", "done");
        localStorage.setItem("tracepulse-lang", "ja");
    });
    let saves = 0;
    await page.route("**/api/settings", async route => {
        saves++;
        await route.fulfill({ json: { ok: true } });
    });
    await page.goto("/settings");
    const warning = page.locator("#cpu_warning");
    const critical = page.locator("#cpu_critical");
    const toast = page.locator("#toast-err");
    for (const width of [1280, 375]) {
        await page.setViewportSize({ width, height: 900 });
        for (const theme of ["dark", "light"]) {
            await page.locator("#theme-select").selectOption(theme);
            await page.evaluate(() => window.resetDefaults?.());
            await warning.fill("90");
            await critical.fill("80");
            await critical.press("Tab");
            await expect(warning).toHaveAttribute("aria-invalid", "true");
            await expect(critical).toHaveAttribute("aria-invalid", "true");
            await expect(warning).toHaveCSS("border-top-color", "rgb(239, 68, 68)");
            await expect(page.locator("#cpu_warning-error")).toHaveText("WarningはCritical未満の値を指定してください。");
            await expect(page.locator("#cpu_critical-error")).toHaveText("CriticalはWarningより大きい値を指定してください。");
            await expect(warning).toHaveAttribute("aria-describedby", /cpu_warning-error/);
            const before = saves;
            await page.getByRole("button", { name: "設定を保存", exact: true }).click();
            expect(saves).toBe(before);
            await expect(warning).toBeFocused();
            await expect(warning).toBeInViewport();
            await expect(page.locator("#cpu_warning-error")).toBeInViewport();
            await expect(toast).toHaveText("0 < Warning < Critical <= 100 を満たす%値を入力してください。");
            await expect(toast).toBeInViewport();
            await expect(page.locator(".settings-toasts")).toHaveCSS("position", "fixed");
            const top = (await toast.boundingBox())!.y;
            await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
            await expect(toast).toBeInViewport();
            expect(Math.abs((await toast.boundingBox())!.y - top)).toBeLessThanOrEqual(1);
            await warning.scrollIntoViewIfNeeded();
            await page.screenshot({ path: `test-results/settings-validation-${width}-${theme}.png`, fullPage: false });
            await warning.fill("70");
            await expect(warning).toHaveAttribute("aria-invalid", "false");
            await expect(critical).toHaveAttribute("aria-invalid", "false");
            await expect(page.locator("#cpu_warning-error")).toBeHidden();
            await warning.fill("0");
            await warning.press("Tab");
            await expect(page.locator("#cpu_warning-error")).toHaveText("0.01以上100以下の%値を、小数第2位までで入力してください。");
            await warning.fill("70");
            await page.getByRole("button", { name: "設定を保存", exact: true }).click();
            await expect(page.locator("#toast-ok")).toBeInViewport();
            await expect(toast).toBeHidden();
            expect(saves).toBe(before + 1);
        }
    }
});

test("metric settings use percentages and validate Warning before saving", async ({ page }) => {
    let payload: any;
    let saves = 0;
    await page.route("**/api/settings", async (route) => {
        saves++;
        payload = route.request().postDataJSON();
        await route.fulfill({ json: { ok: true } });
    });
    await page.goto("/settings");
    await page.evaluate(() => window.resetDefaults?.());
    await expect(page.locator(".metric-thresholds input")).toHaveCount(8);
    await expect(page.locator("#error_rate_warning")).toHaveValue("5");
    await expect(page.locator("#error_rate_critical")).toHaveValue("10");
    await page.locator("#error_rate_warning").fill("1");
    await page.locator("#error_rate_critical").fill("2");
    await page.locator("#cpu_warning").fill("95");
    await page.locator("#cpu_critical").fill("90");
    await page.getByRole("button", { name: "Save Settings", exact: true }).click();
    await expect(page.locator("#toast-err")).toBeVisible();
    expect(saves).toBe(0);
    await page.locator("#cpu_warning").fill("80");
    await page.getByRole("button", { name: "Save Settings", exact: true }).click();
    await expect(page.locator("#toast-ok")).toBeVisible();
    expect(payload.error_rate).toEqual({ warning: 1, critical: 2 });
    expect(payload.cpu).toEqual({ warning: 80, critical: 90 });
    expect(payload).not.toHaveProperty("error_rate_threshold");
    await expect(page.getByRole("heading", { name: "Health Score (Display Only)" })).toBeVisible();
    await page.setViewportSize({ width: 375, height: 667 });
    await page.evaluate(() => window.setLanguage?.("ja"));
    await expect(page.getByRole("heading", { name: "ヘルススコア（表示専用）" })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBeTruthy();
});

test("monitoring settings reload protects edits and reports errors", async ({ page }) => {
    await page.addInitScript(() => { localStorage.setItem("tracepulse-onboarding-v1", "done"); localStorage.setItem("tracepulse-lang", "en"); });
    let requests = 0;
    let release: (() => void) | undefined;
    let delay = false;
    let fail = false;
    await page.route("**/api/settings", async route => {
        if (route.request().method() === "POST") return route.fulfill({ json: { ok: true } });
        requests++;
        if (delay) await new Promise<void>(resolve => { release = resolve; });
        if (fail) return route.fulfill({ status: 503, json: { error: "unavailable" } });
        return route.fulfill({ json: {
            polling: { interval_seconds: 45 }, display: { timezone: "utc" }, retention: { history_days: 14 },
            alert: { error_rate_threshold: 0.05, spike_threshold: 10, health_warning_threshold: 80, health_critical_threshold: 60,
                cpu: { warning: 77, critical: 88 }, memory: { warning: 80, critical: 90 },
                bandwidth: { warning: 80, critical: 90 }, error_rate: { warning: 5, critical: 10 } },
        } });
    });
    await page.goto("/settings");
    const refresh = page.locator("#settings-refresh");
    const interval = page.locator("#interval");
    await interval.fill("60");
    page.once("dialog", dialog => dialog.dismiss());
    await refresh.click();
    expect(requests).toBe(0);
    await expect(interval).toHaveValue("60");
    delay = true;
    page.once("dialog", dialog => dialog.accept());
    await refresh.click();
    await expect(refresh).toHaveAttribute("data-refresh-state", "loading");
    await expect(page.locator("#settings-save")).toBeDisabled();
    await expect.poll(() => typeof release).toBe("function");
    await interval.fill("65");
    release!();
    await expect(refresh).toHaveAttribute("data-refresh-state", "error");
    await expect(interval).toHaveValue("65");
    await expect(page.locator("#toast-err")).toContainText("Your edits were kept");
    delay = false;
    page.once("dialog", dialog => dialog.accept());
    await refresh.click();
    await expect(refresh).toHaveAttribute("data-refresh-state", "success");
    await expect(interval).toHaveValue("45");
    await expect(page.locator("#cpu_warning")).toHaveValue("77");
    await expect(page.locator("#settings-last-refreshed")).toContainText("Monitoring settings loaded");
    await interval.fill("50");
    await page.locator("#settings-save").click();
    await expect(page.locator("#toast-ok")).toBeVisible();
    let unexpectedDialog = false;
    const rejectUnexpectedDialog = async (dialog: import("@playwright/test").Dialog): Promise<void> => { unexpectedDialog = true; await dialog.dismiss(); };
    page.on("dialog", rejectUnexpectedDialog);
    await refresh.click();
    await expect(refresh).toHaveAttribute("data-refresh-state", "success");
    page.off("dialog", rejectUnexpectedDialog);
    expect(unexpectedDialog).toBe(false);
    fail = true;
    await refresh.click();
    await expect(refresh).toHaveAttribute("data-refresh-state", "error");
    await expect(interval).toHaveValue("45");
    await expect(page.locator("#toast-err")).toContainText("Could not reload");
    await page.evaluate(() => window.setLanguage?.("ja"));
    await expect(refresh).toContainText("監視設定を再読み込み");
    await expect(page.locator("#settings-last-refreshed")).toContainText("監視設定の取得");
    await page.setViewportSize({ width: 375, height: 900 });
    for (const theme of ["dark", "light"]) {
        await page.locator("#theme-select").selectOption(theme);
        await expect(refresh).toBeVisible();
        expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    }
});

test("dashboard health score remains separate from metric alarm status", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({
        json: [
            { ip: "192.0.2.1", name: "cpu-alarm", status: "critical", health_score: 67, health_status: "warning" },
            { ip: "192.0.2.2", name: "unknown-metrics", status: "online", health_score: null },
            { ip: "192.0.2.3' onmouseover='alert(1)", name: "router' onmouseover='alert(1)", status: "online' onmouseover='alert(1)", health_score: 50, health_status: "warning' onmouseover='alert(1)" },
        ]
    }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    const row = page.locator("#dash-tbody tr").filter({ hasText: "cpu-alarm" });
    await expect(row.locator(".status-critical")).toHaveText("Critical");
    await expect(row).toContainText("67/100");
    await expect(row.getByRole("meter")).toHaveAttribute("aria-valuenow", "67");
    await expect(page.locator("#dash-tbody tr").filter({ hasText: "unknown-metrics" }).getByRole("meter")).toHaveCount(0);
    const untrustedRow = page.locator("#dash-tbody tr").filter({ hasText: "router' onmouseover='alert(1)" });
    await expect(untrustedRow.locator("[onmouseover]")).toHaveCount(0);
    await expect(untrustedRow.locator(".status-unknown")).toHaveCount(3);
    await expect(untrustedRow.locator("button")).toHaveAttribute("data-action-device", "192.0.2.3' onmouseover='alert(1)");
    await expect(untrustedRow.locator("button")).toHaveText("Actions");
});

test("dashboard health meters follow API health status across themes and viewports", async ({ page }) => {
    const statuses = ["online", "warning", "critical", "unknown"];
    await page.route("**/api/devices", route => route.fulfill({
        json: statuses.map((health_status, index) => ({
            ip: `192.0.2.${index + 1}`, name: `health-${health_status}`, status: health_status, health_score: [90, 67, 44, 50][index], health_status,
        }))
    }));
    for (const width of [1280, 375]) {
        await page.setViewportSize({ width, height: 900 });
        await page.goto("/");
        await page.evaluate(() => window.refreshDashboard?.());
        const rows = page.locator("#dash-tbody tr");
        await expect(rows).toHaveCount(4);
        for (const theme of ["light", "dark"]) {
            await page.locator("#theme-select").selectOption(theme);
            const colors = theme === "light" ? ["rgb(21, 128, 61)", "rgb(180, 83, 9)", "rgb(185, 28, 28)", "rgb(100, 116, 139)"] : ["rgb(74, 222, 128)", "rgb(251, 191, 36)", "rgb(248, 113, 113)", "rgb(148, 163, 184)"];
            for (const [index, status] of statuses.entries()) {
                const row = rows.filter({ hasText: `health-${status}` });
                const score = row.locator("td").nth(6);
                await expect(score.locator("span").first()).toHaveCSS("color", colors[index]);
                await expect(score.locator(".health-meter-fill")).toHaveCSS("background-color", colors[index]);
                await expect(row.locator("td").nth(5).locator("span")).toHaveCSS("color", colors[index]);
                const meter = row.getByRole("meter");
                await expect(meter).toHaveAttribute("aria-valuemin", "0");
                await expect(meter).toHaveAttribute("aria-valuemax", "100");
                expect(await meter.evaluate(element => {
                    const fill = element.querySelector<HTMLElement>(".health-meter-fill")!;
                    return Math.abs(fill.getBoundingClientRect().width / element.getBoundingClientRect().width * 100 - Number(element.getAttribute("aria-valuenow"))) < 1;
                })).toBeTruthy();
            }
            await page.locator(".dashboard-table-scroll").screenshot({ path: `test-results/health-states-${width}-${theme}.png` });
        }
    }
});

test("discovery result states distinguish offline warnings and unknown across themes", async ({ page }) => {
    const statuses = ["online", "offline", "warning", "critical", "unknown"];
    await page.route("**/api/discovery/scan", route => route.fulfill({ json: { job_id: "status-test", total: 5 } }));
    await page.route("**/api/discovery/scan/status-test", route => route.fulfill({
        json: {
            status: "done", scanned: 5, total: 5, elapsed: 1,
            devices: statuses.map((status, index) => ({ ip: `192.0.2.${index + 1}`, name: `discovered-${status}`, status })),
        }
    }));
    await page.goto("/discovery");
    await page.locator("#cidr").fill("192.0.2.0/29");
    await page.locator("#scan-btn").click();
    const rows = page.locator("#results-body tr");
    await expect(rows).toHaveCount(5);
    for (const width of [1280, 375]) {
        await page.setViewportSize({ width, height: 900 });
        for (const theme of ["light", "dark"]) {
            await page.locator("#theme-select").selectOption(theme);
            const colors = theme === "light" ? ["rgb(21, 128, 61)", "rgb(185, 28, 28)", "rgb(180, 83, 9)", "rgb(185, 28, 28)", "rgb(100, 116, 139)"] : ["rgb(74, 222, 128)", "rgb(248, 113, 113)", "rgb(251, 191, 36)", "rgb(248, 113, 113)", "rgb(148, 163, 184)"];
            for (const [index, status] of statuses.entries()) {
                const state = rows.filter({ hasText: `discovered-${status}` }).locator("td").nth(3).locator("span");
                await expect(state).toHaveText(status);
                await expect(state).toHaveCSS("color", colors[index]);
            }
        }
    }
});

test("health score legend follows boundaries and language changes", async ({ page }) => {
    await page.goto("/settings");
    await page.evaluate(() => window.setLanguage?.("ja"));
    await page.getByLabel("Warning境界値（Healthyとの境目）", { exact: true }).fill("40");
    await page.getByLabel("Critical境界値（Warningとの境目）", { exact: true }).fill("20");
    await expect(page.locator("#legend-healthy")).toHaveText("40 以上 : Healthy (正常)");
    await expect(page.locator("#legend-warning")).toHaveText("20 〜 39 : Warning (警戒)");
    await expect(page.locator("#legend-critical")).toHaveText("20 未満 : Critical (危険)");
    await expect(page.locator("[data-i18n='score_formula_units']")).toContainText("1%は0.01ではなく1として計算");
    await page.locator("#crit_t").fill("0");
    await expect(page.locator("#legend-critical")).toHaveText("0 未満 : Critical (危険)");
    await page.locator("#crit_t").fill("20");
    await page.evaluate(() => window.setLanguage?.("en"));
    await expect(page.locator("#legend-healthy")).toHaveText("40 or above: Healthy (Normal)");
    await expect(page.locator("#legend-warning")).toHaveText("20–39: Warning (Caution)");
    await expect(page.locator("[data-i18n='score_formula_units']")).toContainText("percentages (0–100)");
    await page.setViewportSize({ width: 375, height: 667 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBeTruthy();
    await page.locator("#warn_t").fill("");
    await expect(page.locator("#bar-label")).toBeHidden();
});

test("restarting Ping keeps the latest diagnostic result", async ({ page }) => {
    let requests = 0;
    await page.routeWebSocket("**/ws/diagnostics", (socket) => {
        socket.onMessage(() => {
            requests++;
            socket.send(JSON.stringify({ line: `PING ${requests}: Success - reply in 1ms`, done: true }));
        });
    });
    await page.goto("/");
    await page.addScriptTag({ url: "/static/js/diagnostics.js" });
    const ping = () => page.evaluate(() => (window as any).openActiveDiagnostic("127.0.0.1", "ping"));

    await ping();
    await expect(page.locator("#active-diagnostic-output")).toContainText("PING 1:");
    await ping();
    await expect(page.locator("#active-diagnostic-output")).toContainText("PING 2:");
    await expect(page.locator("#active-diagnostic-output")).not.toContainText("diagnostic connection closed before a response");
});

test("completed basic diagnostics show result cards", async ({ page }) => {
    await page.routeWebSocket("**/ws/diagnostics", (socket) => {
        socket.onMessage((raw) => {
            const request = JSON.parse(String(raw)) as { kind: string };
            const results: Record<string, { line: string; message_type: string; data: Record<string, unknown> }> = {
                ping: { line: "PING 1: Failed - timeout", message_type: "ping_result", data: { target: "127.0.0.1", sent: 5, received: 0, lost: 5, packet_loss_percent: "100%", average_rtt_ms: null, verdict: "NO RESPONSE" } },
                traceroute: { line: "HOP 1: Success - 127.0.0.1 (1ms)", message_type: "traceroute_result", data: { target: "127.0.0.1", hops_probed: 5, responding_hops: 1, verdict: "RESPONSES RECEIVED" } },
                port: { line: "PORT 80: Failed - refused", message_type: "port_result", data: { target: "127.0.0.1:80", status: "UNREACHABLE", message: "Connection refused" } },
            };
            socket.send(JSON.stringify({ ...results[request.kind], done: true }));
        });
    });
    await page.goto("/");
    await page.addScriptTag({ url: "/static/js/diagnostics.js" });
    const run = (kind: string, port?: number) => page.evaluate(({ kind, port }) => (window as any).openActiveDiagnostic("127.0.0.1", kind, port), { kind, port });

    await run("ping");
    await expect(page.locator(".diag-tabs button[data-kind='ping']")).toHaveClass(/active/);
    await expect(page.locator(".diag-tabs button[data-kind='traceroute']")).not.toHaveClass(/active/);
    await expect(page.locator(".diag-result-card h3")).toHaveText("Ping Result");
    await expect(page.locator(".diag-result-card")).toContainText("100%");
    await expect(page.locator(".diag-result-verdict.failed")).toContainText("NO RESPONSE");
    await expect(page.locator(".diag-result-card")).not.toContainText("null");
    await run("traceroute");
    await expect(page.locator(".diag-tabs button[data-kind='traceroute']")).toHaveClass(/active/);
    await expect(page.locator(".diag-tabs button[data-kind='ping']")).not.toHaveClass(/active/);
    await expect(page.locator(".diag-result-card h3")).toHaveText("Traceroute Result");
    await expect(page.locator(".diag-result-card")).toContainText("Responding Hops");
    await run("port", 80);
    await expect(page.locator(".diag-result-card h3")).toHaveText("Port Check Result");
    await expect(page.locator(".diag-result-verdict.failed")).toContainText("UNREACHABLE");
});

test("registered diagnostics show progress and result cards", async ({ page }) => {
    const requestedCounts: number[] = [];
    await page.routeWebSocket("**/ws/diagnostics", (socket) => {
        socket.onMessage((raw) => {
            const request = JSON.parse(String(raw)) as { kind: string; count: number };
            expect(request.kind).toBe("custom_probe");
            requestedCounts.push(request.count);
            socket.send(JSON.stringify({ line: "Probe completed", done: false }));
            socket.send(JSON.stringify({ message_type: "custom_result", data: { target: "127.0.0.1", value: 12.5 }, done: true }));
        });
    });
    await page.goto("/");
    await page.addScriptTag({ path: "frontend/dist/diagnostics.js" });
    await page.evaluate(() => {
        (window as any).registerDiagnosticExtension({
            tabs: [{ kind: "custom_probe", label: "Custom Probe" }],
            resultTitles: { custom_result: "Custom Result" },
            timeouts: { custom_probe: 30_000 },
            counts: { custom_probe: 3 },
            formatValue: (_type: string, key: string, value: unknown) => key === "value" ? `${value}%` : undefined,
        });
        (window as any).openActiveDiagnostic("127.0.0.1", "custom_probe");
    });
    await expect(page.locator(".diag-tabs button[data-kind='custom_probe']")).toBeVisible();
    await expect(page.locator(".diag-result-card h3")).toHaveText("Custom Result");
    await expect(page.locator(".diag-result-card")).toContainText("12.5%");
    await expect(page.locator("#active-diagnostic-output pre")).toContainText("Probe completed");
    expect(requestedCounts).toEqual([3]);
});

test("Ping streams replies from the diagnostics server", async ({ page }) => {
    await page.goto("/");
    await page.addScriptTag({ url: "/static/js/diagnostics.js" });
    await page.evaluate(() => (window as any).openActiveDiagnostic("127.0.0.1", "ping"));
    await expect(page.locator("#active-diagnostic-output")).toContainText("PING 1:");
    await expect(page.locator("#active-diagnostic-output")).toContainText("PING 5:");
    await expect(page.locator(".diag-result-card h3")).toHaveText("Ping Result");
    await expect(page.locator(".diag-result-card")).toContainText("Packet Loss Percent");
});

test("Port Check and Traceroute return result cards from the server", async ({ page, baseURL }) => {
    const tracerouteRequests: Array<{ count: number }> = [];
    page.on("websocket", (socket) => {
        socket.on("framesent", (frame) => {
            const request = JSON.parse(String(frame.payload)) as { kind: string; count: number };
            if (request.kind === "traceroute") tracerouteRequests.push(request);
        });
    });
    await page.goto("/");
    await page.addScriptTag({ url: "/static/js/diagnostics.js" });
    const port = Number(new URL(baseURL!).port || "80");
    await page.evaluate((port) => (window as any).openActiveDiagnostic("127.0.0.1", "port", port), port);
    await expect(page.locator(".diag-result-card h3")).toHaveText("Port Check Result");
    await expect(page.locator(".diag-result-verdict")).toContainText("OPEN");
    await page.evaluate(() => (window as any).openActiveDiagnostic("127.0.0.1", "traceroute"));
    await expect(page.locator("#active-diagnostic-output")).toContainText("HOP 1:");
    await expect(page.locator(".diag-result-card h3")).toHaveText("Traceroute Result");
    await expect(page.locator(".diag-result-card")).toContainText("DESTINATION REACHED");
    await expect(page.locator(".diag-result-verdict.failed")).toHaveCount(0);
    await expect(page.locator(".diag-result-card")).toContainText("Hops Probed1");
    await expect(page.locator("#active-diagnostic-output")).not.toContainText("HOP 2:");
    expect(tracerouteRequests).toHaveLength(1);
    expect(tracerouteRequests[0].count).toBe(30);
});

test("discovery loads TypeScript discovery and topology bundles", async ({ page, request }) => {
    const consoleErrors: string[] = [];
    page.on("console", (message) => {
        if (message.type() === "error") consoleErrors.push(message.text());
    });

    const response = await page.goto("/discovery");
    expect(response?.ok()).toBeTruthy();
    await expect(page.locator("#cidr")).toBeVisible();
    await expect(page.locator("#topology-canvas")).toHaveCount(1);
    await expect(page.locator("script[src='/static/js/discovery.js']")).toHaveCount(1);
    await expect(page.locator("script[src='/static/js/topology.js']")).toHaveCount(1);
    const topologyBundle = await request.get("/static/js/topology.js");
    expect(topologyBundle.headers()["cache-control"]).toContain("no-cache");
    expect(topologyBundle.headers()["cache-control"]).toContain("must-revalidate");
    expect(await topologyBundle.text()).toBe(readFileSync(join("frontend", "dist", "topology.js"), "utf8"));
    expect(consoleErrors).toEqual([]);
});

test("community topology shows animated elapsed progress until the request finishes", async ({ page }) => {
    await page.addInitScript(() => { localStorage.setItem("tracepulse-onboarding-v1", "done"); localStorage.setItem("tracepulse-lang", "en"); });
    let reply: ((success: boolean) => void) | undefined;
    let requests = 0;
    await page.route("**/api/discovery/topology", async route => {
        requests++;
        const success = await new Promise<boolean>(resolve => { reply = resolve; });
        if (success) await route.fulfill({ json: { seed_ip: "192.0.2.1", nodes: [{ id: "seed", ip: "192.0.2.1" }], edges: [] } });
        else await route.fulfill({ status: 500, json: { error: "failed" } });
    });
    await page.goto("/discovery");
    await page.clock.install();
    await page.locator("#seed-ip").fill("192.0.2.1");
    await page.locator("#topology-btn").click();
    await expect.poll(() => requests).toBe(1);
    const progress = page.locator("#topology-progress");
    const empty = page.locator("#topology-empty");
    await expect(progress).toContainText("Elapsed: 0s");
    await expect(empty).toContainText("Elapsed: 0s");
    await expect(progress.locator(".topo-spinner")).toHaveCSS("animation-name", "topo-spin");
    await expect(progress.locator(".topo-indeterminate-bar")).toHaveCSS("animation-name", "topo-bar-slide");
    await expect(empty.locator(".topo-spinner")).toBeVisible();
    const spinnerRule = await page.evaluate(() => {
        for (const sheet of document.styleSheets) {
            for (const rule of sheet.cssRules) {
                if (rule instanceof CSSStyleRule && rule.selectorText === ".topo-spinner") {
                    return { display: rule.style.display, flex: rule.style.flex };
                }
            }
        }
        return null;
    });
    expect(spinnerRule).toEqual({ display: "inline-block", flex: "0 0 auto" });
    for (const spinner of [progress.locator(".topo-spinner"), empty.locator(".topo-spinner")]) {
        await expect(spinner).toHaveCSS("width", "14px");
        await expect(spinner).toHaveCSS("height", "14px");
        await expect(spinner).toHaveCSS("flex-shrink", "0");
        await expect(spinner).toHaveAttribute("viewBox", "0 0 24 24");
        await expect(spinner.locator("path")).toHaveAttribute("stroke", "#2dd4bf");
        await expect(spinner.locator("circle")).toHaveAttribute("stroke", "rgba(148,163,184,.25)");
        await expect(spinner).toHaveCSS("animation-duration", "0.75s");
        const rotations = await spinner.evaluate(element => {
            const animation = element.getAnimations()[0];
            animation.pause();
            animation.currentTime = 0;
            const start = getComputedStyle(element).transform;
            animation.currentTime = 200;
            const moved = getComputedStyle(element).transform;
            animation.play();
            return [start, moved];
        });
        expect(rotations[0]).not.toBe(rotations[1]);
    }
    const track = progress.locator(".topo-indeterminate-track");
    const bar = progress.locator(".topo-indeterminate-bar");
    await expect(track).toHaveCSS("height", "6px");
    const movement = await bar.evaluate(element => {
        const animation = element.getAnimations()[0];
        animation.pause();
        animation.currentTime = 0;
        const start = getComputedStyle(element).transform;
        animation.currentTime = 750;
        const moved = getComputedStyle(element).transform;
        const halfway = new DOMMatrix(moved).m41;
        animation.currentTime = 1500;
        const end = new DOMMatrix(getComputedStyle(element).transform).m41;
        animation.currentTime = 2250;
        const returning = new DOMMatrix(getComputedStyle(element).transform).m41;
        const widthRatio = element.getBoundingClientRect().width / element.parentElement!.getBoundingClientRect().width;
        animation.play();
        return { start, moved, halfway, end, returning, widthRatio };
    });
    expect(movement.start).not.toBe(movement.moved);
    expect(movement.end).toBeGreaterThan(movement.halfway);
    expect(movement.returning).toBeCloseTo(movement.halfway, 1);
    expect(movement.widthRatio).toBeCloseTo(.35, 2);
    const spinnerElement = (await progress.locator(".topo-spinner").elementHandle())!;
    const emptySpinnerElement = (await empty.locator(".topo-spinner").elementHandle())!;
    const barElement = (await bar.elementHandle())!;
    await page.clock.fastForward(2100);
    await expect(progress).toContainText("Elapsed: 2s");
    await expect(empty).toContainText("Elapsed: 2s");
    await expect(progress.locator("[data-topo-elapsed]")).toHaveText("Elapsed: 2s");
    expect(await spinnerElement.evaluate(element => element.isConnected)).toBeTruthy();
    expect(await emptySpinnerElement.evaluate(element => element.isConnected)).toBeTruthy();
    expect(await barElement.evaluate(element => element.isConnected)).toBeTruthy();
    await page.locator("#lang-select").selectOption("ja");
    await expect(progress).toContainText("経過 2秒");
    await expect(empty).toContainText("経過 2秒");
    await page.locator("#theme-select").selectOption("light");
    await expect(progress.locator(".topo-indeterminate-bar")).toHaveCSS("background-color", "rgb(15, 118, 110)");
    expect(await spinnerElement.evaluate(element => element.isConnected)).toBeTruthy();
    expect(await barElement.evaluate(element => element.isConnected)).toBeTruthy();
    await page.emulateMedia({ reducedMotion: "reduce" });
    await expect(progress.locator(".topo-spinner")).toHaveCSS("animation-name", "topo-spin");
    await expect(progress.locator(".topo-indeterminate-bar")).toHaveCSS("animation-name", "topo-bar-slide");
    reply!(true);
    await expect(progress.locator(".topo-spinner")).toHaveCount(0);
    await expect(empty).toBeHidden();
    await expect(page.locator("#topology-btn")).toBeEnabled();

    await page.locator("#topology-btn").click();
    await expect.poll(() => requests).toBe(2);
    await expect(progress.locator(".topo-spinner")).toBeVisible();
    await expect(empty).toBeHidden();
    reply!(false);
    await expect(progress.locator(".topo-spinner")).toHaveCount(0);
    await expect(page.locator("#topology-btn")).toBeEnabled();
});

for (const paused of ["both", "bar"] as const) test(`topology motion falls back when ${paused} CSS animations are paused`, async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.addInitScript(() => localStorage.setItem("tracepulse-onboarding-v1", "done"));
    let finish: (() => void) | undefined;
    await page.route("**/api/discovery/topology", async route => {
        await new Promise<void>(resolve => { finish = resolve; });
        await route.fulfill({ json: { seed_ip: "192.0.2.1", nodes: [{ id: "seed", ip: "192.0.2.1" }], edges: [] } });
    });
    await page.goto("/discovery");
    const selector = paused === "both" ? ".topo-spinner, .topo-indeterminate-bar" : ".topo-indeterminate-bar";
    await page.addStyleTag({ content: `${selector} { animation-play-state: paused !important; }` });
    await page.locator("#seed-ip").fill("192.0.2.1");
    await page.locator("#topology-btn").click();
    const spinner = page.locator("#topology-progress .topo-spinner");
    const bar = page.locator("#topology-progress .topo-indeterminate-bar");
    await expect(spinner).toBeVisible();
    if (paused === "both") await expect.poll(() => spinner.evaluate(element => element.style.getPropertyPriority("transform"))).toBe("important");
    await expect.poll(() => bar.evaluate(element => element.style.getPropertyPriority("transform"))).toBe("important");
    const firstSpinner = await spinner.evaluate(element => getComputedStyle(element).transform);
    const firstBar = await bar.evaluate(element => getComputedStyle(element).transform);
    await expect.poll(() => spinner.evaluate(element => getComputedStyle(element).transform)).not.toBe(firstSpinner);
    await expect.poll(() => bar.evaluate(element => getComputedStyle(element).transform)).not.toBe(firstBar);
    await expect.poll(() => typeof finish).toBe("function");
    finish!();
    await expect(spinner).toHaveCount(0);
    await expect(page.locator("#topology-btn")).toBeEnabled();
});

test("topology polling updates elapsed time without replacing the progress bar", async ({ page }) => {
    await page.addInitScript(() => { localStorage.setItem("tracepulse-onboarding-v1", "done"); localStorage.setItem("tracepulse-lang", "en"); });
    const progress = { state: "running", total: 2, completed: 0, running: 1, queued: 1, partial: 0, retry_after_seconds: 40, last_activity_at: null, devices: [] };
    await page.route("**/api/discovery/topology", route => route.fulfill({ json: { seed_ip: "192.0.2.1", nodes: [], edges: [], progress } }));
    let finish: (() => void) | undefined;
    let polls = 0;
    await page.route("**/api/topology", async route => {
        if (++polls === 1) {
            await route.fulfill({ json: { seed_ip: "192.0.2.1", nodes: [], edges: [], progress: { ...progress, completed: 1, queued: 0 } } });
            return;
        }
        await new Promise<void>(resolve => { finish = resolve; });
        await route.fulfill({ json: { seed_ip: "192.0.2.1", nodes: [], edges: [], progress: { ...progress, state: "complete", completed: 2, running: 0, queued: 0, retry_after_seconds: 0 } } });
    });
    await page.goto("/discovery");
    await page.clock.install();
    await page.locator("#seed-ip").fill("192.0.2.1");
    await page.locator("#topology-btn").click();
    const box = page.locator("#topology-progress");
    const bar = box.locator("progress");
    await expect(bar).toBeVisible();
    const spinnerElement = (await box.locator(".topo-spinner").elementHandle())!;
    const movingBarElement = (await box.locator(".topo-indeterminate-bar").elementHandle())!;
    const barElement = (await bar.elementHandle())!;
    await page.clock.fastForward(1500);
    await expect(bar).toHaveAttribute("value", "1");
    await page.clock.fastForward(30000);
    await expect(box.locator(".topo-loading-label [data-topo-elapsed]")).toHaveText("Elapsed: 31s");
    await expect(box.locator("[data-topo-warning]")).toBeVisible();
    await expect(box.locator("[data-topo-cooldown]")).toBeVisible();
    expect(await barElement.evaluate(element => element.isConnected)).toBeTruthy();
    expect(await spinnerElement.evaluate(element => element.isConnected)).toBeTruthy();
    expect(await movingBarElement.evaluate(element => element.isConnected)).toBeTruthy();
    await expect.poll(() => typeof finish).toBe("function");
    finish!();
    await expect(bar).toHaveAttribute("value", "2");
});

test("topology inspector colors device and interface states across themes and viewports", async ({ page }) => {
    await page.route("**/api/discovery/topology", route => route.fulfill({
        json: {
            seed_ip: "192.0.2.1", edges: [],
            nodes: ["online", "offline", "unknown"].map((status, index) => ({
                id: status, label: `switch-${status}`, ip: `192.0.2.${index + 1}`, status,
                interfaces: ["up", "down", "unknown", "testing"].map((link_status, port) => ({ if_index: port + 1, if_name: `Gi0/${port + 1}`, link_status })),
            })),
        }
    }));
    for (const width of [1280, 375]) {
        await page.setViewportSize({ width, height: 900 });
        await page.goto("/discovery");
        await page.locator("#seed-ip").fill("192.0.2.1");
        await page.locator("#topology-btn").click();
        for (const theme of ["light", "dark"]) {
            await page.locator("#theme-select").selectOption(theme);
            const colors = theme === "light" ? ["rgb(21, 128, 61)", "rgb(185, 28, 28)", "rgb(100, 116, 139)"] : ["rgb(74, 222, 128)", "rgb(248, 113, 113)", "rgb(148, 163, 184)"];
            for (const [index, status] of ["online", "offline", "unknown"].entries()) {
                await page.locator(`[data-node='${status}']`).press("Enter");
                const panel = page.locator("#topology-inspector");
                const deviceState = panel.locator(".inspector-row .inspector-state");
                await expect(deviceState).toHaveText(status);
                await expect(deviceState).toHaveCSS("color", colors[index]);
                const states = panel.locator(".inspector-if .inspector-state");
                await expect(states).toHaveText(["up", "down", "unknown", "testing"]);
                for (const port of [0, 1, 2, 3]) await expect(states.nth(port)).toHaveCSS("color", colors[Math.min(port, 2)]);
                if (status === "online") await panel.screenshot({ path: `test-results/topology-status-${width}-${theme}.png` });
                await page.locator(".inspector-close").click();
            }
        }
    }
});

test("CIDR hints do not move the discovery scan button", async ({ page }) => {
    for (const width of [1280, 700, 375]) {
        await page.setViewportSize({ width, height: 900 });
        await page.goto("/discovery");
        for (const language of ["en", "ja"]) {
            await page.evaluate((lang) => window.setLanguage?.(lang), language);
            const cidr = page.locator("#cidr");
            await cidr.fill("");
            const before = (await page.locator("#scan-btn").boundingBox())!;
            for (const value of ["172.20.20.0/24", "172.20.0.0/16", "invalid", ""]) {
                await cidr.fill(value);
                if (value.endsWith("/24")) await expect(page.locator("#host-hint")).toContainText("254");
                if (value === "invalid" || value === "") await expect(page.locator("#host-hint")).toBeEmpty();
                const after = (await page.locator("#scan-btn").boundingBox())!;
                expect(after.x).toBeCloseTo(before.x, 1);
                expect(after.y).toBeCloseTo(before.y, 1);
                expect(after.width).toBeCloseTo(before.width, 1);
                expect(after.height).toBeCloseTo(before.height, 1);
            }
        }
    }
});

test("flow analytics endpoint returns a valid JSON response", async ({ request }) => {
    const response = await request.get("/api/flow/analytics?window=60s&limit=10");
    expect(response.ok()).toBeTruthy();
    const body = await response.json();
    expect(body).toHaveProperty("window_seconds", 60);
    expect(body).toHaveProperty("summary");
    expect(body).toHaveProperty("protocols");
    expect(body).toHaveProperty("applications");
    expect(body).toHaveProperty("top_sources");
    expect(body).toHaveProperty("top_destinations");
    expect(body).toHaveProperty("top_talkers");
});
