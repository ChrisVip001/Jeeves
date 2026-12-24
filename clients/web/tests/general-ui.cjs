// Optional end-to-end regression. The real local service serves its embedded UI.
// A loopback provider returns fixed replies and shell commands in a disposable workspace.
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const readline = require("node:readline");
const { setTimeout: delay } = require("node:timers/promises");
const { chromium } = require(process.env.JEEVES_TEST_PLAYWRIGHT || "playwright");

const binary = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug", "jeeves");
const requests = [];
let command = "", holdReply, dropReply;
const model = http.createServer(async (req, res) => {
  if (req.method !== "POST") return res.end(JSON.stringify({ data: [{ id: "gpt-6.2-sol" }] }));
  let body = "";
  for await (const chunk of req) body += chunk;
  requests.push(JSON.parse(body));
  if (holdReply) await holdReply;
  if (dropReply) {
    res.writeHead(200, { "Content-Type": "text/event-stream", "Content-Length": "500" });
    res.write('data: {"type":"response.output_text.delta","delta":"temporary"}\n\n');
    return setTimeout(() => res.destroy(), 25);
  }
  const text = !requests.at(-1).tools?.length ? '["检查改动"]'
    : command ? "我会更新状态文件并读回内容。" : "已完成本轮操作。" +
    (requests.length === 2 ? "\n\n$x=1" + "+1".repeat(80) + "$" : "") +
    (requests.length === 11 ? "\n\n[中文标题](report.md#macos-隔离-shell) · "
      + "[重复标题](report.md#macos-%E9%9A%94%E7%A6%BB-shell-1) · "
      + "[不存在的章节](report.md#missing) · [工作区外](../external.md#heading)" : "");
  const output = [{ type: "message", role: "assistant", content: [{ type: "output_text", text }] }];
  if (command) {
    output.push({ type: "function_call", call_id: "call_" + requests.length, name: "bash",
      arguments: JSON.stringify({ command }) });
    command = "";
  }
  res.writeHead(200, { "Content-Type": "text/event-stream" });
  for (const part of [{ type: "response.output_text.delta", delta: text },
    { type: "response.completed", response: { status: "completed", output,
      usage: { input_tokens: 1420, output_tokens: 87 } } }]) {
    res.write("data: " + JSON.stringify(part) + "\n\n");
  }
  res.end();
});

async function checkSettingsLayout(page) {
  const desktop = page.viewportSize();
  const settings = page.locator("dialog.settings");
  await page.locator("#settings").click();
  for (const language of ["en", "zh"]) {
    await settings.locator("nav [data-tab=appearance]").click();
    await settings.locator(".pane select:has(option[value=zh])").selectOption(language);
    await page.waitForFunction(lang => document.documentElement.lang === lang, language === "zh" ? "zh-CN" : "en");
    for (const [tab, ready] of [["appearance", "select"], ["defaults", ".card"], ["account", ".model-conn"]]) {
      await settings.locator(`nav [data-tab="${tab}"]`).click();
      const pane = settings.locator(`.pane[data-tab="${tab}"]`);
      await pane.locator(ready).first().waitFor();
      if (tab === "account") {
        const connection = pane.locator(".model-conn").first();
        if (await connection.getAttribute("aria-expanded") !== "true") await connection.locator(".what").click();
        await pane.locator(".model-checklist-row").first().waitFor();
        const add = pane.locator(".model-list-tools input[type=text]");
        await add.fill("custom/" + "model".repeat(32));
        await add.press("Enter");
        assert.ok(await pane.locator('.model-checklist input[data-name^="custom/"]').isChecked());
      }
      for (const width of [1440, 761, 390, 320]) {
        await page.setViewportSize({ ...desktop, width });
        const issues = await pane.evaluate(root => {
          const problems = [];
          for (const el of root.querySelectorAll(".card, .seg, .wb-field, .model-checklist, .appearance-row")) {
            if (el.clientWidth && el.scrollWidth > el.clientWidth + 1) problems.push(el.className);
          }
          // A squeezed heading can wrap one letter per line without overflowing its card.
          const label = root.querySelector(".model-list-card .what");
          if (label && label.clientWidth < label.parentElement.clientWidth * .7) problems.push("model list heading");
          return problems;
        });
        assert.deepEqual(issues, [], `${language} ${tab} at ${width}px: ${issues.join(", ")}`);
      }
      if (tab === "account") {
        // Exercise both actions at the smallest width, putting the fixture back for the next check.
        await pane.locator(".model-list-actions .ink").click();
        await pane.locator(".model-list-actions button:not(.ink):enabled").click();
        await pane.locator('.model-checklist input[data-name^="custom/"]').waitFor({ state: "detached" });
      }
      await page.setViewportSize(desktop);
    }
  }
  await page.keyboard.press("Escape");
  console.log("PASS bilingual settings layout and long model IDs on desktop, split and mobile widths");
}

async function check(browser, configured) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "general-ui-")));
  const cwd = path.join(dir, "workspace"), home = path.join(dir, "local");
  fs.mkdirSync(cwd);
  const status = path.join(cwd, "status.txt");
  fs.writeFileSync(status, "pending\n");
  if (configured) {
    fs.mkdirSync(path.join(home, "general"), { recursive: true });
    fs.writeFileSync(path.join(home, "general/config.json"), JSON.stringify({
      provider: "openai-responses", model: "gpt-6.2-sol", reasoning: "medium",
      api_base: "http://127.0.0.1:" + model.address().port + "/v1", api_key_env: "OPENAI_API_KEY",
    }));
  }
  const service = spawn(binary, ["web", "--port", "0", "--json", "--no-open"], { cwd,
    env: { HOME: dir, JEEVES_HOME: home, PATH: process.env.PATH, TMPDIR: dir,
      ...(configured && { OPENAI_API_KEY: "local-test-example" }) },
    stdio: ["ignore", "pipe", "inherit"] });
  const errors = [];
  const context = await browser.newContext({ viewport: { width: configured ? 1400 : 390, height: 844 },
    reducedMotion: "reduce", hasTouch: !configured });
  const page = await context.newPage();
  page.setDefaultTimeout(7000);
  page.on("pageerror", error => errors.push(error.message));
  const find = selector => page.locator(selector);
  const input = find("#input");
  const send = async text => { await input.fill(text); await input.press("Enter"); };
  const shot = async name => {
    if (process.env.JEEVES_UI_SCREENSHOTS) await page.screenshot({
      path: path.join(process.env.JEEVES_UI_SCREENSHOTS, name + ".png") });
  };
  const idle = () => find("#stop").waitFor({ state: "hidden" });
  const narrow = async () => assert.ok(await page.evaluate(() =>
    document.documentElement.scrollWidth <= innerWidth && document.querySelector("#composer").scrollWidth
      <= document.querySelector("#composer").clientWidth + 1), "composer overflow");
  try {
    const lines = readline.createInterface({ input: service.stdout });
    const [line] = await once(lines, "line", { signal: AbortSignal.timeout(10000) });
    const { url } = JSON.parse(line);
    await page.addInitScript(() => {
      localStorage.setItem("jeeves.appearance", JSON.stringify({
        language: "zh", font: "system", size: 14, density: "comfortable",
      }));
      sessionStorage.setItem("jeeves.splashed", "1");
    });
    await page.goto(url);
    await find(".welcome-scope").waitFor();
    if (!configured) {
      await input.fill("保留这份草稿");
      await narrow();
      await shot("welcome");
      await input.press("Enter");
      await find("dialog .service-tile").first().waitFor();
      assert.ok(await find("dialog .service-tile").count() > 1);
      await shot("picker");
      await page.keyboard.press("Escape");
      assert.equal(await input.inputValue(), "保留这份草稿");
      assert.equal(requests.length, 0);
      assert.deepEqual(errors, []);
      return;
    }
    assert.ok(!fs.existsSync(path.join(dir, ".codex")), "API key sessions do not launch Codex");
    await shot("ready");
    await checkSettingsLayout(page);
    await page.keyboard.press("Control+/");
    await find("dialog .list").waitFor();
    assert.ok((await find("dialog .list").innerText()).includes(await find("#new kbd").innerText()));
    await page.keyboard.press("Escape");
    command = "printf 'ready\\n' > status.txt && cat status.txt";
    await send("更新 status.txt 并读回结果");
    await page.waitForSelector(".trust-folder, .you");
    if (await find(".trust-folder").isVisible()) await find("dialog .choices button").last().click();
    const result = find("#log .turn-result");
    await result.waitFor();
    assert.match(await result.innerText(), /\+1.*−1/s);
    assert.equal(await find("#log .turn .exit-ok").count(), 1);
    assert.equal(fs.readFileSync(status, "utf8"), "ready\n");
    assert.equal(await find("#desktop-control").isVisible(), false);
    const mac = await context.newPage();
    mac.setDefaultTimeout(7000);
    mac.on("pageerror", error => errors.push(error.message));
    await mac.addInitScript(() => {
      window.jeevesDesktop = {
        platform: "darwin",
        onCommand: handler => { window.macCommand = handler; },
        setShortcuts: async keys => { window.macKeys = keys; return true; },
      };
      sessionStorage.setItem("jeeves.splashed", "1");
    });
    const launches = [], destinations = [];
    let releaseOverview;
    const overview = new Promise(resolve => { releaseOverview = resolve; });
    await mac.route("**/api/state*", async route => { await overview; await route.continue(); });
    let created = 0;
    mac.on("request", request => {
      if (new URL(request.url()).pathname === "/api/sessions" && request.method() === "POST") created++;
    });
    await mac.route("**/api/sessions/*/desktop", async route => {
      destinations.push(new URL(route.request().url()).pathname);
      launches.push(route.request().postDataJSON());
      await route.fulfill({ json: { opened: true } });
    });
    await mac.goto(page.url(), { waitUntil: "domcontentloaded" });
    await mac.waitForFunction(() => window.macKeys?.desktopControl && window.macCommand);
    await mac.evaluate(() => window.macCommand("desktop-control"));
    releaseOverview();
    await mac.waitForFunction(() => !document.querySelector("#desktop-control").disabled);
    assert.equal(created, 0, "cold launch must wait for the selected conversation");
    assert.deepEqual(launches.splice(0), [{ model: "gpt-6.2-sol" }]);
    assert.deepEqual(destinations, ["/api/sessions/" + new URL(page.url()).hash.slice(1) + "/desktop"]);
    await mac.locator("#log .turn .exit-ok").waitFor();
    await mac.locator("#input").fill("普通对话的草稿");
    const openControl = mac.locator("#desktop-control");
    assert.equal(await mac.locator("#side #desktop-control").count(), 1);
    assert.equal(await mac.locator("#composer #desktop-control").count(), 0);
    assert.equal(await mac.evaluate(() => window.macKeys.desktopControl), "Mod+Shift+Space");
    assert.match(await openControl.locator("kbd").innerText(), /空格|Space/);
    assert.equal(await mac.getByRole("button", { name: /操作电脑.*(空格|Space)/ }).count(), 1);
    assert.equal(launches.length, 0);
    await openControl.click();
    await mac.waitForFunction(() => !document.querySelector("#desktop-control").disabled);
    await mac.evaluate(() => window.macCommand("desktop-control"));
    await mac.waitForFunction(() => !document.querySelector("#desktop-control").disabled);
    assert.deepEqual(launches, [{ model: "gpt-6.2-sol" }, { model: "gpt-6.2-sol" }]);
    assert.equal(await mac.locator("#input").inputValue(), "普通对话的草稿");
    assert.equal(await openControl.getAttribute("title"), "操作电脑");
    if (process.env.JEEVES_UI_SCREENSHOTS) await mac.screenshot({
      path: path.join(process.env.JEEVES_UI_SCREENSHOTS, "desktop-control.png") });
    await mac.close();
    console.log("PASS macOS cold start, sidebar and shortcut use the restored chat and preserve the draft");
    // The header button searches the conversation body, not just its title.
    const findButton = find("#find-conversation");
    await findButton.click();
    assert.equal(await findButton.getAttribute("aria-expanded"), "true");
    assert.ok(await find("#findtext").evaluate(el => document.activeElement === el));
    await find("#findtext").fill("status.txt");
    await page.waitForFunction(() => /1 of [1-9]/.test(document.querySelector("#findcount").textContent));
    const count = await find("#findcount").innerText();
    assert.ok(Number(count.split(" of ")[1]) > 1);
    await find("#findnext").click();
    assert.match(await find("#findcount").innerText(), /^2 of /);
    await find("#findprev").click();
    assert.match(await find("#findcount").innerText(), /^1 of /);
    await find("#findtext").fill("no-such-conversation-word-7391");
    await page.waitForFunction(() => document.querySelector("#findcount").textContent === "none");
    await find("#findclose").click();
    assert.equal(await findButton.getAttribute("aria-expanded"), "false");
    await page.setViewportSize({ width: 320, height: 740 });
    await findButton.click();
    assert.ok(await find("#findbar").evaluate(el => el.getBoundingClientRect().right <= innerWidth));
    await find("#findtext").press("Escape");
    await page.setViewportSize({ width: 1400, height: 844 });
    await shot("result");
    await result.locator(".files").click();
    await find("#drawer .d-file").first().waitFor();
    await find('.turn-evidence[data-verification="not_run"]').waitFor();
    const runCheck = async (script, outcome) => {
      await find(".turn-evidence input").fill(script);
      await find(".turn-evidence .btn").click();
      await find('.turn-evidence[data-verification="' + outcome + '"]').waitFor();
      assert.equal(requests.length, 2, "manual checks must not invoke the model");
    };
    await runCheck("grep -q missing status.txt", "failed");
    await runCheck("grep -q ready status.txt", "passed");
    await shot("diff");
    await page.setViewportSize({ width: 320, height: 740 });
    assert.ok(await find(".turn-evidence").evaluate(node => node.scrollWidth <= node.clientWidth + 1));
    await page.setViewportSize({ width: 761, height: 844 });
    assert.ok(await find("#drawer-close").evaluate(el => el.getBoundingClientRect().right <= innerWidth),
      "drawer close button outside viewport");
    assert.ok(await find("#log span.math").first().evaluate(el => {
      const log = el.closest("#log");
      return el.scrollWidth > el.clientWidth && log.scrollWidth <= log.clientWidth + 1;
    }), "wide inline math should scroll locally");
    await find("#drawer-close").click();
    await page.setViewportSize({ width: 1400, height: 844 });
    await result.locator(".quiet").first().click();
    await find("dialog input").fill("请检查格式");
    await find("dialog .ink").click();
    assert.match(await input.inputValue(), /status\.txt.*请检查格式/s);
    await input.fill("");
    await result.locator(".quiet").last().click();
    await find("dialog .files-list").waitFor();
    await find("dialog .ink").click();
    await page.waitForFunction(() => document.querySelectorAll(".turn-result .quiet").length === 1);
    assert.equal(fs.readFileSync(status, "utf8"), "pending\n");
    assert.equal(requests.length, 2);
    console.log("PASS actual diff, command evidence, feedback draft and verified restore");

    const wait = "for i in {1..150}; do [ -f ../release ] && break; sleep .1; done";
    command = wait;
    await send("等待检查");
    await find(".turn.live [data-kind=tool]").waitFor({ state: "attached" });
    await find("#app.noside").waitFor();
    await page.mouse.move(3, 250);
    await find("#app.nav #pin-side").click();
    await find("#app:not(.noside)").waitFor();
    await find("#pin-side").click();
    await page.mouse.move(600, 310);
    await find("#app.noside").waitFor();
    await send("核对编码");
    const steering = find('#outbox [data-mode="steer"]'), queue = find('#outbox [data-mode="queue"]');
    await steering.waitFor();
    await find("#delivery").selectOption("queue");
    await send("核对编码");
    await queue.waitFor();
    await shot("queue");
    await input.fill("多行草稿\n".repeat(28));
    await page.setViewportSize({ width: 720, height: 470 });
    for (const control of ["#stop", "#send"]) {
      assert.ok(await find(control).evaluate(el => el.getBoundingClientRect().bottom <= innerHeight),
        `${control} below a long draft`);
    }
    await input.fill("");
    await page.setViewportSize({ width: 1400, height: 844 });
    await queue.locator(".link").click();
    await queue.waitFor({ state: "detached" });
    assert.equal(await input.inputValue(), "核对编码");
    assert.equal(await steering.count(), 1);
    await find("#delivery").selectOption("queue");
    await send("下一步检查文件大小");
    await queue.waitFor();
    fs.writeFileSync(path.join(dir, "release"), "");
    await idle();
    assert.equal(requests.length, 5);
    assert.match(JSON.stringify(requests[3].input), /核对编码/);
    assert.doesNotMatch(JSON.stringify(requests[3].input), /下一步检查文件大小/);
    assert.match(JSON.stringify(requests[4].input), /下一步检查文件大小/);
    assert.equal(await find("#log .you.queued").count(), 1);
    await page.reload();
    await find("#log .you.queued").waitFor();
    assert.deepEqual(await find("#log .you:not(.queued)").evaluateAll(nodes => nodes.map(n => n.dataset.n)),
      ["0", "1", "2"]);
    console.log("PASS sidebar, steer, identical queued text, take back, next turn, reload");

    await page.setViewportSize({ width: 390, height: 844 });
    command = "printf 'started\\n' > status.txt; sleep 15";
    await send("开始可中断操作");
    await find(".turn.live [data-kind=tool]").waitFor({ state: "attached" });
    await find("#delivery").selectOption("queue");
    await send("这条消息不能自动执行");
    await queue.waitFor();
    await input.fill("保留我输入的补充");
    await page.setViewportSize({ width: 320, height: 740 });
    await narrow();
    await page.setViewportSize({ width: 390, height: 844 });
    await narrow();
    await shot("running");
    await find("#stop").click();
    await idle();
    assert.equal(await input.inputValue(), "这条消息不能自动执行\n\n保留我输入的补充");
    assert.equal(await find("#outbox .queued").count(), 0);
    await find(".turn .warn").filter({ hasText: "结果待核对" }).waitFor();
    const actions = find("#log .receipt .again");
    await actions.getByText("查看命令").click();
    assert.match(await find("#log .turn[open] .cmd").last().innerText(), /status.txt/);
    await find("#log .turn[open] > summary").last().click();
    await result.waitFor();
    if (await find("#latest").isVisible()) await find("#latest").click();
    await shot("stopped");
    await actions.getByText("重发原请求").click();
    await find("dialog .danger").waitFor();
    await shot("confirm");
    await page.keyboard.press("Escape");
    assert.equal(requests.length, 6);
    // A new request is refused while command side effects require review.
    await input.press("Enter");
    await page.waitForFunction(() => document.querySelectorAll(".receipt.err").length === 2);
    await idle();
    assert.equal(requests.length, 6);
    assert.match(await input.inputValue(), /保留我输入的补充/);
    await actions.getByText("修改后继续").click();
    await find("dialog .ink").click();
    await page.waitForFunction(() => document.querySelector("#input").value.includes("开始可中断操作"));
    assert.match(await input.inputValue(), /保留我输入的补充/);
    assert.equal(fs.readFileSync(status, "utf8"), "started\n");
    assert.equal(requests.length, 6);
    console.log("PASS mobile stop, review, cancelled resend, conversation-only recovery and draft");

    let release;
    holdReply = new Promise(resolve => { release = resolve; });
    await send("等待最后一次回复");
    await find(".turn.live").filter({ hasText: "等待模型回复" }).waitFor();
    await send("迟到的要求");
    await steering.waitFor();
    release();
    holdReply = null;
    await idle();
    assert.equal(await input.inputValue(), "迟到的要求");
    assert.equal(requests.length, 7);
    command = "printf '++ new\\n' > 状态.txt; exit 7";
    await send("记录一次失败的命令");
    await result.waitFor();
    assert.match(await result.innerText(), /\+1.*−0/s);
    await find(".turn .warn").filter({ hasText: "1 条失败" }).waitFor();
    await result.locator(".files").click();
    await find('#drawer .d-file[data-path="状态.txt"] .d-add').first().waitFor();
    assert.equal(requests.length, 9);
    assert.doesNotMatch(JSON.stringify(requests[7].input), /迟到的要求/);
    console.log("PASS late guidance returned, nonzero exit, UTF-8 filename and literal ++ content");

    await find("#drawer-close").click();
    await page.setViewportSize({ width: 1240, height: 844 });
    const pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
    fs.writeFileSync(path.join(cwd, "sample"), Buffer.from(pixel, "base64"));
    fs.writeFileSync(path.join(dir, "external.md"), "outside workspace");
    const body = "\nText between headings.\n".repeat(40);
    const report = "# Findings\n" + body + "\n## macOS **隔离** Shell\n" + body + "\n## macOS 隔离 Shell\n" + body;
    command = "printf 'name,value\\n\"Jeeves, General\",42\\n' > totals.csv; printf '%s' '" + report + "' > report.md; "
      + "cp sample plot.png; ln -s ../external.md linked.md";
    await send("输出表格、图和报告");
    await result.locator(".files").filter({ hasText: "4 个文件有改动" }).waitFor();
    const preview = async name => {
      await result.locator(".files").click();
      await find('.d-file[data-path="' + name + '"] .preview-change').click();
    };
    await preview("totals.csv");
    await find(".file-preview .data-table").waitFor();
    assert.match(await find(".data-table").innerText(), /Jeeves, General\s+42/);
    await shot("table");
    await find("#drawer-close").click();
    await preview("report.md");
    await find(".preview-markdown").filter({ hasText: "Findings" }).waitFor();
    await find("#drawer-close").click();
    await preview("plot.png");
    await page.waitForFunction(() => document.querySelector(".picture-stage img")?.naturalWidth === 1);
    await find(".picture-close").click();
    await find("#drawer-close").click();
    await preview("linked.md");
    await find(".preview-error").waitFor();
    assert.doesNotMatch(await find(".preview-error").innerText(), /outside workspace$/);
    await find("#drawer-close").click();
    assert.equal(requests.length, 11);
    console.log("PASS independent checks, CSV, image, Markdown, and refusal of an external symlink");
    const sectionLink = label => page.getByRole("button", { name: label, exact: true });
    const sectionInView = index => page.waitForFunction(i => {
      const panel = document.querySelector(".file-preview:not([hidden])");
      const heading = panel?.querySelectorAll(".preview-markdown h2")[i];
      if (!heading) return false;
      const top = heading.getBoundingClientRect().top - panel.getBoundingClientRect().top;
      return panel.scrollTop > 0 && top >= 0 && top < 32;
    }, index);
    await sectionLink("中文标题").click();
    await sectionInView(0);
    await sectionLink("重复标题").click();
    await sectionInView(1);
    assert.equal(await page.getByRole("tab", { name: "report.md", exact: true }).count(), 1);
    await sectionLink("不存在的章节").click();
    assert.equal(await find(".file-preview:not([hidden])").evaluate(panel => panel.scrollTop), 0);
    await find("#drawer-close").click();
    await sectionLink("工作区外").click();
    assert.equal(await find(".file-preview:not([hidden]) .preview-error").innerText(),
      "That path is outside this working folder.");
    await find("#drawer-close").click();
    console.log("PASS section links, encoded and duplicate headings, missing sections and workspace boundary");
    command = "sleep 15";
    await send("从第二个标签页停止");
    await find(".turn.live [data-kind=tool]").waitFor({ state: "attached" });
    const other = await context.newPage();
    other.setDefaultTimeout(7000);
    try {
      await other.bringToFront();
      const runningUrl = page.url();
      await other.goto(runningUrl);
      const liveUser = other.locator("#log .you").filter({ hasText: "从第二个标签页停止" });
      const liveCommand = other.locator(".turn.live [data-kind=tool]").filter({ hasText: "sleep 15" });
      await liveUser.waitFor();
      await liveCommand.waitFor({ state: "attached" });
      assert.equal(await liveUser.count(), 1);
      await other.locator("#app.noside").waitFor();
      await other.mouse.move(3, 250);
      await other.locator("#app.nav #pin-side").click();
      await other.locator("#new").click();
      await other.locator(".welcome-scope").waitFor();
      await other.locator("#sessions .row.busy").click();
      await other.waitForURL(runningUrl);
      await liveUser.waitFor();
      await liveCommand.waitFor({ state: "attached" });
      const posts = [];
      other.on("request", r => {
        if (r.method() === "POST") posts.push(new URL(r.url()).pathname);
      });
      const beforeStop = await other.evaluate(() => ({ session: view.session, busy: view.state?.busy,
        stopping: view.state?.stopping, inert: document.querySelector("main").inert }));
      const stopped = other.waitForResponse(r => r.request().method() === "POST"
        && new URL(r.url()).pathname === `/api/sessions/${new URL(runningUrl).hash.slice(1)}/interrupt`);
      await other.locator("#stop").click();
      try {
        assert.equal((await (await stopped).json()).ok, true);
      } catch (error) {
        console.error("Stop diagnostics", beforeStop, posts);
        throw error;
      }
      await other.locator("#log .receipt .again").waitFor();
      await idle();
      const recovery = other.locator("#log .receipt .again");
      for (const label of ["查看命令", "核对改动", "修改后继续", "重发原请求"]) {
        await recovery.getByRole("button", { name: label, exact: true }).waitFor();
      }
      assert.equal(requests.length, 12);
    } finally { await other.close(); }
    console.log("PASS open, leave, reselect and stop a conversation during an active turn");
    const trustCwd = path.join(dir, "trust-review");
    fs.mkdirSync(path.join(trustCwd, ".jeeves", "skills", "review"), { recursive: true });
    fs.writeFileSync(path.join(trustCwd, ".jeeves", "skills", "review", "SKILL.md"),
      "# Review fixture\nTrusted body\n");
    fs.writeFileSync(path.join(trustCwd, "AGENTS.md"), "Reviewed guidance\n");
    const trustState = () => page.evaluate(async folder => {
      const response = await fetch("/api/state?cwd=" + encodeURIComponent(folder),
        { headers: window.jeevesAuthHeaders() });
      return (await response.json()).trust_state;
    }, trustCwd);
    await page.evaluate(folder => openFolder(folder), trustCwd);
    command = "";
    await send("核对项目信任");
    await find("dialog .choices button").first().waitFor();
    assert.match(await find("dialog").innerText(), /你信任这个文件夹里的文件吗/);
    const trusted = page.waitForResponse(r => r.request().method() === "POST"
      && new URL(r.url()).pathname === "/api/trust");
    await find("dialog .choices button").first().click();
    assert.equal((await trusted).status(), 200);
    await idle();
    assert.equal(await trustState(), "trusted");
    assert.equal(await find("#trust-review").isVisible(), false);
    // A later write to a trusted instruction file withholds it and asks for review.
    fs.writeFileSync(path.join(trustCwd, "AGENTS.md"), "Changed after trust\n");
    await page.evaluate(() => loadOverview());
    const review = find("#trust-review");
    await review.filter({ hasText: "项目文件已变更" }).waitFor();
    assert.match(await review.innerText(), /重新确认信任/);
    assert.equal(await trustState(), "changed");
    const reviewed = page.waitForResponse(r => r.request().method() === "POST"
      && new URL(r.url()).pathname === "/api/trust");
    await review.click();
    await find("dialog").filter({ hasText: "加载当前的项目文件？" }).waitFor();
    await find("dialog .choices button").first().click();
    assert.equal((await reviewed).status(), 200);
    await review.waitFor({ state: "hidden" });
    assert.equal(await trustState(), "trusted");
    console.log("PASS changed project files prompt for trust review until confirmed again");
    await page.evaluate(folder => openFolder(folder), cwd);
    if (process.platform === "darwin" && fs.existsSync("/usr/bin/sandbox-exec")) {
      await find("#new").click();
      await find(".shell-option input").check();
      await shot("isolated");
      const created = page.waitForResponse(r => r.request().method() === "POST"
        && new URL(r.url()).pathname === "/api/sessions" && r.status() === 201);
      command = "printf allowed > confined.txt; if cat ../external.md; then touch leaked; exit 1; fi";
      await send("使用隔离模式");
      const made = await (await created).json();
      assert.equal(made.meta.shell, "isolated");
      await find("#log .turn-result .files").waitFor();
      assert.equal(fs.readFileSync(path.join(cwd, "confined.txt"), "utf8"), "allowed");
      assert.ok(!fs.existsSync(path.join(cwd, "leaked")));
      await page.reload();
      await find("#crumb").filter({ hasText: "隔离" }).waitFor();
      const terminal = await page.evaluate(async id => {
        const response = await fetch("/api/sessions/" + id + "/terminal/start", {
          method: "POST", headers: window.jeevesAuthHeaders(), body: "{}",
        });
        return { status: response.status, message: await response.text() };
      }, made.id);
      assert.equal(terminal.status, 400);
      assert.match(terminal.message, /disabled for isolated/);
      console.log("PASS isolated UI selection, shell access, reload and terminal refusal");
    }
    const baseline = requests.length;
    await find("#new").click();
    await send("关闭自动建议时只应发送这条消息");
    await find("#log").getByText("已完成本轮操作。", {exact: true}).first().waitFor();
    await idle();
    assert.equal(requests.length, baseline + 1);
    const settings = find("dialog.settings");
    await find("#settings").click();
    assert.equal(await settings.locator("nav [data-tab=context]").count(), 0);
    await settings.locator("nav [data-tab=account]").click();
    const connection = settings.locator(".model-conn").first();
    await connection.waitFor();
    if (await connection.getAttribute("aria-expanded") !== "true") await connection.locator(".what").click();
    const advanced = settings.getByRole("button", { name: "高级设置", exact: true }).first();
    await advanced.waitFor();
    assert.equal(await settings.getByText("思考强度", { exact: true }).count(), 0);
    await advanced.click();
    await settings.getByRole("button", { name: "返回模型", exact: true }).waitFor();
    await settings.getByLabel(/^(Protocol|协议)$/).waitFor({ state: "attached" });
    for (const label of ["推理强度", "上下文窗口", "输出 Token 上限", "Override reasoning_effort",
      "Override context_window", "Override max_output_tokens"]) {
      assert.equal(await settings.getByLabel(label, { exact: true }).count(), 0);
    }
    await settings.locator("nav [data-tab=defaults]").click();
    const general = settings.locator(".pane[data-tab=defaults]");
    for (const label of ["命令与网络", "命令超时", "请求重试", "重连次数", "重连前的静默时长",
      "累计重试等待上限", "等待网络恢复", "Shell 环境策略"]) {
      assert.equal(await general.getByText(label, { exact: true }).count(), 0);
    }
    const toggle = settings.locator(".suggestion-setting .switch");
    await toggle.waitFor();
    assert.equal(await toggle.getAttribute("aria-checked"), "false");
    await toggle.click();
    await page.keyboard.press("Escape");
    assert.equal(await toggle.getAttribute("aria-checked"), "false");
    await toggle.click();
    await find("dialog[open]:not(.settings) .btn.ink").click();
    await settings.locator('.suggestion-setting [aria-checked="true"]').waitFor();
    await page.keyboard.press("Escape");
    assert.equal(requests.length, baseline + 1, "enabling must not submit past turns");
    await send("现在可以显示建议");
    await find("#next-question").waitFor();
    assert.equal(await find("#next-question-text").textContent(), "检查改动");
    assert.equal(requests.length, baseline + 3);
    await page.reload();
    await find("#next-question").waitFor();
    await input.press("Tab");
    assert.equal(await input.inputValue(), "检查改动");
    assert.equal(requests.length, baseline + 3, "a reload or accepted draft never submits another request");
    await find("#model").click();
    const panel = page.locator(".pop.models");
    const firstPanel = await panel.elementHandle();
    const differentModel = panel.locator('#model-list button[aria-selected="false"]').first();
    const picked = await differentModel.getAttribute("title");
    // A slow catalog refresh must not hold up effort selection or steal focus after dismissal.
    const catalog = Promise.withResolvers();
    let waiting = false;
    await page.route("**/api/sessions/*/models", async route => {
      waiting = true;
      await catalog.promise;
      await route.continue();
    }, { times: 1 });
    await differentModel.click();
    await panel.locator(`#model-list button[title="${picked}"][aria-selected="true"]:focus`).waitFor();
    const effort = page.getByRole("group", { name: /Reasoning effort|思考强度/ });
    const alternateEffort = effort.locator('button[aria-pressed="false"]').first();
    const level = await alternateEffort.getAttribute("value");
    const saved = page.waitForResponse(r => r.url().endsWith("/config") && r.request().method() === "POST");
    await alternateEffort.click();
    assert.ok((await saved).ok());
    await effort.locator(`button[aria-pressed="true"]:focus[value="${level}"]`).waitFor();
    assert.ok(await firstPanel.evaluate(p => p.isConnected));
    await input.click();
    await panel.waitFor({ state: "detached" });
    assert.ok(waiting);
    const refreshed = page.waitForResponse(r => r.url().endsWith("/models"));
    catalog.resolve();
    await refreshed;
    assert.equal(await panel.count(), 0);
    assert.ok(await input.evaluate(e => document.activeElement === e));
    assert.equal(await input.inputValue(), "检查改动");
    await find("#model").click();
    assert.equal(await effort.locator('button[aria-pressed="true"]').getAttribute("value"), level);
    assert.equal(await panel.locator('#model-list button.current').getAttribute("title"), picked);
    assert.equal(requests.length, baseline + 3, "changing conversation effort does not submit a model request");
    console.log("PASS clean settings, conversation-only effort, and cached draft suggestions");
    await page.keyboard.press("Escape");
    const workbenchApi = (url, method, body) => page.evaluate(async ({url, method, body}) => {
      const headers = { ...window.jeevesAuthHeaders(), "Content-Type": "application/json" };
      const response = await fetch(url, { method, headers, body: body && JSON.stringify(body) });
      return {status: response.status, data: await response.json()};
    }, {url, method, body});
    const waitForSavedReply = async (id, text) => {
      const deadline = Date.now() + 7000;
      while (Date.now() < deadline) {
        const session = await workbenchApi(`/api/sessions/${id}`, "GET");
        assert.equal(session.status, 200);
        const { state, history } = session.data;
        if (!state.busy && history.some(item => item.type === "user" && item.text === text)) {
          assert.equal(history.at(-1)?.type, "assistant", JSON.stringify(history));
          return history;
        }
        await delay(50);
      }
      assert.fail(`No saved reply for ${text}`);
    };
    const made = await workbenchApi("/api/sessions", "POST", { cwd, title: "Trash regression" });
    assert.equal(made.status, 201);
    const trashedId = made.data.id;
    const purge = "/api/workbench/purge";
    assert.equal((await workbenchApi(purge, "POST", { id: trashedId, confirm: trashedId })).status, 400);
    assert.equal((await workbenchApi("/api/sessions/" + trashedId, "DELETE")).status, 200);
    assert.equal((await workbenchApi(purge, "POST", { id: trashedId })).status, 400);
    await find("#settings").click();
    await settings.locator("nav [data-tab=trash]").click();
    const trash = settings.locator(".pane[data-tab=trash]");
    await trash.getByText("Trash regression", { exact: true }).waitFor();
    const remove = trash.getByRole("button", { name: "删除…", exact: true });
    await remove.click();
    await find("dialog.stacked[open]").waitFor();
    await page.keyboard.press("Escape");
    await trash.getByText("Trash regression", { exact: true }).waitFor();
    await remove.click();
    const purged = page.waitForResponse(r => r.url().endsWith(purge) && r.request().method() === "POST");
    await find("dialog.stacked[open]").getByRole("button", { name: "删除", exact: true }).click();
    assert.equal((await purged).status(), 200);
    await trash.getByText("废纸篓是空的。", { exact: true }).waitFor();
    assert.equal(fs.existsSync(path.join(home, "general/trash", trashedId)), false);
    assert.equal(fs.existsSync(status), true);
    console.log("PASS Trash confirmation, cancellation and permanent deletion");
    const currentId = new URL(page.url()).hash.slice(1);
    const progress = settings.locator(".progress-setting .switch");
    const progressScope = settings.locator(".progress-scope select");
    const sessionProgress = async id => {
      const result = await workbenchApi("/api/sessions/" + id, "GET");
      assert.equal(result.status, 200);
      return result.data.state.progress_updates;
    };
    const beforeProgress = requests.length;
    await settings.locator("nav [data-tab=defaults]").click();
    await progressScope.selectOption("defaults");
    assert.equal(await progress.getAttribute("aria-checked"), "true");
    await progress.click();
    await settings.locator('.progress-setting [aria-checked="false"]').waitFor();
    assert.equal(await sessionProgress(currentId), true);
    const quiet = await workbenchApi("/api/sessions", "POST", { cwd, title: "Quiet progress fixture" });
    assert.equal(quiet.status, 201);
    assert.equal(await sessionProgress(quiet.data.id), false);
    await progressScope.selectOption("current");
    await progress.click();
    await settings.locator('.progress-setting [aria-checked="false"]').waitFor();
    assert.equal(await sessionProgress(currentId), false);
    await progress.click();
    await settings.locator('.progress-setting [aria-checked="true"]').waitFor();
    assert.equal(await sessionProgress(currentId), true);
    const loud = await workbenchApi("/api/sessions", "POST", { cwd, title: "Progress enabled fixture" });
    assert.equal(loud.status, 201);
    assert.equal(await sessionProgress(loud.data.id), true);
    assert.equal(await sessionProgress(quiet.data.id), false);
    assert.equal(requests.length, beforeProgress, "saving progress preferences must not call the model");
    const progressRequest = async (text, instruction) => {
      const id = quiet.data.id;
      const requested = once(model, "request", { signal: AbortSignal.timeout(7000) });
      const sent = await workbenchApi(`/api/sessions/${id}/message`, "POST", { text });
      assert.equal(sent.status, 200);
      await requested;
      await waitForSavedReply(id, text);
      const body = requests.find(r => r.tools?.length && JSON.stringify(r.input).includes(text));
      assert.ok(body?.instructions.includes(instruction), `Missing instruction for ${text}`);
      assert.match(body.instructions, /^<communication>\n.*\n.*\n<\/communication>$/);
      return body;
    };
    const before = await progressRequest("回归验证静默提示", "Skip unsolicited progress updates");
    const changed = await workbenchApi(`/api/sessions/${quiet.data.id}/config`, "POST", {
      key: "progress_updates", value: true,
    });
    assert.equal(changed.status, 200);
    assert.equal(requests.length, beforeProgress + 1, "updating an active conversation must not call the model");
    const after = await progressRequest("回归验证进度提示", "Give a one-sentence progress update");
    assert.equal(requests.length, beforeProgress + 2);
    assert.equal(before.input[0].role, "developer");
    assert.match(before.input[0].content[0].text, /^<identity>/);
    assert.ok(!before.input[0].content[0].text.includes("<communication>"));
    assert.deepEqual(after.input.slice(0, before.input.length), before.input);
    assert.deepEqual(after.tools, before.tools);
    assert.ok(before.prompt_cache_key);
    assert.equal(after.prompt_cache_key, before.prompt_cache_key);
    console.log("PASS switching progress changes only turn instructions and preserves the cached input prefix");
    const overlapCwd = path.join(dir, "concurrent");
    fs.mkdirSync(overlapCwd);
    const overlap = await workbenchApi("/api/sessions", "POST", { cwd: overlapCwd, title: "Concurrent submissions" });
    assert.equal(overlap.status, 201);
    const overlapUrl = `/api/sessions/${overlap.data.id}`;
    const beforeOverlap = requests.length;
    const submissions = ["First image", "Second image"];
    let acceptedText;
    holdReply = new Promise(resolve => { release = resolve; });
    try {
      const responses = await Promise.all(submissions.map(text =>
        workbenchApi(`${overlapUrl}/message`, "POST", { text, images: [`data:image/png;base64,${pixel}`] })));
      assert.deepEqual(responses.map(response => response.status).sort(), [200, 409]);
      const started = responses.findIndex(response => response.status === 200);
      assert.equal(responses[started].data.result, "started");
      acceptedText = submissions[started];
      const running = await workbenchApi(overlapUrl, "GET");
      assert.equal(running.status, 200);
      assert.equal(running.data.state.busy, true, JSON.stringify(running.data.history));
      assert.equal((await workbenchApi("/api/shutdown", "POST", {})).status, 409);
    } finally {
      release();
      holdReply = null;
    }
    const savedHistory = await waitForSavedReply(overlap.data.id, acceptedText);
    assert.deepEqual(savedHistory.filter(item => item.type === "user").map(item => item.text), [acceptedText]);
    assert.equal(requests.length, beforeOverlap + 1);
    console.log("PASS concurrent image submissions reserve one turn and make one model request");
    await page.keyboard.press("Escape");
    const networkCwd = path.join(dir, "network");
    fs.mkdirSync(networkCwd);
    const networkSession = await workbenchApi("/api/sessions", "POST", { cwd: networkCwd, title: "Network failures fixture" });
    assert.equal(networkSession.status, 201);
    assert.equal(await page.evaluate(id => openSession(id), networkSession.data.id), true);
    dropReply = true;
    try {
      await send("核对回复流断开时的提示");
      await find("#log .receipt.err").filter({ hasText: /模型回复中断：.*请检查网络后重试/ }).waitFor();
      await idle();
    } finally {
      dropReply = false;
    }
    const closed = once(model, "close");
    model.close();
    model.closeAllConnections();
    await closed;
    await send("核对模型拒绝连接时的提示");
    const refused = find("#log .receipt.err").filter({ hasText: "模型连接失败：模型服务拒绝连接" });
    await refused.waitFor();
    await idle();
    await page.reload();
    await refused.waitFor();
    console.log("PASS interrupted model stream and connection refusal show actionable details, including after reload");
  } catch (error) {
    await shot("failure");
    console.error("Page errors", errors, "Requests", requests.length, (await find("body").innerText()).slice(-520));
    throw error;
  } finally {
    await context.close();
    if (service.exitCode === null && service.signalCode === null) {
      const exited = once(service, "exit");
      service.kill();
      await exited;
    }
    fs.rmSync(dir, { recursive: true, force: true });
  }
  assert.deepEqual(errors, []);
}
(async () => {
  const browser = await chromium.launch();
  try {
    model.listen(0, "127.0.0.1");
    await once(model, "listening");
    await check(browser, false);
    console.log("PASS first connection, draft and narrow screen");
    await check(browser, true);
  } finally {
    if (model.listening) model.close();
    model.closeAllConnections();
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
