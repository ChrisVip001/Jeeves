// Real General and Chromium, disposable profiles, loopback-only identity providers.
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { generateKeyPairSync, sign } = require("node:crypto");
const { once } = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const readline = require("node:readline");
const { chromium } = require(process.env.JEEVES_TEST_PLAYWRIGHT || "playwright");

const binary = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug", "jeeves");
let step = "start", base, attempts = 0, denied = false, approved = false;
const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwk = { ...publicKey.export({ format: "jwk" }), kid: "fixture", alg: "RS256", use: "sig" };
const customCalls = [];
let planRequests = 0, brokenCatalog = false;
const planLevels = ["low", "medium", "high", "xhigh", "max", "ultra", "persistent"];
let nonce, oauthError = "", jwksRequests = 0, chatgptRefreshes = 0, rejectRefresh = false;
function issueIdToken() {
  const encode = data => Buffer.from(JSON.stringify(data)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const header = encode({ alg: jwk.alg, kid: jwk.kid, typ: "JWT" });
  const payload = encode({ iss: base, aud: "fixture-client", sub: "fixture-subject", iat: now, exp: now + 3600,
    nonce: oauthError === "nonce" ? "different-nonce" : nonce });
  const body = header + "." + payload;
  return body + "." + sign("sha256", Buffer.from(body), privateKey).toString("base64url");
}
const provider = http.createServer(async (req, res) => {
  const { pathname, searchParams } = new URL(req.url, base);
  let body = "";
  for await (const chunk of req) body += chunk;
  const form = new URLSearchParams(body);
  const json = data => {
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(JSON.stringify(data));
  };
  if (req.method === "GET" && pathname === "/custom/models") {
    return json({ data: [
      { id: "fixture/nebula", reasoning_efforts: ["swift", "deliberate"], default_reasoning_effort: "swift" },
      { id: "fixture/auto", reasoning_efforts: [] }, { id: "fixture/plain" }
    ] });
  }
  if (req.method === "POST" && pathname === "/custom/chat/completions") {
    const call = JSON.parse(body);
    customCalls.push([call.model, call.reasoning_effort, call.thinking]);
    res.writeHead(200, { "Content-Type": "text/event-stream" });
    return res.end("data: " + JSON.stringify({ choices: [{ delta: { content: "ok" }, finish_reason: "stop" }] })
      + "\n\ndata: [DONE]\n\n");
  }
  if (req.method === "POST" && pathname === "/custom/responses") {
    const call = JSON.parse(body);
    customCalls.push([call.model, call.reasoning?.effort]);
    const output = [{ type: "message", role: "assistant", content: [{ type: "output_text", text: "ok" }] }];
    res.writeHead(200, { "Content-Type": "text/event-stream" });
    return res.end("data: " + JSON.stringify({ type: "response.completed",
      response: { status: "completed", output, usage: { input_tokens: 1, output_tokens: 1 } } }) + "\n\n");
  }
  if (req.method === "GET" && pathname === "/v1/models") {
    planRequests++;
    const expected = chatgptRefreshes === 1 ? "secret-refreshed" : "secret-chatgpt";
    if (brokenCatalog || req.headers.authorization !== "Bearer " + expected) {
      res.writeHead(400);
      return res.end("secret-never-show");
    }
    return json({ models: [
      { slug: "gpt-fixture", display_name: "Fixture Astra", visibility: "list",
        supported_reasoning_levels: planLevels.map(effort => ({ effort })), default_reasoning_level: "medium",
        base_instructions: "secret-never-persist" },
      { slug: "gpt-6.2-sol", display_name: "Fixture Sol", visibility: "list",
        supported_reasoning_levels: ["low", "medium"], default_reasoning_level: "low" },
      { slug: "hidden-model", visibility: "hide" }
    ] });
  }
  if (req.method === "GET" && pathname === "/.well-known/jwks.json") {
    jwksRequests++;
    return json({ keys: [jwk] });
  }
  if (pathname === "/api/accounts/authorize" && searchParams.get("state") && searchParams.get("nonce")
      && searchParams.get("code_challenge_method") === "S256") {
    nonce = searchParams.get("nonce");
    const callback = new URL(searchParams.get("redirect_uri"));
    if (callback.hostname !== "127.0.0.1" || callback.pathname !== "/auth/callback") return res.end();
    callback.searchParams.set("state", searchParams.get("state"));
    callback.searchParams.set("code", "fixture-code");
    callback.searchParams.set("client_id", "fixture-client");
    res.writeHead(302, { Location: callback.href });
    return res.end();
  }
  if (pathname === "/api/accounts/oauth/token" && form.get("code") === "fixture-code" && form.get("code_verifier")) {
    const scope = "openid resource.invoke" + (oauthError === "scope" ? "" : " chatgpt.tokens.use.direct");
    return json({ id_token: issueIdToken(), scope, access_token: "secret-chatgpt", refresh_token: "secret-refresh",
      expires_in: 3600 });
  }
  if (pathname === "/api/accounts/oauth/token" && form.get("grant_type") === "refresh_token") {
    chatgptRefreshes++;
    if (rejectRefresh) {
      res.writeHead(400, { "Content-Type": "application/json" });
      return res.end(JSON.stringify({ error: "invalid_grant" }));
    }
    assert.equal(form.get("refresh_token"), "secret-refresh");
    return json({ access_token: "secret-refreshed", refresh_token: "secret-rotated", expires_in: 3600 });
  }
  if (pathname === "/login/device/code") {
    attempts++;
    return json({ device_code: "secret-device-" + attempts, user_code: "TEST-000" + attempts,
      verification_uri: base + "/login/device", interval: 1, expires_in: 30 });
  }
  if (pathname === "/login/device") {
    if (req.method === "POST") {
      denied = form.get("code") === "TEST-0002" && form.get("decision") === "deny";
      approved = form.get("code") === "TEST-0003" && form.get("decision") === "approve";
      return res.end("Received");
    }
    res.writeHead(200, { "Content-Type": "text/html" });
    return res.end('<form method="post"><input name="code"><button name="decision" value="approve">Approve</button>'
      + '<button name="decision" value="deny">Deny</button></form>');
  }
  if (pathname === "/login/oauth/access_token") {
    const device = form.get("device_code");
    if (denied && device === "secret-device-2") return json({ error: "access_denied" });
    if (approved && device === "secret-device-3") return json({ access_token: "secret-github" });
    if (device === "secret-device-3") provider.emit("pending");
    return json({ error: "authorization_pending" });
  }
  if (pathname === "/copilot_internal/v2/token" && req.headers.authorization === "token secret-github")
    return json({ token: "secret-copilot", expires_at: Math.floor(Date.now() / 1000) + 3600 });
  if (pathname === "/oauth2/token" && form.get("refresh_token") === "secret-adc")
    return json({ access_token: "secret-vertex", expires_in: 3600 });
  res.writeHead(404);
  res.end();
});

const accountFor = (auth, id) => fs.existsSync(auth) && JSON.parse(fs.readFileSync(auth, "utf8")).accounts?.[id];

async function rejectChatGpt(page, signIn, status, link, auth) {
  for (const [fault, message] of [["scope", /ChatGPT plan access/], ["nonce", /ID token/]]) {
    step = "chatgpt reject " + fault;
    oauthError = fault;
    await signIn.click();
    const [popup] = await Promise.all([page.context().waitForEvent("page"), link.click()]);
    await popup.getByText(/Sign-in failed/).waitFor();
    await page.locator(".signin-status[role=alert]").waitFor();
    assert.match(await status.innerText(), message);
    assert.equal(await link.count(), 0);
    assert.ok(!accountFor(auth, "chatgpt"));
    await popup.close();
  }
  oauthError = "";
}

async function cancelAndDeny(page, signIn, status, link, auth) {
  step = "copilot pending and private";
  const start = page.waitForResponse(r => r.request().method() === "POST" && new URL(r.url()).pathname === "/api/login");
  await signIn.click();
  const attempt = (await (await start).json()).signin;
  const path = "/api/login?id=" + encodeURIComponent(attempt.id);
  await link.waitFor();
  assert.equal(await status.locator("code").innerText(), "TEST-0001");
  assert.ok(await page.evaluate(async path => {
    const anonymous = await fetch(path);
    const shared = await fetch("/api/settings", { headers: window.jeevesAuthHeaders() });
    return anonymous.status === 403 && shared.ok && !/TEST-000|secret-|login\/device/.test(
      (await anonymous.text()) + (await shared.text()));
  }, path));
  step = "copilot cancel";
  const cancelled = page.waitForResponse(r => new URL(r.url()).pathname === "/api/login/cancel");
  await status.getByRole("button", { name: "Cancel" }).click();
  assert.ok((await (await cancelled).json()).ok);
  await status.waitFor({ state: "hidden" });
  assert.ok(await page.evaluate(async path => {
    const stale = await fetch(path, { headers: window.jeevesAuthHeaders() });
    return stale.status === 404 && !(await stale.text()).includes("TEST-000");
  }, path));
  assert.ok(!fs.existsSync(auth));
  step = "copilot deny";
  await signIn.click();
  const [popup] = await Promise.all([page.context().waitForEvent("page"), link.click()]);
  const code = await status.locator("code").innerText();
  assert.equal(code, "TEST-0002");
  await popup.locator("input").fill(code);
  await popup.getByRole("button", { name: "Deny" }).click();
  await page.locator(".signin-status[role=alert]").waitFor();
  assert.match(await status.innerText(), /declined/);
  assert.equal(await status.locator("code,a").count(), 0);
  assert.ok(!fs.existsSync(auth));
}

async function check(browser, id, button) {
  step = id + " setup";
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "general-auth-")));
  const home = path.join(dir, "local"), adc = path.join(dir, "adc.json");
  const auth = path.join(home, "general/auth.json");
  // The local quota reader must never start a real Codex account or plugin sync.
  fs.writeFileSync(path.join(dir, "codex"), "#!/bin/sh\nexit 1\n", { mode: 0o700 });
  const context = await browser.newContext({ locale: "en-US", reducedMotion: "reduce" });
  const proxy = "http://127.0.0.1:1";
  const service = spawn(binary, ["web", "--port", "0", "--json", "--no-open"], { cwd: dir,
    env: { HOME: dir, JEEVES_HOME: home, PATH: [dir, "/usr/bin", "/bin"].join(path.delimiter), TMPDIR: dir, JEEVES_NO_BROWSER: "1",
      HTTP_PROXY: proxy, HTTPS_PROXY: proxy, NO_PROXY: "127.0.0.1,localhost",
      JEEVES_AUTH_BASE: base, JEEVES_OPENAI_RESOURCE: base + "/v1", JEEVES_GITHUB_BASE: base, JEEVES_GITHUB_API_BASE: base,
      JEEVES_COPILOT_BASE: base, JEEVES_COPILOT_POLL_MS: "50",
      GOOGLE_APPLICATION_CREDENTIALS: adc, JEEVES_GOOGLE_TOKEN_URL: base + "/oauth2/token" },
    stdio: ["ignore", "pipe", "ignore"] });
  try {
    const lines = readline.createInterface({ input: service.stdout });
    const [line] = await once(lines, "line", { signal: AbortSignal.timeout(10000) });
    context.setDefaultTimeout(8000);
    await context.route("**/*", route => new URL(route.request().url()).hostname === "127.0.0.1"
      ? route.continue() : route.abort());
    const page = await context.newPage();
    const signInResponses = [];
    page.on("response", response => {
      if (new URL(response.url()).pathname.startsWith("/api/login"))
        signInResponses.push(response.text().then(body => !body.includes("secret-"), () => false));
    });
    await page.addInitScript(() => sessionStorage.setItem("jeeves.splashed", "1"));
    await page.goto(JSON.parse(line).url);
    await page.locator('.setup-tile[data-service="more"]').click();
    await page.locator(`.service-tile[data-service="${id}"]`).click();
    const signIn = page.getByRole("button", { name: button, exact: true });
    const status = page.locator(".signin-status");
    const link = status.getByRole("link", { name: "Open sign-in page" });
    step = id + " start";
    if (id === "vertex") {
      await page.getByLabel("Google Cloud project").fill("fixture-project");
      await signIn.click();
      await page.locator(".signin-status[role=alert]").waitFor();
      assert.ok(!fs.existsSync(auth));
      fs.writeFileSync(adc, JSON.stringify({ type: "authorized_user", client_id: "fixture-client",
        client_secret: "secret-client", refresh_token: "secret-adc", token_uri: base + "/oauth2/token" }));
    }
    if (id === "chatgpt") await rejectChatGpt(page, signIn, status, link, auth);
    if (id === "copilot") await cancelAndDeny(page, signIn, status, link, auth);
    step = id + " authorize";
    await signIn.click();
    if (id !== "vertex") {
      await link.waitFor();
      assert.ok(!accountFor(auth, id));
      const [popup] = await Promise.all([context.waitForEvent("page"), link.click()]);
      if (id === "chatgpt") {
        await popup.getByText(/Signed in to Jeeves/).waitFor();
      } else {
        await once(provider, "pending", { signal: AbortSignal.timeout(5000) });
        const code = await status.locator("code").innerText();
        assert.equal(code, "TEST-0003");
        await popup.locator("input").fill(code);
        await popup.getByRole("button", { name: "Approve" }).click();
      }
    }
    step = id + " save";
    await page.locator(".models-hero .status.ok").waitFor();
    assert.ok(signInResponses.length && (await Promise.all(signInResponses)).every(Boolean));
    for (const file of [auth, path.join(home, "general/web-server.json")])
      assert.equal(fs.statSync(file).mode & 0o077, 0);
    const account = accountFor(auth, id);
    assert.equal(account.access_token, "secret-" + id);
    if (id === "chatgpt") assert.ok(jwksRequests > 0);
    if (id === "vertex") assert.equal(account.project, "fixture-project");
    step = id + " reload";
    await page.reload();
    await page.locator(".welcome-scope").waitFor();
    assert.equal(await page.locator(".setup-tile").count(), 0);
    const data = await page.evaluate(async () => (await fetch("/api/workbench/connections",
      { headers: window.jeevesAuthHeaders() })).json());
    const current = data.items.find(item => item.id === data.active);
    assert.ok(current.credential.ready);
    assert.equal(current.config.auth, id === "vertex" ? "google" : id);
    assert.ok(!JSON.stringify(data).includes("secret-"));
    if (id === "chatgpt") {
      const browserApi = (path, body) => page.evaluate(async ({ path, body }) => {
        const headers = { ...window.jeevesAuthHeaders(), "Content-Type": "application/json" };
        const res = await fetch(path, body ? { method: "POST", headers, body: JSON.stringify(body) } : { headers });
        if (!res.ok) throw new Error("Fixture request failed: " + res.status);
        return res.json();
      }, { path, body });
      const readConnections = () => browserApi("/api/workbench/connections");
      const expire = () => {
        const record = JSON.parse(fs.readFileSync(auth, "utf8"));
        record.accounts.chatgpt.expires_at = 0;
        fs.writeFileSync(auth, JSON.stringify(record));
      };
      step = "ChatGPT plan picker";
      const plan = await browserApi("/api/models?sync=1");
      assert.equal(plan.catalog, "chatgpt");
      assert.deepEqual(plan.models, ["gpt-fixture", "gpt-6.2-sol"]);
      assert.deepEqual(plan.efforts["gpt-fixture"], planLevels);
      assert.ok(!JSON.stringify(plan).includes("secret-"));
      const cache = fs.readdirSync(path.join(home, "general")).find(f => /^chatgpt-models-.*\.json$/.test(f));
      assert.ok(cache && !fs.readFileSync(path.join(home, "general", cache), "utf8").includes("secret-"));
      await page.locator("#model").click();
      const picker = page.locator(".pop.models");
      const initialPicker = await picker.elementHandle();
      const modelRow = name => page.locator(`#model-list button[title="${name}"]`);
      const order = () => page.locator("#model-list button").evaluateAll(rows => rows.map(row => row.title));
      const initialOrder = await order();
      await modelRow("gpt-fixture").click();
      await picker.locator("button.current:focus[aria-selected=true][title='gpt-fixture']").waitFor();
      assert.deepEqual(await order(), initialOrder);
      const efforts = page.getByRole("group", { name: "Reasoning effort" });
      const options = efforts.getByRole("button");
      assert.equal(await options.count(), planLevels.length);
      const layout = await options.evaluateAll(buttons => buttons.map(b => {
        const rect = b.getBoundingClientRect();
        return { x: rect.x, width: rect.width, top: rect.y, fits: b.scrollWidth <= b.clientWidth };
      }));
      assert.ok(layout.every(o => o.fits && o.x >= 0 && Math.abs(o.width - layout[0].width) < 1));
      const rows = Object.values(layout.reduce((all, option) => {
        all[option.top] = (all[option.top] || 0) + 1;
        return all;
      }, {}));
      assert.ok(Math.max(...rows) - Math.min(...rows) <= 1);
      const desktop = page.viewportSize();
      await page.setViewportSize({width: 390, height: 750});
      await efforts.getByRole("button", { name: "Persistent" }).click();
      await page.locator("#model").getByText("Persistent").waitFor();
      await efforts.locator('button[aria-pressed="true"]:focus').filter({ hasText: "Persistent" }).waitFor();
      await modelRow("gpt-6.2-sol").click();
      await page.locator("#model").getByText("Low").waitFor();
      assert.equal(await options.count(), 2);
      await page.keyboard.press("ArrowUp");
      await page.keyboard.press("Enter");
      await picker.locator("button.current:focus[title='gpt-fixture']").waitFor();
      assert.equal(await options.count(), planLevels.length);
      assert.ok(await initialPicker.evaluate(p => p.isConnected), "the same picker stays open across choices");
      await page.locator("#input").click();
      await picker.waitFor({ state: "detached" });
      await page.setViewportSize(desktop);
      await page.locator("#model").click();
      await picker.getByRole("combobox").fill("gpt-6.2-sol");
      await page.keyboard.press("Enter");
      await picker.locator("button.current:focus[title='gpt-6.2-sol']").waitFor();
      await page.keyboard.press("Escape");
      await picker.waitFor({ state: "detached" });
      assert.ok(await page.locator("#model").evaluate(chip => chip === document.activeElement));
      console.log("PASS model and effort selection in one panel, focus, filtering, click outside and Escape");
      step = "switch connection inside model picker";
      const alternate = await browserApi("/api/workbench/connection", {
        operation: "save", name: "Fixture local", config: {
          provider: "openai-chat", model: "test-local", auth: "none", api_base: base + "/custom"
        }
      });
      await page.locator("#model").click();
      await picker.locator('#model-groups button[title="test-local"]').click();
      await picker.locator('#model-list button.current:focus[title="test-local"]').waitFor();
      assert.equal(await options.count(), 3);
      await picker.locator('#model-groups button[title="gpt-fixture"]').click();
      await picker.locator('#model-list button.current:focus[title="gpt-fixture"]').waitFor();
      assert.equal(await options.count(), planLevels.length);
      await efforts.getByRole("button", { name: "Ultra" }).click();
      await efforts.locator('button[aria-pressed="true"]').filter({ hasText: "Ultra" }).waitFor();
      await page.locator("#input").click();
      assert.equal((await readConnections()).active, current.id);
      await browserApi("/api/workbench/connection", { operation: "remove", id: alternate.id });
      console.log("PASS switch between saved connections and adjust effort without reopening");
      step = "ChatGPT settings catalog and manual refresh";
      assert.deepEqual((await readConnections()).items.find(item => item.id === current.id).models, plan.models);
      await page.locator("#settings").click();
      await page.locator("nav [data-tab=account]").click();
      const connection = page.locator(".model-conn").filter({ hasText: "ChatGPT" }).first();
      if (await connection.getAttribute("aria-expanded") !== "true") await connection.click();
      await page.locator(".plan-model-row").filter({ hasText: "Persistent" }).waitFor();
      assert.equal(await page.locator(".plan-model-row").count(), 2);
      const previousRequests = planRequests;
      await page.locator(".connection-check").getByRole("button", { name: "Refresh" }).click();
      await page.locator(".connection-check-status").getByText(/2 models from this account/).waitFor();
      assert.equal(planRequests, previousRequests + 1);
      await page.keyboard.press("Escape");
      const existing = await browserApi("/api/sessions", { title: "Existing conversation", no_project: true });
      const session = "/api/sessions/" + existing.id;
      const before = (await browserApi(session)).state;
      assert.equal(before.title, "Existing conversation");

      step = "ChatGPT session effort and cached fallback";
      const change = (key, value) => browserApi(session + "/config", { key, value });
      const switched = await change("model", "gpt-fixture");
      assert.deepEqual(switched.state.efforts, planLevels);
      assert.equal((await change("reasoning_effort", "persistent")).state.reasoning_effort, "persistent");
      assert.equal((await change("model", before.model)).state.reasoning_effort, "low");
      await assert.rejects(change("reasoning_effort", "persistent"));
      const forceSync = () => browserApi("/api/workbench/connection-models", { id: current.id, force: true });
      const count = planRequests;
      brokenCatalog = true;
      const fallback = await forceSync();
      assert.equal(planRequests, count + 1);
      assert.deepEqual(fallback.models, plan.models);
      assert.match(fallback.warning, /HTTP 400/);
      assert.ok(!JSON.stringify(fallback).includes("secret-"));
      brokenCatalog = false;
      step = "chatgpt automatic refresh";
      expire();
      const [once, twice, renewed] = await Promise.all([readConnections(), readConnections(), forceSync()]);
      assert.equal(renewed.warning, null);
      assert.deepEqual(renewed.metadata["gpt-fixture"].reasoning_efforts, planLevels);
      console.log("PASS plan discovery, picker, reasoning levels, cached fallback and renewal before lookup");
      for (const result of [once, twice]) {
        assert.ok(result.items.find(item => item.id === current.id).credential.ready);
      }
      assert.equal(chatgptRefreshes, 1);
      assert.equal(accountFor(auth, id).refresh_token, "secret-rotated");

      step = "chatgpt expired and reauthorized in place";
      rejectRefresh = true;
      expire();
      const failed = await readConnections();
      const credential = failed.items.find(item => item.id === current.id).credential;
      assert.equal(credential.ready, false);
      assert.equal(credential.needs_reauthorization, true);
      assert.ok(!JSON.stringify(failed).includes("secret-"));
      step = "chatgpt open original connection";
      await page.reload();
      await page.locator("#settings").click();
      await page.locator("nav [data-tab=account]").click();
      await page.locator(".models-hero").getByText(/Reauthorization required/).waitFor();
      step = "chatgpt open reauthorization";
      await page.locator("dialog.settings").getByRole("button", { name: "Reauthorize ChatGPT", exact: true }).click();
      step = "chatgpt complete reauthorization";
      const [popup] = await Promise.all([context.waitForEvent("page"), link.click()]);
      await popup.getByText(/Signed in to Jeeves/).waitFor();
      step = "chatgpt restored readiness";
      await page.locator(".models-hero .status.ok").waitFor();
      assert.equal(chatgptRefreshes, 2);
      const restored = await readConnections();
      assert.equal(restored.active, current.id);
      assert.equal(restored.items.length, data.items.length);
      assert.ok(restored.items.find(item => item.id === current.id).credential.ready);
      const after = (await browserApi(session)).state;
      assert.equal(after.id, before.id);
      assert.equal(after.title, before.title);
      assert.equal(after.models_scope, before.models_scope);
      rejectRefresh = false;
      console.log("PASS refresh once, show reauthorization, and keep existing ChatGPT conversation");
    }
    step = id + " local logout";
    const readyAfterLogout = await page.evaluate(async service => {
      const headers = { ...window.jeevesAuthHeaders(), "Content-Type": "application/json" };
      const logout = await fetch("/api/logout", { method: "POST", headers, body: JSON.stringify({ service }) });
      if (!(await logout.json()).ok) return null;
      const next = await (await fetch("/api/workbench/connections", { headers })).json();
      return next.items.find(item => item.id === next.active)?.credential.ready;
    }, current.config.auth);
    assert.equal(readyAfterLogout, false);
    assert.ok(!accountFor(auth, id));
    assert.ok(!fs.existsSync(path.join(dir, ".codex")));
  } finally {
    const previousStep = step;
    step = id + " cleanup";
    await context.close();
    if (service.exitCode === null && service.signalCode === null) {
      const exited = once(service, "exit");
      service.kill();
      await exited;
    }
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
    step = previousStep;
  }
  console.log("PASS General browser sign-in and reload", id);
}

async function checkCustomCatalog() {
  step = "custom model capabilities";
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "jeeves-catalog-"));
  const home = path.join(dir, "home"), cwd = path.join(dir, "work");
  fs.mkdirSync(cwd);
  fs.mkdirSync(path.join(home, "general"), { recursive: true });
  const writeConfig = (api_base, provider = "openai-responses") => fs.writeFileSync(path.join(home, "general", "config.json"),
    JSON.stringify({ provider, model: "fixture/nebula", auth: "none", api_base }));
  const exec = require("node:util").promisify(require("node:child_process").execFile);
  const run = (...args) => exec(binary, args, { cwd, timeout: 15000,
    env: { JEEVES_HOME: home, HOME: dir, PATH: "/usr/bin:/bin", TMPDIR: dir, JEEVES_NO_BROWSER: "1" } });
  try {
    writeConfig(base + "/custom");
    assert.match((await run("models", "--sync")).stdout, /fixture\/nebula +swift deliberate/);
    await run("--effort", "deliberate", "-p", "Test");
    writeConfig(base + "/other");
    assert.doesNotMatch((await run("models")).stdout, /deliberate|fixture\/auto/);
    await run("-c", "--effort", "swift", "-p", "Continue");
    writeConfig(base + "/custom");
    await run("--model", "fixture/auto", "-p", "Test");
    await assert.rejects(run("--effort", "high", "-p", "Test"));
    writeConfig(base + "/custom", "openai-chat");
    assert.doesNotMatch((await run("models")).stdout, /deliberate/);
    await run("models", "--sync");
    await run("--effort", "deliberate", "-p", "Test");
    await run("--model", "fixture/plain", "-p", "Test");
    assert.deepEqual(customCalls, [
      ["fixture/nebula", "deliberate"], ["fixture/nebula", "swift"], ["fixture/auto", undefined],
      ["fixture/nebula", "deliberate", undefined], ["fixture/plain", undefined, undefined]
    ]);
    console.log("PASS new provider models, custom efforts, request body, no-effort mode and endpoint isolation");
  } finally {
    fs.rmSync(dir, {recursive: true, force: true});
  }
}

(async () => {
  fs.accessSync(binary, fs.constants.X_OK);
  const browser = await chromium.launch();
  try {
    provider.listen(0, "127.0.0.1");
    await once(provider, "listening");
    base = "http://127.0.0.1:" + provider.address().port;
    await checkCustomCatalog();
    await check(browser, "chatgpt", "Sign in with ChatGPT");
    await check(browser, "copilot", "Sign in with GitHub");
    await check(browser, "vertex", "Verify Google credentials");
  } finally {
    provider.close();
    provider.closeAllConnections();
    await browser.close();
  }
})().catch(error => {
  // Playwright diagnostics can include the one-time local service URL.
  console.error("FAIL General browser sign-in", step, error.name, error.code || "");
  process.exitCode = 1;
});
