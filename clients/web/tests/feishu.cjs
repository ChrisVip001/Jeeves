// A real CLI and service against a scripted Feishu server and model.
const assert = require("node:assert/strict");
const {spawn} = require("node:child_process");
const crypto = require("node:crypto");
const {once} = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const readline = require("node:readline");
const binary = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug", "jeeves");
const SECRET = "test-app-secret", OWNER = "ou_owner";
const script = [], modelCalls = [], cards = [], uuids = [];
let socket, seq = 0, tokens = 0, rejectSends = 0;
const acks = new Map();

const varint = n => { const out = []; while (n > 127) { out.push(n & 127 | 128); n = Math.floor(n / 128); } return Buffer.from([...out, n]); };
const field = (n, value) => { const b = Buffer.from(value); return Buffer.concat([varint(n << 3 | 2), varint(b.length), b]); };
const frame = (headers, payload) => Buffer.concat([Buffer.from([8,1,16,1,24,1,32,1]),
  ...Object.entries(headers).map(([k,v]) => field(5, Buffer.concat([field(1,k), field(2,v)]))), field(8, payload)]);
function decode(b) {
  let i = 0; const out = {headers:{}};
  const num = () => { let v = 0, m = 1, c; do { c = b[i++]; v += (c & 127) * m; m *= 128; } while (c & 128); return v; };
  while (i < b.length) {
    const tag = num(), n = tag >> 3;
    if ((tag & 7) === 0) { const v = num(); if (n === 4) out.method = v; continue; }
    const len = num(), bytes = b.subarray(i, i + len); i += len;
    if (n === 8) out.payload = bytes.toString();
    if (n === 5) { const k = bytes[1]; out.headers[bytes.subarray(2, 2+k)] = bytes.subarray(4+k).toString(); }
  }
  return out;
}
function sendFrame(bytes) {
  const head = bytes.length < 126 ? Buffer.from([130, bytes.length]) : Buffer.from([130, 126, bytes.length >> 8, bytes.length & 255]);
  socket.write(Buffer.concat([head, bytes]));
}
async function until(check, what, ms = 20000) {
  for (const end = Date.now() + ms; Date.now() < end;) {
    const value = await check();
    if (value) return value;
    await new Promise(r => setTimeout(r, 50));
  }
  assert.fail("Timed out waiting for " + what);
}
async function event(type, body) {
  await until(() => socket && !socket.destroyed, "the long connection");
  const id = "m" + ++seq, started = Date.now();
  sendFrame(frame({type:"event", message_id:id, sum:"1", seq:"0"}, JSON.stringify({schema:"2.0", header:{event_type:type}, event:body})));
  const reply = await until(() => acks.get(id), "an acknowledgement", 3000);
  assert.ok(Date.now() - started < 3000);
  const {code, data} = JSON.parse(reply.payload);
  assert.equal(code, 200);
  return data ? JSON.parse(Buffer.from(data, "base64")).toast : null;
}
const read = async req => { let body = ""; for await (const c of req) body += c; return JSON.parse(body || "{}"); };
const feishu = http.createServer(async (req, res) => {
  const body = await read(req), send = value => res.end(JSON.stringify(value));
  res.setHeader("Content-Type", "application/json");
  if (req.url === "/callback/ws/endpoint") {
    assert.equal(body.AppSecret, SECRET);
    return send({code:0, data:{URL:"ws://127.0.0.1:"+feishu.address().port+"/ws?service_id=1", ClientConfig:{PingInterval:120}}});
  }
  if (req.url.includes("tenant_access_token")) {
    tokens++;
    return send(body.app_secret === SECRET ? {code:0, tenant_access_token:"t-1", expire:7200} : {code:10014, msg:"app secret invalid"});
  }
  assert.equal(req.headers.authorization, "Bearer t-1");
  assert.equal(body.receive_id, OWNER);
  if (rejectSends > 0) { rejectSends--; return send({code:230020, msg:"rate limited"}); }
  uuids.push(body.uuid);
  cards.push(JSON.parse(body.content));
  send({code:0});
});
feishu.on("upgrade", (req, sock) => {
  const accept = crypto.createHash("sha1").update(req.headers["sec-websocket-key"]+"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
  sock.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: "+accept+"\r\n\r\n");
  socket = sock;
  let buffer = Buffer.alloc(0);
  sock.on("error", () => {});
  sock.on("data", chunk => {
    buffer = Buffer.concat([buffer, chunk]);
    while (buffer.length > 6) {
      let len = buffer[1] & 127, at = 2;
      if (len === 126) { len = buffer.readUInt16BE(2); at = 4; }
      if (buffer.length < at + 4 + len) return;
      const mask = buffer.subarray(at, at + 4), data = Buffer.from(buffer.subarray(at + 4, at + 4 + len));
      for (let i = 0; i < len; i++) data[i] ^= mask[i % 4];
      const opcode = buffer[0] & 15;
      buffer = buffer.subarray(at + 4 + len);
      if (opcode === 2) { const f = decode(data); if (f.method === 1) acks.set(f.headers.message_id, f); }
    }
  });
});
const model = http.createServer(async (req, res) => {
  if (req.method !== "POST") return res.end('{"data":[]}');
  modelCalls.push(await read(req));
  const output = (script.shift() || []).map((args, i) => ({type:"function_call", call_id:"c"+modelCalls.length+"_"+i, name:"bash", arguments:JSON.stringify(args)}));
  if (!output.length) output.push({type:"message", role:"assistant", content:[{type:"output_text", text:"All done."}]});
  res.writeHead(200, {"Content-Type":"text/event-stream"});
  res.end("data: "+JSON.stringify({type:"response.completed", response:{status:"completed", output, usage:{input_tokens:50, output_tokens:8}}})+"\n\n");
});

(async () => {
  for (const server of [feishu, model]) { server.listen(0, "127.0.0.1"); await once(server, "listening"); }
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "jeeves-feishu-")));
  const cwd = path.join(root, "workspace"), home = path.join(root, "local"), marker = path.join(cwd, "marker");
  fs.mkdirSync(cwd); fs.mkdirSync(path.join(home, "general"), {recursive:true});
  fs.writeFileSync(path.join(home, "general/config.json"), JSON.stringify({provider:"openai-responses", model:"gpt-6.2-sol",
    reasoning:"medium", api_base:"http://127.0.0.1:"+model.address().port+"/v1", api_key_env:"OPENAI_API_KEY"}));
  const env = {HOME:root, JEEVES_HOME:home, PATH:process.env.PATH, TMPDIR:root, OPENAI_API_KEY:"local-test-example",
    JEEVES_FEISHU_BASE:"http://127.0.0.1:"+feishu.address().port};
  let service, base, auth, log = "";
  const stop = async signal => {
    if (!service || service.exitCode !== null || service.signalCode !== null) return;
    const done = once(service, "exit"); service.kill(signal); await done; socket?.destroy(); socket = null;
  };
  const start = async () => {
    service = spawn(binary, ["web","--port","0","--json","--no-open"], {cwd, env, stdio:["ignore","pipe","pipe"]});
    service.stderr.on("data", d => { log += d; });
    const [line] = await once(readline.createInterface({input:service.stdout}), "line", {signal:AbortSignal.timeout(10000)});
    const url = new URL(JSON.parse(line).url);
    base = url.origin; auth = {Authorization:"Bearer "+url.searchParams.get("token"), "Content-Type":"application/json"};
  };
  const api = async (url, body) => {
    const res = await fetch(base+url, {method:body ? "POST":"GET", headers:auth, body:body && JSON.stringify(body)});
    return {status:res.status, data:await res.json()};
  };
  const cli = (args, input = "") => new Promise(resolve => {
    const child = spawn(binary, args, {cwd, env}); let out = "";
    for (const s of [child.stdout, child.stderr]) s.on("data", d => { out += d; });
    child.on("exit", code => resolve({code, out})); child.stdin.end(input);
  });
  const text = card => JSON.stringify(card);
  const card = what => until(() => cards.find(c => text(c).includes(what)), "a card with "+what);
  const tap = (c, label, open_id = OWNER, form_value) => {
    const all = c.body.elements.flatMap(e => e.elements || [e]);
    const value = all.find(e => e.text?.content === label).behaviors[0].value;
    return event("card.action.trigger", {operator:{open_id}, action:{value, form_value}});
  };
  const state = async sid => (await api("/api/sessions/"+sid)).data.state;
  const settled = sid => until(async () => { const s = await state(sid); return !s.busy && !s.decision; }, "the session to settle");
  try {
    const wrong = await cli(["feishu","bind"], "cli_a\nwrong\n");
    assert.notEqual(wrong.code, 0); assert.match(wrong.out, /app secret invalid/);

    const bind = spawn(binary, ["feishu","bind"], {cwd, env}); let bound = "";
    for (const s of [bind.stdout, bind.stderr]) s.on("data", d => { bound += d; });
    bind.stdin.end("cli_a\n"+SECRET+"\n");
    const [, code] = await until(() => /10 minutes: (\w{8})/.exec(bound), "a code");
    const say = (words, open_id, chat_type="p2p") => event("im.message.receive_v1", {sender:{sender_id:{open_id}}, message:{chat_type, content:JSON.stringify({text:words})}});
    await say("hello", "ou_stranger"); await say(code, "ou_group", "group");
    const exited = once(bind, "exit"); await say(code, OWNER);
    assert.equal((await exited)[0], 0, bound);
    assert.ok(!bound.includes(SECRET));
    assert.match((await cli(["feishu","status"])).out, /Linked: yes/);
    socket = null;
    console.log("PASS linking needs the right secret and the exact code in a private chat");

    await start(); await card("已绑定");
    const sid = (await api("/api/sessions", {cwd, title:"Push job"})).data.id;
    assert.equal((await api("/api/sessions/"+sid+"/config", {key:"unattended", value:true})).status, 200);
    script.push([{command:"printf x >> marker; git push origin main"}]);
    await api("/api/sessions/"+sid+"/message", {text:"push it"});
    const approval = await card("git push origin main");
    assert.ok(text(approval).includes("Push job") && !fs.existsSync(marker));
    assert.equal((await tap(approval, "批准一次", "ou_stranger")).type, "error");
    await new Promise(r => setTimeout(r, 6000));
    assert.ok(!fs.existsSync(marker) && (await state(sid)).decision);
    // The reply survives a crash between the tap and the resumed work.
    assert.equal((await tap(approval, "批准一次")).type, "success");
    await stop("SIGKILL"); await start();
    await until(() => fs.existsSync(marker), "the approved command"); await settled(sid);
    await card("All done.");
    await tap(approval, "批准一次");
    await new Promise(r => setTimeout(r, 6000));
    assert.equal(fs.readFileSync(marker, "utf8"), "x");
    console.log("PASS only the owner approves, a crash keeps the reply and the command runs once");

    script.push([{decision:{kind:"clarify", prompt:"Which format?", options:["CSV","JSON"]}}]);
    await api("/api/sessions/"+sid+"/message", {text:"export"});
    await tap(await card("Which format?"), "回复", OWNER, {text:"Use parquet"}); await settled(sid);
    assert.ok(JSON.stringify(modelCalls.at(-1).input).includes("Use parquet"));
    script.push([{command:"printf no >> marker; npm publish"}]);
    await api("/api/sessions/"+sid+"/message", {text:"publish"});
    await tap(await card("npm publish"), "拒绝"); await settled(sid);
    assert.equal(fs.readFileSync(marker, "utf8"), "x");
    console.log("PASS typed answers resume the session and a refusal runs nothing");

    script.push([{command:"printf stale >> marker; git push origin stale"}]);
    await api("/api/sessions/"+sid+"/message", {text:"push again"});
    const stale = await card("git push origin stale");
    fs.writeFileSync(path.join(cwd, "edited"), "changed at the desk");
    await tap(stale, "批准一次"); await card("Workspace changed");
    fs.rmSync(path.join(cwd, "edited"));
    await new Promise(r => setTimeout(r, 65000));
    assert.equal(fs.readFileSync(marker, "utf8"), "x");
    const before = cards.length;
    await tap(stale, "批准一次"); await settled(sid);
    await until(() => cards.length > before, "the second result");
    assert.equal(fs.readFileSync(marker, "utf8"), "xstale");
    console.log("PASS a changed workspace voids that tap until the owner approves again");

    assert.equal(new Set(uuids).size, uuids.length);
    assert.ok(tokens <= 6, "tokens are cached: "+tokens);
    await stop();
    assert.ok(!log.includes(SECRET) && !log.includes("t-1"));
    assert.equal((await cli(["feishu","unbind"])).code, 0);
    assert.ok(!fs.readFileSync(path.join(home, "general/auth.json"), "utf8").includes(SECRET));
    console.log("PASS no repeats, no secrets in logs, and unlinking removes the credentials");
  } catch (error) { console.error(log, JSON.stringify(cards.slice(-2)), fs.readFileSync(marker, "utf8")); throw error; }
  finally { await stop("SIGKILL"); feishu.closeAllConnections(); feishu.close(); model.close(); socket?.destroy(); fs.rmSync(root, {recursive:true, force:true}); }
})().catch(error => { console.error(error); process.exit(1); });
