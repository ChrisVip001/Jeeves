import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { chromium } from "../node_modules/playwright/index.mjs";
import { PROTOCOL_VERSION } from "../core/protocol/schema/typescript/v2/version.mts";

const [workspace, known, corrupt] = process.argv.slice(2);
const [name, value] = readFileSync(0, "utf8").split("=");
const browser = await chromium.launch({ channel: "chrome" });
try {
  const context = await browser.newContext({ serviceWorkers: "block" });
  await context.addCookies([{ name, value, url: new URL(workspace).origin }]);
  const post = (path, data) => context.request.post(workspace + path, { data });
  const capabilities = "api/session/capabilities";
  const declaration = { platform: "web", transport: "http-sse", clientVersion: "unrelated-release", features: ["tasks", "future-feature"] };
  for (const extra of [{}, { protocolVersion: PROTOCOL_VERSION }]) {
    const response = await post(capabilities, { ...declaration, ...extra });
    assert.equal(response.status(), 200);
    assert.deepEqual(await response.json(), {
      protocolVersion: PROTOCOL_VERSION, accepted: ["tasks"], unsupported: ["future-feature"],
    });
  }
  const other = PROTOCOL_VERSION + 1;
  const mismatch = await post(capabilities, { ...declaration, protocolVersion: other });
  assert.equal(mismatch.status(), 400);
  const error = await mismatch.json();
  assert.equal(error.code, -32602);
  assert.deepEqual(error.data, { clientProtocolVersion: other, serverProtocolVersion: PROTOCOL_VERSION });

  const runs = await post("api/task", { action: "runs", taskId: known });
  assert.equal(runs.status(), 200);
  assert.deepEqual((await runs.json()).runs.map(r => r.status).sort(),
    ["cancelled", "completed", "failed", "running", "suspended", "waiting"]);
  const broken = await post("api/task", { action: "runs", taskId: corrupt });
  assert.equal(broken.ok(), false);
  assert.equal((await broken.json()).code, -32603);

  const page = await context.newPage();
  const requests = [];
  page.on("request", req => {
    if (req.url().includes("/api/")) requests.push(new URL(req.url()).pathname);
  });
  await page.route("**/api/session/capabilities", route => route.fulfill({
    json: { protocolVersion: other, accepted: [], unsupported: [] },
  }));
  await page.goto(workspace);
  await page.locator("#status button").waitFor();
  assert.ok(await page.locator("#send").isDisabled());
  assert.equal(await page.locator("#composer .workspace-picker button").count(), 0);
  assert.ok(requests.every(p => p.endsWith("/workspace") || p.endsWith("/session/capabilities")), requests);
  const draft = "Keep this draft across protocol repair";
  await page.locator("#input").fill(draft);
  await page.unroute("**/api/session/capabilities");
  const handshake = page.waitForResponse(r => r.url().endsWith(capabilities));
  await page.locator("#status button").click();
  assert.equal((await handshake).request().postDataJSON().protocolVersion, PROTOCOL_VERSION);
  await page.locator("#composer .workspace-picker button").first().waitFor();
  await page.waitForFunction(() => !document.querySelector("#send").disabled);
  assert.equal(await page.locator("#input").inputValue(), draft);
  assert.ok(!requests.some(p => p.endsWith("/interaction")));
  await page.locator('[data-notice-id="9007199254740994"] button').click();
  await page.locator("#work-history-toggle").click();
  const lines = page.locator(".task-transcript ol li > div");
  await lines.nth(1).waitFor();
  assert.deepEqual(await lines.allTextContents(), ["Boundary request", "Boundary reply"]);
  console.log("PASS adjacent 64-bit message IDs through main-chat receipt and ordered task transcript");
  console.log("PASS workbench through Go gateway: discovery, version refusal, six run states, corrupt history, blocked boot and preserved unsent draft");
} finally {
  await browser.close();
}
