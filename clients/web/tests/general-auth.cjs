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
      JEEVES_AUTH_BASE: base, JEEVES_GITHUB_BASE: base, JEEVES_GITHUB_API_BASE: base,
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
      const existing = await browserApi("/api/sessions", { title: "Existing conversation", no_project: true });
      const session = "/api/sessions/" + existing.id;
      const before = (await browserApi(session)).state;
      assert.equal(before.title, "Existing conversation");

      step = "chatgpt automatic refresh";
      expire();
      const [once, twice] = await Promise.all([readConnections(), readConnections()]);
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

(async () => {
  fs.accessSync(binary, fs.constants.X_OK);
  const browser = await chromium.launch();
  try {
    provider.listen(0, "127.0.0.1");
    await once(provider, "listening");
    base = "http://127.0.0.1:" + provider.address().port;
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
