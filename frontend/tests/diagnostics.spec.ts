import { expect, test } from "@playwright/test";

test("device diagnostics deep link displays the form while the automatic probe runs", async ({ page }) => {
    let finish: (() => void) | undefined;
    let posts = 0;
    let body = "";
    await page.route("**/diagnostics**", async route => {
        if (route.request().method() !== "POST") return route.continue();
        posts++;
        body = route.request().postData() || "";
        await new Promise<void>(resolve => { finish = resolve; });
        await route.fulfill({ contentType: "text/html", body: "<html><body>diagnostics complete</body></html>" });
    });
    await page.goto("/diagnostics?ip=192.0.2.1");
    await expect(page.getByRole("heading", { name: "SNMP Diagnostics", exact: true })).toBeVisible();
    await expect(page.locator("#diag-ip")).toHaveValue("192.0.2.1");
    await expect(page.locator("#diag-run-btn")).toBeDisabled();
    await expect(page.locator("#diag-progress")).toContainText("Diagnosing");
    await expect.poll(() => typeof finish).toBe("function");
    expect(posts).toBe(1);
    expect(new URLSearchParams(body).get("ip")).toBe("192.0.2.1");
    expect(new URLSearchParams(body).get("community")).toBe("");
    finish!();
    await expect(page.locator("body")).toHaveText("diagnostics complete");
    expect(posts).toBe(1);
});

test("automatic diagnostics reports HTTP failures and permits retry", async ({ page }) => {
    await page.route("**/diagnostics", route => route.fulfill({ status: 403, body: "Forbidden" }));
    await page.goto("/diagnostics?ip=192.0.2.1");
    await expect(page.locator("#diag-progress")).toContainText("HTTP 403");
    await expect(page.locator("#diag-run-btn")).toBeEnabled();
    await expect(page.locator("#diag-ip")).toHaveValue("192.0.2.1");
});

for (const [language, width] of [["en", 1280], ["ja", 375]] as const) {
    test(`SNMP diagnostics shows elapsed time and stops on completion (${language})`, async ({ page }) => {
        await page.setViewportSize({ width, height: 900 });
        await page.addInitScript(lang => {
            localStorage.setItem("tracepulse-onboarding-v1", "done");
            localStorage.setItem("tracepulse-lang", lang);
        }, language);
        let finish: (() => void) | undefined;
        await page.route("**/diagnostics", async route => {
            if (route.request().method() !== "POST") return route.continue();
            await new Promise<void>(resolve => { finish = resolve; });
            await route.fulfill({ contentType: "text/html", body: "<html><body>diagnostics complete</body></html>" });
        });
        await page.goto("/diagnostics");
        await page.clock.install();
        await page.evaluate(() => {
            const counts = { cleared: 0 };
            Object.assign(window, { __diagnosticTimerCounts: counts });
            const clear = window.clearInterval;
            window.clearInterval = id => { counts.cleared++; clear.call(window, id); };
        });
        await page.locator("#diag-ip").fill("192.0.2.1");
        await page.locator("#diag-run-btn").click();
        await expect(page.locator("#diag-run-btn")).toBeDisabled();
        await expect.poll(() => !!finish).toBe(true);
        await page.clock.fastForward(3000);
        await expect(page.locator("#diag-progress")).toContainText(language === "ja" ? "診断中… (3秒)" : "Diagnosing… (3s)");
        await expect(page.locator("#diag-progress")).toContainText(language === "ja" ? "ハードウェアセンサー" : "hardware sensors");
        expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
        finish!();
        await expect(page.locator("body")).toHaveText("diagnostics complete");
        expect(await page.evaluate(() => Reflect.get(window, "__diagnosticTimerCounts").cleared)).toBe(1);
    });
}

test("SNMP diagnostics stops its timer on connection failure", async ({ page }) => {
    await page.goto("/diagnostics");
    let fail: (() => void) | undefined;
    await page.route("**/diagnostics", async route => {
        await new Promise<void>(resolve => { fail = resolve; });
        await route.abort("failed");
    });

    await page.clock.install();
    await page.locator("#diag-ip").fill("192.0.2.1");
    await page.locator("#diag-run-btn").click();
    await expect.poll(() => !!fail).toBe(true);
    await page.clock.fastForward(2000);
    fail!();
    await expect(page.locator("#diag-run-btn")).toBeEnabled();
    const error = await page.locator("#diag-progress").textContent();
    expect(error).toContain("Failed to fetch");
    await page.clock.fastForward(3000);
    await expect(page.locator("#diag-progress")).toHaveText(error!);
});

test("diagnostic tables scroll without hiding identifiers and use quiet normal states", async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 800 });
    await page.goto("/diagnostics");
    await page.evaluate(() => {
        const content = document.createElement("section");
        content.innerHTML = `<h3 id="test-heading">Sensors</h3><div class="diag-table-scroll" role="region" tabindex="0" aria-labelledby="test-heading"><table class="probe-table"><thead><tr><th>Sensor</th><th>OID</th><th>Value</th><th>Status</th></tr></thead><tbody><tr><td>Temperature sensor</td><td><code>1.3.6.1.4.1.999999.100.200.300.400</code></td><td>42</td><td><span class="diag-pill ok">ok</span></td></tr></tbody></table></div>`;
        document.querySelector("main")!.append(content);
    });
    const scroll = page.getByRole("region", { name: "Sensors" });
    for (const theme of ["dark", "light"]) {
        await page.locator("#theme-select").selectOption(theme);
        expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
        expect(await scroll.evaluate(element => element.scrollWidth > element.clientWidth)).toBe(true);
        await expect(scroll.locator("code")).toHaveText("1.3.6.1.4.1.999999.100.200.300.400");
        await expect(scroll.locator(".diag-pill.ok")).toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    }
});
