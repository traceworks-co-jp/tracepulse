import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => {
        localStorage.setItem("tracepulse-onboarding-v1", "done");
        localStorage.setItem("tracepulse-lang", "en");
    });
});

test("device SNMP profile links and explicit identity retry", async ({ page, request }) => {
    const ip = "192.0.2.240";
    await request.post("/api/discovery/register", { data: [{ ip, name: "profile-test", community: "public" }] });
    let identified = false;
    let attempts = 0;
    await page.route(`**/api/device/${ip}`, route => route.fulfill({ json: {
        ip, name: "profile-test", status: "online",
        sys_object_id: identified ? "1.3.6.1.4.1.1182.2" : null,
        snmp_profile: identified ? { id: "1.3.6.1.4.1.1182", name: "Yamaha RT Series", source: "bundled", candidates: [], generation: 1 } : null,
    } }));
    await page.route("**/api/snmp/probe-sysobjectid", route => {
        attempts++;
        if (attempts === 1 || attempts === 3) return route.fulfill({ status: 400, json: { ok: false, error: "SNMP probe failed" } });
        identified = true;
        return route.fulfill({ json: { ok: true, data: { sys_object_id: "1.3.6.1.4.1.1182.2" } } });
    });
    try {
        await page.goto(`/device/${ip}`);
        const profile = page.locator("#device-snmp-profile");
        await expect(profile).toContainText("Not collected");
        await profile.getByRole("button", { name: "Fetch sysObjectID" }).click();
        await expect(profile.getByRole("alert")).toContainText("SNMP probe failed");
        await profile.getByRole("button", { name: "Fetch sysObjectID" }).click();
        await expect(profile).toContainText("Yamaha RT Series");
        await expect(profile).toContainText("Built-in preset");
        await expect(profile.getByRole("link", { name: "Review and customize SNMP definitions" })).toHaveAttribute("href", "/settings/snmp?sys_object_id=1.3.6.1.4.1.1182.2");
        await expect(profile.getByRole("link", { name: "Open SNMP diagnostics" })).toHaveAttribute("href", `/diagnostics?ip=${ip}`);
        const scope = profile.locator("details");
        await expect(scope).not.toHaveAttribute("open");
        await expect(profile.getByText("Based on the last collected identity", { exact: false })).toBeHidden();
        await profile.locator("summary").focus();
        await page.keyboard.press("Enter");
        await expect(scope).toHaveAttribute("open");
        await expect(profile.getByText("Based on the last collected identity", { exact: false })).toBeVisible();
        await expect(scope).toContainText("Based on the last collected identity");
        await expect(scope).toContainText("Editing and saving a profile affects");
        await expect(scope).toContainText("1.3.6.1.4.1.1182");
        await page.evaluate(() => { if (window.LAST_DEVICE_DETAIL) window.renderDetail?.(window.LAST_DEVICE_DETAIL); });
        await expect(profile.locator("summary")).toBeFocused();
        await expect(profile.locator("details")).toHaveAttribute("open");
        await profile.getByRole("button", { name: "Refetch sysObjectID" }).click();
        await expect.poll(() => attempts).toBe(3);
        await expect(profile.getByRole("alert")).toContainText("SNMP probe failed");
        await expect(profile.locator(".snmp-profile-oid code")).toHaveText("1.3.6.1.4.1.1182.2");
        await expect(profile.locator("details")).toHaveAttribute("open");
        await page.evaluate(() => window.setLanguage?.("ja"));
        await expect(profile).toContainText("同梱プリセット");
        await expect(profile.locator("details")).toHaveAttribute("open");
        await expect(profile.locator("summary")).toHaveText("適用仕様・影響範囲");
    } finally {
        await request.delete(`/api/device/${ip}`);
    }
});

test("device SNMP profile bar is compact, readable and responsive", async ({ page, request }) => {
    const ip = "192.0.2.241";
    const oid = "1.3.6.1.4.1.9.1.1208";
    const device = {
        ip, name: "profile-test", status: "online", sys_object_id: oid,
        snmp_profile: { id: "1.3.6.1.4.1.9", name: "Cisco Network Device", source: "bundled", candidates: [], generation: 1 },
        interfaces: Array.from({ length: 10 }, (_, index) => ({ if_index: index + 1, if_name: `Gi0/${index + 1}`, link_status: "up" })),
        metrics: [], alerts: [], spikes: [],
    };
    expect((await request.post("/api/discovery/register", { data: [{ ip, name: device.name, community: "public" }] })).ok()).toBeTruthy();
    try {
        await page.route("**/api/settings", route => route.fulfill({ json: { polling: { interval_seconds: 600 } } }));
        await page.route(`**/api/device/${ip}/history?*`, route => route.fulfill({ json: { start: "2026-01-01T00:00:00Z", end: "2026-01-02T00:00:00Z", if_series: [], metrics: [] } }));
        await page.route(`**/api/device/${ip}`, route => route.fulfill({ json: device }));
        await page.goto(`/device/${ip}`);
        const profile = page.locator("#device-snmp-profile");
        await expect(profile.locator(".snmp-profile-oid code")).toHaveText(oid);
        await expect(page.locator(".device-meta-ip-value")).toHaveText(ip);
        for (const [width, height, minimumRows] of [[1440, 900, 5], [1920, 1080, 8]] as const) {
            await page.setViewportSize({ width, height });
            for (const theme of ["dark", "light"]) {
                await page.locator("#theme-select").selectOption(theme);
                const metrics = await profile.evaluate(element => {
                    const bar = element.querySelector<HTMLElement>(".snmp-profile-bar")!;
                    const info = element.querySelector<HTMLElement>(".snmp-profile-info")!.getBoundingClientRect();
                    const actions = element.querySelector<HTMLElement>(".snmp-profile-actions")!.getBoundingClientRect();
                    const table = document.querySelector<HTMLElement>(".interface-table-scroll")!.getBoundingClientRect();
                    const rows = [...document.querySelectorAll("#if-tbody tr")].map(row => row.getBoundingClientRect());
                    const rgb = (color: string) => color.match(/\d+/g)!.slice(0, 3).map(Number);
                    const luminance = (color: number[]) => color.map(value => {
                        const c = value / 255;
                        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
                    }).reduce((sum, value, index) => sum + value * [0.2126, 0.7152, 0.0722][index], 0);
                    const background = luminance(rgb(getComputedStyle(bar).backgroundColor));
                    const contrast = [...bar.querySelectorAll(".snmp-profile-label, strong, .snmp-profile-source, .snmp-profile-oid, button, a, summary")].map(item => {
                        const foreground = luminance(rgb(getComputedStyle(item).color));
                        return (Math.max(foreground, background) + 0.05) / (Math.min(foreground, background) + 0.05);
                    });
                    return {
                        height: element.getBoundingClientRect().height,
                        infoTop: info.top, actionsTop: actions.top,
                        visibleRows: rows.filter(row => row.top >= table.top && row.bottom <= table.bottom && row.bottom <= innerHeight).length,
                        contrast,
                    };
                });
                expect(metrics.height).toBeLessThanOrEqual(52);
                expect(Math.abs(metrics.infoTop - metrics.actionsTop)).toBeLessThan(4);
                expect(metrics.visibleRows).toBeGreaterThanOrEqual(minimumRows);
                for (const ratio of metrics.contrast) expect(ratio, `${theme} profile contrast`).toBeGreaterThanOrEqual(4.5);
            }
        }
        for (const selector of [".snmp-profile-oid code", ".device-meta-ip-value"]) {
            const style = await page.locator(selector).evaluate(element => ({ font: getComputedStyle(element).fontFamily, spacing: getComputedStyle(element).letterSpacing }));
            expect(style.font).toContain("monospace");
            expect(style.spacing).toBe("normal");
        }
        await page.setViewportSize({ width: 320, height: 900 });
        await page.evaluate(value => window.renderDetail?.(value), {
            ...device, name: "very-long-hostname-".repeat(8), sys_object_id: `1.3.6.${"1234567890.".repeat(15)}1`,
            snmp_profile: { ...device.snmp_profile, name: "Long profile name ".repeat(10) },
        });
        expect(await profile.evaluate(element => element.scrollWidth <= element.clientWidth)).toBeTruthy();
        await expect(profile.getByRole("link", { name: "Review and customize SNMP definitions" })).toBeVisible();
        await expect(profile.getByRole("button", { name: "Refetch sysObjectID" })).toBeVisible();
    } finally { await request.delete(`/api/device/${ip}`); }
});

test("Japanese bulk naming previews numeric IP order and persists through reload", async ({ page, request }) => {
    const ips = ["192.0.2.210", "192.0.2.202"];
    try {
        const registration = await request.post("/api/discovery/register", {
            data: ips.map((ip) => ({ ip, name: `sys-${ip}`, community: "public" })),
        });
        expect(registration.ok()).toBeTruthy();
        await page.goto("/");
        await page.evaluate(() => window.refreshDashboard?.());
        for (const ip of ips) await page.getByRole("checkbox", { name: `Select device ${ip}`, exact: true }).check();
        await page.locator("#bulk-rename").click();
        await page.getByRole("button", { name: "Set / change device names", exact: true }).click();
        const dialog = page.locator("#bulk-rename-dialog");
        await dialog.getByLabel("Prefix", { exact: true }).fill("大阪支店SW-");
        await dialog.getByRole("button", { name: "Preview", exact: true }).click();
        await expect(dialog.locator("#rename-preview thead th")).toHaveText(["IP Address", "Current Name", "New Name"]);
        await expect(dialog.locator("#rename-preview tbody tr").first().locator("td")).toHaveText(["192.0.2.202", "sys-192.0.2.202", "大阪支店SW-01"]);
        await expect(dialog.locator("#rename-preview tbody tr").last().locator("td")).toHaveText(["192.0.2.210", "sys-192.0.2.210", "大阪支店SW-02"]);
        await dialog.getByLabel("Suffix", { exact: true }).fill("-本館");
        await expect(dialog.getByRole("button", { name: "Apply names" })).toBeDisabled();
        await expect(dialog.locator("#rename-preview tbody tr")).toHaveCount(0);
        await dialog.getByRole("button", { name: "Preview", exact: true }).click();
        await expect(dialog.locator("#rename-preview tbody tr").first().locator(".rename-new-name")).toHaveText("大阪支店SW-01-本館");
        await dialog.getByRole("button", { name: "Apply names" }).click();
        await expect(dialog).not.toBeVisible();
        await expect(page.locator("#dash-tbody")).toContainText("大阪支店SW-01-本館");
        await page.reload();
        await page.evaluate(() => window.refreshDashboard?.());
        await expect(page.locator("#device-search")).toHaveCount(1);
        await expect(page.locator("#dash-table thead th")).toHaveCount(9);
        await expect(page.locator("#dash-tbody")).toContainText("大阪支店SW-02-本館");
        const response = await request.get("/api/devices");
        const devices = await response.json();
        const device = devices.find((item: { ip: string }) => item.ip === ips[1]);
        expect(device.name).toBe(`sys-${ips[1]}`);
        expect(device.display_name).toBe("大阪支店SW-01-本館");
    } finally {
        for (const ip of ips) await request.delete(`/api/device/${ip}`);
    }
});

test("incremental search covers alias, sysName, IP and tags while selection order survives filtering", async ({ page }) => {
    const devices = [
        { id: 1, ip: "192.0.2.10", name: "core-ten", display_name: "東京本社SW", tags: ["東京HQ", "Core"], status: "online" },
        { id: 2, ip: "192.0.2.2", name: "edge-two", display_name: null, tags: ["大阪"], status: "online" },
    ];
    await page.route("**/api/devices", (route) => route.fulfill({ json: devices }));
    let payload: { device_ids: number[]; sort_by: string } | undefined;
    await page.route("**/api/devices/bulk-rename/preview", async (route) => {
        payload = route.request().postDataJSON();
        await route.fulfill({ json: { ok: true, devices: [] } });
    });
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    const search = page.locator("#device-search");
    await expect(search).toHaveCount(1);
    for (const term of ["東京本社", "core-ten", "192.0.2.10", "東京HQ", "cOrE"]) {
        await search.fill(term);
        await expect(page.locator("#dash-tbody tr")).toHaveCount(1);
        await expect(page.locator("#dash-tbody")).toContainText("東京本社SW");
    }
    await search.fill("大阪");
    await page.locator("[data-device-id='2']").check();
    await search.fill("東京HQ");
    await page.locator("[data-device-id='1']").check();
    await expect(page.locator("#device-selection-count")).toContainText("2");
    await page.locator("#bulk-rename").click();
    await page.getByRole("button", { name: "Set / change device names", exact: true }).click();
    await page.getByLabel("Sort order").selectOption("selection_order");
    await page.getByRole("button", { name: "Preview", exact: true }).click();
    await expect.poll(() => payload?.device_ids).toEqual([2, 1]);
    expect(payload?.sort_by).toBe("selection_order");
    await page.getByRole("button", { name: "Cancel", exact: true }).click();
    await page.evaluate(() => window.setLanguage?.("ja"));
    await expect(page.locator("#bulk-rename")).toHaveText("一括操作");
    await page.setViewportSize({ width: 375, height: 667 });
    await page.locator("#bulk-rename").click();
    await page.getByRole("button", { name: "機器名の設定・変更", exact: true }).click();
    await expect(page.getByLabel("接頭辞", { exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: "プレビュー", exact: true })).toBeVisible();
    expect(await page.locator("#bulk-rename-dialog").evaluate((element) => element.scrollWidth <= element.clientWidth)).toBeTruthy();
});

test("bulk actions append tags, retain aliases, confirm unregister and recover from errors", async ({ page, request }) => {
    const ips = ["192.0.2.231", "192.0.2.232"];
    try {
        await request.post("/api/discovery/register", { data: ips.map((ip) => ({ ip, name: `bulk-${ip}`, community: "test" })) });
        for (const ip of ips) await request.post(`/api/device/${ip}/metadata`, { data: { display_name: "東京SW", tags: ["Existing"] } });
        await page.goto("/");
        await page.locator("#device-search").fill("192.0.2.23");
        await page.locator("#select-visible-devices").check();
        await page.getByRole("button", { name: "Bulk actions", exact: true }).click();
        const chooser = page.locator("#bulk-actions-dialog");
        await expect(chooser).toContainText(ips[0]);
        await expect(chooser).toContainText(ips[1]);
        await chooser.getByRole("button", { name: "Add tags", exact: true }).click();
        const confirm = page.locator("#bulk-action-confirm");
        await confirm.getByLabel("Tags", { exact: true }).fill("東京");
        await confirm.getByRole("button", { name: "Add tag", exact: true }).click();
        await confirm.getByLabel("Tags", { exact: true }).fill("Existing");
        await confirm.getByRole("button", { name: "Add tag", exact: true }).click();
        await confirm.getByLabel("Tags", { exact: true }).fill("東京");
        await confirm.getByRole("button", { name: "Add tag", exact: true }).click();
        await expect(confirm.locator(".device-tag")).toHaveCount(2);
        await confirm.getByRole("button", { name: "Confirm", exact: true }).click();
        await expect(confirm).not.toBeVisible();
        for (const ip of ips) {
            const device = (await (await request.get("/api/devices")).json()).find((item: { ip: string }) => item.ip === ip);
            expect(device.tags).toEqual(["Existing", "東京"]);
            expect(device.display_name).toBe("東京SW");
        }
        await page.locator("#bulk-rename").click();
        await chooser.getByRole("button", { name: "Unregister", exact: true }).click();
        await expect(confirm).toContainText("cannot be undone");
        await confirm.getByRole("button", { name: "Cancel", exact: true }).click();
        expect((await (await request.get("/api/devices")).json()).filter((item: { ip: string }) => ips.includes(item.ip))).toHaveLength(2);
        await page.locator("#bulk-rename").click();
        await chooser.getByRole("button", { name: "Unregister", exact: true }).click();
        await page.route("**/api/devices/bulk-action", (route) => route.fulfill({ status: 500, json: { error: "Temporary failure" } }));
        await confirm.getByRole("button", { name: "Confirm", exact: true }).click();
        await expect(confirm.locator("[role=alert]")).toContainText("Temporary failure");
        await expect(confirm.getByRole("button", { name: "Confirm", exact: true })).toBeEnabled();
        await page.unroute("**/api/devices/bulk-action");
        await confirm.getByRole("button", { name: "Confirm", exact: true }).click();
        await expect(confirm).not.toBeVisible();
        await expect(page.locator("#device-selection-count")).toContainText("0");
        expect((await (await request.get("/api/devices")).json()).filter((item: { ip: string }) => ips.includes(item.ip))).toHaveLength(0);
        await expect(page.getByRole("button", { name: "Bulk actions", exact: true })).toBeDisabled();
    } finally {
        for (const ip of ips) await request.delete(`/api/device/${ip}`);
    }
});

for (const [width, theme, language] of [[1280, "light", "en"], [1280, "dark", "ja"], [375, "light", "ja"], [375, "dark", "en"]] as const) {
    test(`bulk unregister shows progress for 50 devices at ${width} in ${theme} ${language}`, async ({ page }) => {
        await page.setViewportSize({ width, height: 900 });
        let devices = Array.from({ length: 50 }, (_, index) => ({ id: index + 1, ip: `192.0.2.${index + 1}`, name: `progress-${index + 1}`, status: "online" }));
        await page.route("**/api/devices", route => route.fulfill({ json: devices }));
        let finish: ((success: boolean) => void) | undefined;
        const requests: Array<{ action: string; device_ids: number[] }> = [];
        await page.route("**/api/devices/bulk-action", async route => {
            requests.push(route.request().postDataJSON());
            const success = await new Promise<boolean>(resolve => { finish = resolve; });
            if (success) devices = [];
            await route.fulfill(success ? { json: { ok: true, devices: [] } } : { status: 500, json: { error: "Temporary failure" } });
        });
        await page.goto("/");
        await page.evaluate(() => window.refreshDashboard?.());
        await expect(page.locator("#dash-tbody tr")).toHaveCount(50);
        await page.evaluate(lang => window.setLanguage?.(lang), language);
        await page.locator("#theme-select").selectOption(theme);
        await page.locator("#select-visible-devices").check();
        await page.locator("#bulk-rename").click();
        await page.locator("#bulk-actions-dialog [data-action=unregister]").click();
        const dialog = page.locator("#bulk-action-confirm");
        const progress = dialog.locator(".bulk-action-progress");
        await expect(progress).toBeHidden();
        await dialog.locator("[type=submit]").click();
        await expect(progress).toBeVisible();
        await expect(progress).toBeInViewport();
        await expect(dialog).toHaveAttribute("aria-busy", "true");
        await expect(progress.getByRole("progressbar")).not.toHaveAttribute("value", /.+/);
        await expect(progress.getByRole("status")).toContainText(language === "ja" ? "50台の登録を解除しています" : "Unregistering 50 devices");
        await expect(progress.getByRole("status")).toHaveText(language === "ja" ? /経過 [1-9]\d*秒/ : /[1-9]\d*s elapsed/);
        await expect(dialog.locator("[type=submit]")).toBeDisabled();
        await expect(dialog.locator("[data-cancel]")).toBeDisabled();
        await page.keyboard.press("Escape");
        await expect(dialog).toBeVisible();
        await page.evaluate(() => document.querySelector<HTMLFormElement>("#bulk-action-confirm form")!.requestSubmit());
        expect(requests).toEqual([{ action: "unregister", device_ids: Array.from({ length: 50 }, (_, index) => index + 1) }]);
        expect(await dialog.evaluate(element => element.scrollWidth <= element.clientWidth)).toBeTruthy();
        await dialog.screenshot({ path: `test-results/unregister-progress-${width}-${theme}-${language}.png` });
        finish!(false);
        await expect(dialog.getByRole("alert")).toContainText("Temporary failure");
        await expect(progress).toBeHidden();
        await expect(dialog).toHaveAttribute("aria-busy", "false");
        await expect(dialog.locator("[type=submit]")).toBeEnabled();
        await dialog.locator("[type=submit]").click();
        await expect(progress).toBeVisible();
        await expect.poll(() => requests.length).toBe(2);
        finish!(true);
        await expect(dialog).not.toBeVisible();
        await expect(progress).toBeHidden();
        await expect(page.locator("#device-selection-count")).toContainText("0");
    });
}

for (const [width, language, theme] of [[1280, "en", "light"], [375, "ja", "dark"]] as const) {
    test(`remaining bulk tag and rename progress at ${width} ${language}`, async ({ page }) => {
        await page.setViewportSize({ width, height: 900 });
        const devices = [1, 2].map(id => ({ id, ip: `192.0.2.${id}`, name: `remaining-${id}`, status: "online" }));
        await page.route("**/api/devices", route => route.fulfill({ json: devices }));
        let finish: ((success: boolean) => void) | undefined;
        let requests = 0;
        await page.route(/\/api\/devices\/bulk-(action|rename(?:\/preview)?)$/, async route => {
            requests++;
            const success = await new Promise<boolean>(resolve => { finish = resolve; });
            await route.fulfill(success ? { json: { ok: true, devices: devices.map(device => ({ ...device, display_name: `renamed-${device.id}` })) } } : { status: 500, json: { error: "Bulk failed" } });
        });
        await page.goto("/");
        await page.evaluate(() => window.refreshDashboard?.());
        await expect(page.locator("#dash-tbody tr")).toHaveCount(2);
        await page.evaluate(lang => window.setLanguage?.(lang), language);
        await page.locator("#theme-select").selectOption(theme);
        const open = async (action: string) => {
            await page.locator("#select-visible-devices").check();
            await page.locator("#bulk-rename").click();
            await page.locator(`#bulk-actions-dialog [data-action=${action}]`).click();
        };
        await open("tags");
        const tags = page.locator("#bulk-action-confirm");
        await tags.locator("#bulk-tag-input").fill("Core");
        await tags.locator("[type=submit]").click();
        const tagProgress = tags.locator(".bulk-action-progress");
        await expect(tagProgress).toBeInViewport();
        await expect(tagProgress.getByRole("status")).toHaveText(language === "ja" ? /2台にタグを追加.*経過 [1-9]\d*秒/ : /Adding tags to 2 devices.*[1-9]\d*s elapsed/);
        finish!(false);
        await expect(tags.getByRole("alert")).toContainText("Bulk failed");
        await expect(tagProgress).toBeHidden();
        await tags.locator("[type=submit]").click();
        await expect.poll(() => requests).toBe(2);
        finish!(true);
        await expect(tags).not.toBeVisible();
        await open("names");
        const rename = page.locator("#bulk-rename-dialog");
        const progress = rename.locator(".operation-progress");
        await rename.locator("#rename-prefix").fill("renamed-");
        await rename.locator("#rename-preview-button").click();
        await expect(progress.getByRole("status")).toHaveText(language === "ja" ? /2台の名称をプレビュー.*経過 [1-9]\d*秒/ : /Previewing names for 2 devices.*[1-9]\d*s elapsed/);
        await expect.poll(() => requests).toBe(3);
        finish!(true);
        await expect(progress).toHaveCount(0);
        await expect(rename.locator("#rename-preview tbody tr")).toHaveCount(2);
        await rename.locator("[type=submit]").click();
        await expect(progress).toBeInViewport();
        await expect(progress.getByRole("status")).toContainText(language === "ja" ? "2台の機器名を変更しています" : "Renaming 2 devices");
        await expect(rename.locator("[data-cancel]")).toBeDisabled();
        await page.keyboard.press("Escape");
        await expect(rename).toBeVisible();
        await page.evaluate(() => document.querySelector<HTMLFormElement>("#bulk-rename-dialog form")!.requestSubmit());
        await expect.poll(() => requests).toBe(4);
        await rename.screenshot({ path: `test-results/rename-progress-${width}-${theme}.png` });
        finish!(false);
        await expect(rename.getByRole("alert")).toContainText("Bulk failed");
        await expect(progress).toHaveCount(0);
        await expect(rename.locator("[data-cancel]")).toBeEnabled();
        await expect(rename.locator("[type=submit]")).toBeDisabled();
        await rename.locator("#rename-preview-button").click();
        await expect.poll(() => requests).toBe(5);
        finish!(true);
        await expect(rename.locator("[type=submit]")).toBeEnabled();
        await rename.locator("[type=submit]").click();
        await expect.poll(() => requests).toBe(6);
        finish!(true);
        await expect(rename).not.toBeVisible();
        await expect(progress).toHaveCount(0);
    });
}

test("dashboard column hover text remains readable in both themes without losing sort indicators", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    for (const theme of ["light", "dark"]) {
        await page.locator("#theme-select").selectOption(theme);
        await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
        const headers = page.locator("#dash-table th");
        for (const header of await headers.all()) {
            await header.hover();
            const sorted = await header.evaluate((element) =>
                element.classList.contains("sort-asc") || element.classList.contains("sort-desc"));
            await expect(header).toHaveCSS("color", sorted ? (theme === "light" ? "rgb(15, 118, 110)" : "rgb(56, 189, 248)")
                : theme === "light" ? "rgb(15, 23, 42)" : "rgb(226, 232, 240)");
        }
        const nameHeader = page.locator("#th-display_name");
        await nameHeader.locator("button").click();
        await expect(nameHeader).toHaveClass("sort-asc");
        await expect(nameHeader.locator(".sort-icon")).toHaveText("▴");
        await expect(nameHeader).toHaveAttribute("aria-sort", "ascending");
        await nameHeader.hover();
        await expect(nameHeader).toHaveCSS("color", theme === "light" ? "rgb(15, 118, 110)" : "rgb(56, 189, 248)");
        await nameHeader.locator("button").click();
        await expect(nameHeader).toHaveClass("sort-desc");
        await expect(nameHeader.locator(".sort-icon")).toHaveText("▾");
        await expect(nameHeader).toHaveAttribute("aria-sort", "descending");
        await expect(nameHeader).toHaveCSS("color", theme === "light" ? "rgb(15, 118, 110)" : "rgb(56, 189, 248)");
    }
});

test("all dashboard sort indicators preserve numeric IP order and pin error spikes", async ({ page }) => {
    const devices = [
        { id: 1, ip: "192.0.2.10", name: "ten", status: "online", health_score: 90 },
        { id: 2, ip: "192.0.2.2", name: "two", status: "warning", health_score: 80 },
        { id: 3, ip: "192.0.2.100", name: "spike", status: "critical", health_score: 60, error_spike: true },
    ];
    await page.route("**/api/devices", route => route.fulfill({ json: devices }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    const ips = page.locator("#dash-tbody tr td:nth-child(2) a");
    await expect(ips).toHaveText(["192.0.2.100", "192.0.2.2", "192.0.2.10"]);
    await page.locator("#th-ip button").click();
    await expect(ips).toHaveText(["192.0.2.100", "192.0.2.10", "192.0.2.2"]);
    for (const column of ["ip", "display_name", "name", "tags", "status", "health_score", "last_seen"]) {
        const header = page.locator(`#th-${column}`);
        for (let click = 0; click < 2; click++) {
            await header.locator("button").click();
            const ascending = await header.getAttribute("aria-sort") === "ascending";
            await expect(header.locator(".sort-icon")).toHaveText(ascending ? "▴" : "▾");
            await expect(ips.first()).toHaveText("192.0.2.100");
        }
    }
});

test("row action buttons have readable contrast in light and dark themes", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({
        json: [
            { id: 1, ip: "192.0.2.10", name: "core", tags: [], status: "online" },
        ]
    }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    const button = page.locator(".device-action-button").first();
    await expect(button).toBeVisible();
    for (const theme of ["light", "dark"]) {
        await page.locator("#theme-select").selectOption(theme);
        await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
        if (theme === "light") {
            await expect(button).toHaveCSS("background-color", "rgb(241, 245, 249)");
            await expect(button).toHaveCSS("color", "rgb(30, 41, 59)");
        }
        const contrast = await button.evaluate((element) => {
            const style = getComputedStyle(element);
            const luminance = (color: string) => {
                const channels = color.match(/\d+/g)!.slice(0, 3).map((value) => {
                    const channel = Number(value) / 255;
                    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
                });
                return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
            };
            const foreground = luminance(style.color);
            const background = luminance(style.backgroundColor);
            return (Math.max(foreground, background) + 0.05) / (Math.min(foreground, background) + 0.05);
        });
        expect(contrast, `${theme} action button contrast`).toBeGreaterThanOrEqual(4.5);
        await button.click();
        await expect(page.locator("#bulk-actions-dialog")).toBeVisible();
        await page.keyboard.press("Escape");
    }
});

test("row actions target only that device and allow direct naming, tagging and confirmed unregister", async ({ page, request }) => {
    const ips = ["192.0.2.233", "192.0.2.234"];
    try {
        await request.post("/api/discovery/register", { data: ips.map((ip) => ({ ip, name: `row-${ip}`, community: "test" })) });
        await page.goto("/");
        await page.locator("#device-search").fill("192.0.2.23");
        await page.locator("#select-visible-devices").check();
        const row = page.locator("#dash-tbody tr").filter({ hasText: ips[0] });
        const chooser = page.locator("#bulk-actions-dialog");
        await row.getByRole("button", { name: "Actions", exact: true }).click();
        await expect(chooser).toContainText(ips[0]);
        await expect(chooser).not.toContainText(ips[1]);
        await chooser.getByRole("button", { name: "Set / change device names", exact: true }).click();
        const editor = page.locator("#device-metadata-dialog");
        await editor.getByLabel("Display name", { exact: true }).fill("東京コアSW");
        await editor.getByRole("button", { name: "Save", exact: true }).click();
        await expect(editor).not.toBeVisible();
        await expect(row).toContainText("東京コアSW");
        await row.getByRole("button", { name: "Actions", exact: true }).click();
        await chooser.getByRole("button", { name: "Add tags", exact: true }).click();
        const confirm = page.locator("#bulk-action-confirm");
        await confirm.getByLabel("Tags", { exact: true }).fill("Core");
        await confirm.getByRole("button", { name: "Confirm", exact: true }).click();
        await expect(confirm).not.toBeVisible();
        await expect(row).toContainText("Core");
        const devices = await (await request.get("/api/devices")).json();
        expect(devices.find((device: { ip: string }) => device.ip === ips[1]).tags).toEqual([]);
        await page.evaluate(() => window.setLanguage?.("ja"));
        await row.getByRole("button", { name: "操作", exact: true }).click();
        await chooser.getByRole("button", { name: "登録解除", exact: true }).click();
        await expect(confirm).not.toContainText(ips[1]);
        await confirm.getByRole("button", { name: "キャンセル", exact: true }).click();
        await expect(row).toBeVisible();
        await row.getByRole("button", { name: "操作", exact: true }).click();
        await chooser.getByRole("button", { name: "登録解除", exact: true }).click();
        await confirm.getByRole("button", { name: "確定", exact: true }).click();
        await expect(confirm).not.toBeVisible();
        await expect(row).toHaveCount(0);
        await expect(page.locator("#dash-tbody")).toContainText(ips[1]);
        await expect(page.locator("#device-selection-count")).toContainText("1");
    } finally {
        for (const ip of ips) await request.delete(`/api/device/${ip}`);
    }
});

test("device name, hostname and tags occupy separate sortable columns with safe fallbacks", async ({ page }) => {
    const devices = [
        { id: 1, ip: "192.0.2.1", name: "z-host", display_name: "A 東京SW", tags: ["Z-tag", "<script>"], status: "online" },
        { id: 2, ip: "192.0.2.2", name: "b-host", tags: ["A-tag"], status: "online" },
        { id: 3, ip: "192.0.2.3", name: "", tags: [], status: "online" },
    ];
    await page.route("**/api/devices", (route) => route.fulfill({ json: devices }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    const first = page.locator("#dash-tbody tr").filter({ has: page.locator("[data-device-id='1']") });
    await expect(first.locator("td").nth(2)).toHaveText("A 東京SW");
    await expect(first.locator("td").nth(3)).toHaveText("z-host");
    await expect(first.locator("td").nth(4).locator(".device-tag")).toHaveText(["Z-tag", "<script>"]);
    await expect(first.locator("script")).toHaveCount(0);
    const fallback = page.locator("#dash-tbody tr").filter({ has: page.locator("[data-device-id='3']") });
    await expect(fallback.locator("td").nth(2)).toHaveText("192.0.2.3");
    await expect(fallback.locator("td").nth(3)).toHaveText("-");
    await expect(fallback.locator("td").nth(4)).toHaveText("-");
    await page.locator("#th-name").click();
    await expect(page.locator("#dash-tbody tr").nth(1).locator("td").nth(3)).toHaveText("b-host");
    await page.locator("#th-display_name").click();
    await expect(page.locator("#dash-tbody tr").first().locator("td").nth(2)).toHaveText("192.0.2.3");
    await page.locator("#th-tags").click();
    await expect(page.locator("#dash-tbody tr").nth(1).locator("td").nth(4)).toHaveText("A-tag");
    await page.evaluate(() => window.setLanguage?.("ja"));
    await expect(page.locator("#th-display_name")).toContainText("機器名");
    await expect(page.locator("#th-tags")).toContainText("タグ");
    await page.locator("#device-search").fill("no-match-value");
    await expect(page.locator("#dash-tbody .empty")).toHaveAttribute("colspan", "9");
});

test("column filters combine with AND, search, refresh and visible-device selection", async ({ page }) => {
    const devices = [
        { id: 1, ip: "192.0.2.10", name: "core-ten", display_name: "東京SW", tags: ["Core", "東京"], status: "online", health_score: 90 },
        { id: 2, ip: "192.0.2.20", name: "edge-twenty", display_name: "大阪SW", tags: ["Edge"], status: "offline", health_score: 20 },
        { id: 3, ip: "2001:db8::1", name: "core-six", display_name: null, tags: ["Core"], status: "online", health_score: null },
    ];
    await page.route("**/api/devices", (route) => route.fulfill({ json: devices }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#dash-tbody tr")).toHaveCount(3);
    const add = page.locator("#device-filter-add");
    const rows = page.locator(".device-filter-row");
    await page.locator("#device-filters summary").click();
    await add.click();
    await rows.nth(0).locator("[data-filter-field]").selectOption("tags");
    await rows.nth(0).locator("[data-filter-operator]").selectOption("equals");
    await rows.nth(0).locator("[data-filter-value]").fill("cOrE");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(2);
    await add.click();
    await rows.nth(1).locator("[data-filter-field]").selectOption("health_score");
    await rows.nth(1).locator("[data-filter-value]").fill("90");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(1);
    await expect(page.locator("#dash-tbody")).toContainText("東京SW");
    await page.locator("#select-visible-devices").check();
    await expect(page.locator("#device-selection-count")).toContainText("1");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#dash-tbody tr")).toHaveCount(1);
    await rows.nth(1).locator("[data-filter-value]").fill("bad");
    await expect(page.locator("#device-filters [role=alert]")).toContainText("0 to 100");
    await expect(page.locator("#dash-tbody .empty")).toHaveCount(1);
    await rows.nth(1).locator("[data-filter-value]").fill("101");
    await expect(page.locator("#device-filters [role=alert]")).not.toBeEmpty();
    await rows.nth(1).locator("[data-filter-value]").fill("0");
    await expect(page.locator("#device-filters [role=alert]")).toBeEmpty();
    await rows.nth(1).locator("[data-filter-operator]").selectOption("lt");
    await rows.nth(1).locator("[data-filter-value]").fill("90");
    await expect(page.locator("#dash-tbody .empty")).toHaveCount(1);
    await rows.nth(1).locator("[data-filter-operator]").selectOption("lte");
    await expect(page.locator("#dash-tbody")).toContainText("東京SW");
    for (const [operator, value, matches] of [
        ["equals", "90", true], ["not_equals", "90", false], ["gt", "90", false],
        ["gt", "89.9", true], ["gte", "90", true], ["lte", "89.9", false],
    ] as const) {
        await rows.nth(1).locator("[data-filter-operator]").selectOption(operator);
        await rows.nth(1).locator("[data-filter-value]").fill(value);
        await expect(page.locator("#dash-tbody .empty")).toHaveCount(matches ? 0 : 1);
    }
    await rows.nth(1).locator("[data-filter-value]").fill("");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(2);
    await rows.nth(1).locator("[data-filter-remove]").click();
    await rows.nth(0).locator("[data-filter-field]").selectOption("status");
    await rows.nth(0).locator("[data-filter-value]").selectOption("offline");
    await expect(page.locator("#dash-tbody")).toContainText("大阪SW");
    await rows.nth(0).locator("[data-filter-operator]").selectOption("not_equals");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(2);
    await rows.nth(0).locator("[data-filter-field]").selectOption("display_name");
    await rows.nth(0).locator("[data-filter-value]").fill("core-six");
    await expect(page.locator("#dash-tbody .empty")).toHaveCount(1);
    await rows.nth(0).locator("[data-filter-field]").selectOption("name");
    await rows.nth(0).locator("[data-filter-value]").fill("core-six");
    await expect(page.locator("#dash-tbody")).toContainText("2001:db8::1");
    await rows.nth(0).locator("[data-filter-field]").selectOption("ip");
    await rows.nth(0).locator("[data-filter-operator]").selectOption("starts_with");
    await rows.nth(0).locator("[data-filter-value]").fill("192.0.2.");
    await page.locator("#device-search").fill("大阪");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(1);
    await expect(page.locator("#dash-tbody")).toContainText("大阪SW");
    await page.evaluate(() => window.setLanguage?.("ja"));
    await expect(add).toHaveText("条件を追加");
    await expect(rows.nth(0).locator("[data-filter-value]")).toHaveValue("192.0.2.");
    await page.setViewportSize({ width: 375, height: 667 });
    expect(await page.locator("#device-filters").evaluate((element) => element.scrollWidth <= element.clientWidth)).toBeTruthy();
    await page.locator("#device-filter-clear").click();
    await page.locator("#device-search").fill("");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(3);
    await expect(page.locator("[data-device-id='1']")).toBeChecked();
});

test("dashboard restores search, filters and keyboard sorting across navigation and clears empty results", async ({ page }) => {
    const devices = [
        { id: 1, ip: "192.0.2.10", name: "core-router", tags: ["core"], status: "online" },
        { id: 2, ip: "192.0.2.20", name: "edge-switch", tags: ["edge"], status: "warning" },
    ];
    await page.route("**/api/devices", route => route.fulfill({ json: devices }));
    await page.route("**/device/192.0.2.10", route => route.fulfill({ contentType: "text/html", body: "<a href='/'>Dashboard</a>" }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#dash-tbody tr")).toHaveCount(2);
    await page.locator("#device-filters summary").click();
    await page.locator("#device-filter-add").click();
    await page.locator("[data-filter-field]").selectOption("tags");
    await page.locator("[data-filter-value]").fill("core");
    await expect(page.locator("#device-filters summary")).toContainText("(1)");
    await page.locator("#device-search").fill("router");
    const sort = page.locator("#th-name button");
    await sort.focus();
    await page.keyboard.press("Enter");
    await expect(page.locator("#th-name")).toHaveAttribute("aria-sort", "ascending");
    await page.keyboard.press("Space");
    await expect(page.locator("#th-name")).toHaveAttribute("aria-sort", "descending");
    await page.locator(".dashboard-ip a").click();
    await page.goBack();
    await expect(page.locator("#device-search")).toHaveValue("router");
    await expect(page.locator("#th-name")).toHaveAttribute("aria-sort", "descending");
    await page.reload();
    await expect(page.locator("#device-search")).toHaveValue("router");
    await expect(page.locator("#device-filters summary")).toContainText("(1)");
    await expect(page.locator("#th-name")).toHaveAttribute("aria-sort", "descending");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#dash-tbody")).toContainText("core-router");
    await page.locator(".dashboard-ip a").click();
    await page.getByRole("link", { name: "Dashboard" }).click();
    await expect(page.locator("#device-search")).toHaveValue("router");
    await expect(page.locator("#device-filters summary")).toContainText("(1)");
    await expect(page.locator("#th-name")).toHaveAttribute("aria-sort", "descending");
    await page.evaluate(() => window.refreshDashboard?.());
    await page.locator("#device-search").fill("missing");
    await expect(page.locator("#dash-tbody .empty")).toContainText("No devices match");
    await page.locator("#dashboard-clear-filters").click();
    await expect(page.locator("#device-search")).toHaveValue("");
    await expect(page.locator("#device-filters summary")).toContainText("(0)");
    await expect(page.locator("#dash-tbody tr")).toHaveCount(2);
});

test("dashboard empty inventory links to discovery", async ({ page }) => {
    await page.route("**/api/devices", route => route.fulfill({ json: [] }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#dash-tbody .empty")).toContainText("No devices registered");
    await expect(page.locator("#dash-tbody .empty a")).toHaveAttribute("href", "/discovery");
    await expect(page.locator("#dashboard-clear-filters")).toHaveCount(0);
});

test("dashboard refresh failure keeps data and offers a retry", async ({ page }) => {
    let fail = false;
    await page.route("**/api/devices", route => fail
        ? route.fulfill({ status: 503, json: { error: "fixture unavailable" } })
        : route.fulfill({ json: [{ id: 1, ip: "192.0.2.10", name: "router", status: "online" }] }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#dash-tbody")).toContainText("router");
    fail = true;
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator("#device-load-error")).toContainText("fixture unavailable");
    await expect(page.locator("#dash-tbody")).toContainText("router");
    fail = false;
    await page.locator("#device-load-retry").click();
    await expect(page.locator("#device-load-retry")).toBeHidden();
    await expect(page.locator("#device-load-error")).toBeEmpty();
});

test("dashboard and primary controls meet contrast targets in both themes", async ({ page }) => {
    await page.route("**/api/devices", route => route.fulfill({ json: [
        { id: 1, ip: "192.0.2.10", name: "router", status: "critical", error_spike: true },
    ] }));
    await page.goto("/");
    await page.evaluate(() => window.refreshDashboard?.());
    await expect(page.locator(".dashboard-ip a")).toBeVisible();
    const measure = async (selector: string, border = false): Promise<number> => page.locator(selector).first().evaluate((element, useBorder) => {
        const parse = (value: string): number[] => {
            const parts = value.match(/[\d.]+/g)?.map(Number);
            if (!parts || parts.length < 3) throw new Error(`Unsupported computed color: ${value}`);
            return [parts[0], parts[1], parts[2], parts[3] ?? 1];
        };
        const layers: number[][] = [];
        for (let node: Element | null = element; node; node = node.parentElement) {
            const color = parse(getComputedStyle(node).backgroundColor);
            layers.push(color);
            if (color[3] === 1) break;
        }
        let background = [255, 255, 255];
        for (const [r, g, b, alpha] of layers.reverse()) {
            background = [r, g, b].map((value, i) => value * alpha + background[i] * (1 - alpha));
        }
        const foreground = parse(useBorder ? getComputedStyle(element).borderTopColor : getComputedStyle(element).color);
        const luminance = (color: number[]): number => color.slice(0, 3).map(value => value / 255)
            .map(value => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4)
            .reduce((sum, value, i) => sum + value * [0.2126, 0.7152, 0.0722][i], 0);
        const values = [luminance(foreground), luminance(background)].sort((a, b) => b - a);
        return (values[0] + 0.05) / (values[1] + 0.05);
    }, border);
    for (const theme of ["light", "dark"]) {
        await page.locator("#theme-select").selectOption(theme);
        await page.locator("#theme-select").focus();
        await page.mouse.move(0, 0);
        for (const [name, selector, border] of [
            ["link", ".dashboard-ip a", false], ["spike badge", ".spike-badge", false],
            ["secondary text", ".summary-cards .card-label", false], ["input border", "#device-search", true],
        ] as const) {
            const ratio = await measure(selector, border);
            console.log(`${theme} ${name}: ${ratio.toFixed(2)}:1`);
            expect(ratio, `${theme} ${name}`).toBeGreaterThanOrEqual(border ? 3 : 4.5);
        }
        await page.locator("#device-search").fill("missing");
        const empty = await measure("#dash-tbody .empty");
        console.log(`${theme} empty text: ${empty.toFixed(2)}:1`);
        expect(empty, `${theme} empty text`).toBeGreaterThanOrEqual(4.5);
        await page.locator("#device-search").fill("");
    }
    await page.goto("/settings");
    const button = page.locator("#core-maintenance .btn-primary");
    await expect(button).toBeEnabled();
    for (const theme of ["light", "dark"]) {
        await page.locator("#theme-select").selectOption(theme);
        await page.mouse.move(0, 0);
        const normal = await measure("#core-maintenance .btn-primary");
        await button.hover();
        const hover = await measure("#core-maintenance .btn-primary");
        console.log(`${theme} primary: ${normal.toFixed(2)}:1; hover: ${hover.toFixed(2)}:1`);
        expect(normal, `${theme} primary`).toBeGreaterThanOrEqual(4.5);
        expect(hover, `${theme} primary hover`).toBeGreaterThanOrEqual(4.5);
    }
});

test("encoded IPv6 device paths support metadata edits, detail pages and removal", async ({ request }) => {
    const ip = "2001:db8::210";
    const encoded = encodeURIComponent(ip);
    try {
        expect((await request.post("/api/discovery/register", {
            data: [{ ip, name: "ipv6-switch", community: "public" }],
        })).ok()).toBeTruthy();
        expect((await request.post(`/api/device/${encoded}/metadata`, {
            data: { display_name: "東京IPv6-SW", tags: ["IPv6"] },
        })).ok()).toBeTruthy();
        const response = await request.get(`/device/${encoded}`);
        expect(response.ok()).toBeTruthy();
        expect(await response.text()).not.toContain("Device not found.");
        const devices = await (await request.get("/api/devices")).json();
        expect(devices.find((device: { ip: string }) => device.ip === ip).display_name).toBe("東京IPv6-SW");
    } finally {
        expect((await request.delete(`/api/device/${encoded}`)).ok()).toBeTruthy();
    }
});

test("device identity separates long names and IPv6 addresses across themes and languages", async ({ page, request }) => {
    const ip = "2001:db8:1234:5678:9abc:def0:1234:5678";
    const alias = "東京本社ネットワーク機器".repeat(5);
    const hostname = "long-hostname-".repeat(8);
    const device = { ip, name: hostname, display_name: alias, tags: ["Core"], status: "online" };
    try {
        expect((await request.post("/api/discovery/register", { data: [{ ip, name: hostname, community: "public" }] })).ok()).toBeTruthy();
        await page.route("**/api/device/*", route => route.fulfill({ json: device }));
        await page.goto(`/device/${encodeURIComponent(ip)}`);
        const title = page.locator("#dev-title");
        const meta = page.locator("#device-identity-meta");
        const ipScroll = meta.locator(".device-meta-ip-scroll");
        const ipValue = meta.locator(".device-meta-ip-value");
        await expect(title).toHaveText(alias);
        await expect(title).toHaveAttribute("title", alias);
        await expect(meta.locator("#device-meta-name")).toHaveText(alias);
        await expect(meta.locator("#device-meta-host")).toHaveText(hostname);
        await expect(ipValue).toHaveText(ip);
        await expect(page.locator("#device-identity .device-tag")).toHaveText("Core");
        await expect(meta.locator(".device-meta-label")).toHaveText(["IP Address", "Device Name", "Host Name"]);
        for (const width of [1280, 390, 320, 240]) {
            await page.setViewportSize({ width, height: 900 });
            for (const theme of ["dark", "light"]) {
                await page.locator("#theme-select").selectOption(theme);
                await expect(meta.locator(".device-meta-item").first()).toHaveCSS("background-color",
                    theme === "dark" ? "rgb(26, 43, 64)" : "rgb(247, 250, 252)");
                await expect(ipValue).toHaveCSS("color", theme === "dark" ? "rgb(238, 245, 251)" : "rgb(21, 35, 55)");
                const geometry = await ipScroll.evaluate(element => {
                    element.scrollLeft = 0;
                    const box = element.getBoundingClientRect();
                    const value = element.firstElementChild!.getBoundingClientRect();
                    const style = getComputedStyle(element.firstElementChild!);
                    return { boxLeft: box.left, boxRight: box.right, valueLeft: value.left, width: box.width, scrollWidth: element.scrollWidth, whiteSpace: style.whiteSpace, shrink: style.flexShrink, font: style.fontFamily };
                });
                expect(geometry.boxLeft).toBeGreaterThanOrEqual(0);
                expect(geometry.boxRight).toBeLessThanOrEqual(width);
                expect(geometry.valueLeft).toBeGreaterThanOrEqual(geometry.boxLeft - 1);
                expect(geometry.scrollWidth).toBeGreaterThanOrEqual(geometry.width - 1);
                expect(geometry.whiteSpace).toBe("nowrap");
                expect(geometry.shrink).toBe("0");
                expect(geometry.font).toContain("monospace");
                const right = await ipScroll.evaluate(element => {
                    element.scrollLeft = element.scrollWidth;
                    return element.firstElementChild!.getBoundingClientRect().right - element.getBoundingClientRect().right;
                });
                expect(right).toBeLessThanOrEqual(1);
                await expect(title).toHaveCSS("text-overflow", "ellipsis");
            }
        }
        await page.locator("#lang-select").selectOption("ja");
        await expect(meta.locator(".device-meta-label")).toHaveText(["IPアドレス", "機器名", "ホスト名"]);
        await page.evaluate(value => window.renderDetail?.({ ...value, display_name: null }), device);
        await expect(title).toHaveText(hostname);
        await expect(title).toHaveAttribute("title", hostname);
        await expect(meta.locator("#device-meta-name")).toHaveText("未設定");
        await expect(meta.locator("#device-meta-name")).toHaveClass(/is-unset/);
        await page.locator("#lang-select").selectOption("en");
        await expect(meta.locator("#device-meta-name")).toHaveText("Not set");
        await expect(meta.locator("#device-meta-host")).toHaveText(hostname);
        await page.evaluate(value => window.renderDetail?.({ ...value, display_name: "  ", name: "" }), device);
        await expect(title).toHaveText("-");
        await expect(meta.locator("#device-meta-name")).toHaveText("Not set");
        await expect(meta.locator("#device-meta-host")).toHaveText("-");
    } finally { await request.delete(`/api/device/${encodeURIComponent(ip)}`); }
});

test("alias and tag chips edit Japanese safely, retaining edits after API failure", async ({ page }) => {
    await page.route("**/api/devices", (route) => route.fulfill({ json: [] }));
    await page.route("**/api/device/*", (route) => route.fulfill({
        json: { ip: "192.0.2.1", name: "original-sysName", display_name: "東京SW", tags: ["Core"], status: "online" },
    }));
    let payload: { display_name: string | null; tags: string[] } | undefined;
    let fail = true;
    await page.route("**/api/device/*/metadata", async (route) => {
        payload = route.request().postDataJSON();
        await route.fulfill(fail ? { status: 400, json: { error: "Save rejected" } } : { json: { ok: true } });
    });
    await page.goto("/");
    await page.evaluate(() => {
        document.body.insertAdjacentHTML("beforeend", "<div><h1 id='dev-title'></h1></div>");
    });
    await page.addScriptTag({ url: "/static/js/device-detail.js" });
    await page.addScriptTag({
        content: `TracePulseDeviceDetail.renderDetail({
        ip:"192.0.2.1",name:"original-sysName",display_name:"東京SW",tags:["Core"]
    });` });
    await expect(page.locator("#dev-title")).toContainText("東京SW");
    await expect(page.locator("#device-identity")).toContainText("original-sysName");
    await page.locator("#edit-device-metadata").click();
    const dialog = page.locator("#device-metadata-dialog");
    await dialog.getByLabel("Display name", { exact: true }).fill("大阪支店SW-01");
    await dialog.getByLabel("Remove Core", { exact: true }).click();
    await dialog.getByLabel("Tags", { exact: true }).fill("東京HQ");
    await dialog.getByRole("button", { name: "Add tag", exact: true }).click();
    await dialog.getByLabel("Tags", { exact: true }).fill("<img src=x onerror=alert(1)>");
    await dialog.getByLabel("Tags", { exact: true }).press("Enter");
    await expect(dialog.locator("#device-tag-chips img")).toHaveCount(0);
    await dialog.getByRole("button", { name: "Save", exact: true }).click();
    await expect(dialog.getByRole("alert")).toContainText("Save rejected");
    await expect(dialog.getByLabel("Display name", { exact: true })).toHaveValue("大阪支店SW-01");
    expect(payload).toEqual({ display_name: "大阪支店SW-01", tags: ["東京HQ", "<img src=x onerror=alert(1)>"] });
    fail = false;
    await dialog.getByRole("button", { name: "Save", exact: true }).click();
    await expect(dialog).not.toBeVisible();
    await expect(page.locator("#dev-title")).toHaveText("大阪支店SW-01");
    await expect(page.locator("#device-meta-name")).toHaveText("大阪支店SW-01");
    await expect(page.locator("#device-meta-host")).toHaveText("original-sysName");
    await expect(page.locator("#device-identity img")).toHaveCount(0);
    await expect(page.locator("#device-identity .device-tag")).toHaveText(["東京HQ", "<img src=x onerror=alert(1)>"]);
    await page.locator("#edit-device-metadata").click();
    await dialog.getByLabel("Display name", { exact: true }).fill("");
    await dialog.getByRole("button", { name: "Save", exact: true }).click();
    await expect(dialog).not.toBeVisible();
    expect(payload?.display_name).toBeNull();
    await expect(page.locator("#dev-title")).toHaveText("original-sysName");
    await expect(page.locator("#device-meta-name")).toHaveText("Not set");
});
