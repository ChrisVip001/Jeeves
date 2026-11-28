import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { chromium } from "../node_modules/playwright/index.mjs";

let stdin = "";
for await (const chunk of process.stdin) stdin += chunk;
const { workspace, cookie, channel, action, source, goal, task, approval, filename, document } = JSON.parse(stdin);
const [name, value] = cookie.split("=");
const browser = await chromium.launch({ channel });
try {
  const context = await browser.newContext({ serviceWorkers: "block" });
  await context.addCookies([{ name, value, url: new URL(workspace).origin }]);
  await context.addInitScript(() => {
    localStorage.setItem("jeeves.setup.dismissed", "1");
    localStorage.setItem("jeeves.lang", "zh");
  });
  const page = await context.newPage();
  await page.goto(workspace);
  if (action === "assign") {
    await page.locator("#composer .workspace-picker button").first().waitFor();
    if (source !== undefined) await page.locator("#file").setInputFiles({ name: "stock.txt", mimeType: "text/plain", buffer: Buffer.from(source) });
    await page.locator("#input").fill(goal);
    const submitted = page.waitForResponse(r => r.url() === workspace + "api/interaction" && r.request().method() === "POST", {timeout: 150000});
    await page.locator("#send").click();
    const response = await submitted;
    assert.equal(response.status(), 200);
    const events = (await response.body()).toString().split("\n").filter(l => l.startsWith("data: ")).map(l => JSON.parse(l.slice(6)));
    assert.ok(events.some(e => e.type === "turnCompleted"));
    console.log(JSON.stringify(response.request().postDataJSON()));
  } else {
    await page.getByRole("navigation", { name: "主导航" }).getByRole("button", { name: "工作" }).click();
    await page.locator(`[data-cowork-task="${task}"]`).click();
    const work = page.locator("#cowork-view");
    if (action === "approve") {
      const card = work.locator(".today-card.confirm");
      await card.locator("pre").waitFor();
      assert.equal(await card.locator("pre").textContent(), approval.argsPreview);
      const reviewed = page.waitForResponse(r => r.url() === workspace + "api/approval" && r.request().method() === "POST");
      await card.getByRole("button", { name: "允许一次", exact: true }).click();
      const response = await reviewed;
      const sent = response.request().postDataJSON();
      for (const key of ["turnId", "requestId", "version"]) assert.equal(sent[key], approval[key]);
      console.log(JSON.stringify(await response.json()));
    } else {
      assert.equal(action, "read");
      await work.locator(".work-file").filter({hasText:filename}).first().click();
      const file = work.getByRole("complementary", {name: new RegExp(filename)});
      await file.locator(".review-document").waitFor();
      assert.match(await file.locator(".review-document").textContent(), /松塔/);
      const download = page.waitForEvent("download");
      await file.getByRole("button", {name: /下载原文件|保存文本副本/}).click();
      const result = await download;
      assert.equal(result.suggestedFilename(), filename);
      assert.deepEqual(await readFile(await result.path()), Buffer.from(document));
      console.log("true");
    }
  }
} finally {
  await browser.close();
}
