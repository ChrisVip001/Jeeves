// A real CLI, web service, Chromium and temporary worktree. Only inference is scripted.
const assert = require("node:assert/strict");
const {spawn, execFile} = require("node:child_process");
const {once} = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const readline = require("node:readline");
const {promisify} = require("node:util");
const {chromium} = require(process.env.JEEVES_TEST_PLAYWRIGHT || "playwright");
const binary = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug", "jeeves");
const requests = [], script = [];
const model = http.createServer(async (req, res) => {
  if (req.method !== "POST") return res.end('{"data":[]}');
  let body = "";
  for await (const chunk of req) body += chunk;
  requests.push(JSON.parse(body));
  const output = (script.shift() || []).map((args, i) => ({
    type: "function_call", call_id: "call_" + requests.length + "_" + i, name: "bash", arguments: JSON.stringify(args)
  }));
  if (!output.length) output.push({type:"message",role:"assistant",content:[{type:"output_text",text:"Completed."}]});
  res.writeHead(200, {"Content-Type":"text/event-stream"});
  res.end("data: " + JSON.stringify({type:"response.completed",response:{status:"completed",output,
    usage:{input_tokens:50,output_tokens:8}}}) + "\n\n");
});

async function check(browser) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(),"jeeves-decisions-")));
  const cwd = path.join(root,"workspace"), home = path.join(root,"local");
  const config = path.join(home,"general");
  fs.mkdirSync(cwd);
  fs.mkdirSync(config,{recursive:true});
  fs.writeFileSync(path.join(config,"config.json"),JSON.stringify({provider:"openai-responses",model:"gpt-6.2-sol",
    reasoning:"medium",api_base:"http://127.0.0.1:"+model.address().port+"/v1",api_key_env:"OPENAI_API_KEY"}));
  const env = {HOME:root,JEEVES_HOME:home,PATH:process.env.PATH,TMPDIR:root,OPENAI_API_KEY:"local-test-example"};
  const cli = args => promisify(execFile)(binary,args,{cwd,env});
  let service;
  const stop = async () => {
    if (service && service.exitCode === null && service.signalCode === null) {
      const done = once(service, "exit");
      service.kill();
      await done;
    }
  };
  const context = await browser.newContext({viewport:{width:1280,height:810},reducedMotion:"reduce"});
  const page = await context.newPage(), errors = [];
  page.setDefaultTimeout(8500);
  page.on("pageerror",e=>errors.push(e.message));
  const panel = page.locator("#decision"), nav = page.locator("#decisions");
  const api = (url,body) => page.evaluate(async ([url,body])=>{
    const res = await fetch(url,{method:body ? "POST":"GET",headers:{...window.jeevesAuthHeaders(),
      "Content-Type":"application/json"},body:body?JSON.stringify(body):undefined});
    return {status:res.status,data:await res.json()};
  },[url,body]);
  async function start(sid="") {
    service=spawn(binary,["web","--port","0","--json","--no-open"],{cwd,env,stdio:["ignore","pipe","inherit"]});
    const [line]=await once(readline.createInterface({input:service.stdout}),"line",{signal:AbortSignal.timeout(10000)});
    const {url}=JSON.parse(line);
    await page.goto(url+(sid?"#"+sid:""));
    await page.waitForFunction(()=>typeof window.jeevesAuthHeaders==="function");
  }
  const marker=path.join(cwd,"marker"), target=path.join(cwd,"discard");
  const shot=async name=>{ if(process.env.JEEVES_UI_SCREENSHOTS)
    await page.screenshot({path:path.join(process.env.JEEVES_UI_SCREENSHOTS,name+".png")}); };
  try {
    await page.addInitScript(()=>{
      if (location.protocol !== "http:") return;
      localStorage.setItem("jeeves.appearance",JSON.stringify({language:"zh",font:"system",size:14,density:"comfortable"}));
      sessionStorage.setItem("jeeves.splashed","1");
    });
    fs.writeFileSync(target,"disposable");
    await start();
    const sid=(await api("/api/sessions",{cwd,title:"Decision test"})).data.id;
    assert.ok(sid);
    await page.evaluate(id=>{ location.hash=id; },sid);
    const base="/api/sessions/"+sid;
    const wait=async () => {
      await panel.waitFor();
      return (await api(base)).data.state.decision;
    };
    const send=async text=>{
      assert.equal((await api(base+"/message",{text})).status,200);
      return wait();
    };
    const closed=async () => {
      await panel.waitFor({state:"hidden"});
      await page.locator("#stop").waitFor({state:"hidden"});
      for(let i=0;i<120;i++){
        const {state}=(await api(base)).data;
        if(!state.busy && !state.decision) return;
        await new Promise(resolve=>setTimeout(resolve,50));
      }
      assert.fail("Decision did not settle");
    };
    script.push([{command:"printf x >> marker"},{command:"rm discard"}]);
    const first=await send("请清理文件");
    assert.equal(first.kind,"approval");
    assert.equal(first.commands.length,2);
    assert.equal(requests.length,1);
    assert.ok(!fs.existsSync(marker) && fs.existsSync(target));
    assert.equal((await api(base+"/message",{text:"approve"})).status,409);
    assert.equal((await api(base+"/decision",{id:first.id,action:"answer",text:"yes"})).status,409);
    assert.equal((await api(base+"/decision",{id:"stale",action:"approve"})).status,409);
    assert.equal((await api(base+"/decision",{id:first.id,action:"approve",command:"true"})).status,400);
    await nav.waitFor();
    await shot("approval");
    await page.goto("about:blank");
    await stop();
    const listed=JSON.parse((await cli(["decisions"])).stdout);
    assert.equal(listed[0].decision.id,first.id);
    await start();
    await nav.click();
    assert.equal((await wait()).id,first.id);
    assert.equal(requests.length,1);
    await panel.locator(".ink").click();
    await closed();
    assert.equal(fs.readFileSync(marker,"utf8"),"x");
    assert.ok(!fs.existsSync(target));
    assert.equal(requests.length,2);
    assert.equal(requests[1].input.filter(i=>i.type==="function_call_output").length,2);
    assert.equal((await api(base+"/decision",{id:first.id,action:"approve"})).status,409);
    console.log("PASS held group, restart, CLI list, exact approval, stale/double responses");
    await page.setViewportSize({width:390,height:780});
    script.push([{decision:{kind:"clarify",prompt:"选择一种格式 <b>?",options:["CSV","JSON"]}}]);
    const clarify=await send("选择格式");
    assert.equal(clarify.kind,"clarify");
    assert.equal(await panel.locator(".decision-prompt b").count(),0);
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
    await page.locator("#log .decision-note summary").first().waitFor();
    await shot("clarify");
    await panel.getByText("CSV",{exact:true}).click();
    await panel.locator(".ink").click();
    await closed();
    assert.ok(JSON.stringify(requests.at(-1).input).includes("CSV"));
    script.push([{decision:{kind:"review",prompt:"请审阅第一版"}}]);
    const review=await send("审阅");
    assert.equal(review.kind,"review");
    await panel.locator("textarea").fill("改用 UTF-8");
    await panel.locator(".ink").click();
    await closed();
    assert.ok(JSON.stringify(requests.at(-1).input).includes("UTF-8"));
    console.log("PASS mobile question, option, review and revision receipts");
    script.push([{command:"printf y >> marker",confirm:true}]);
    const stale=await send("check revision");
    fs.writeFileSync(path.join(cwd,"changed"),"changed");
    const count=requests.length;
    await panel.locator(".ink").click();
    await page.getByText(/Workspace changed or snapshot unavailable/).first().waitFor();
    assert.equal((await wait()).id,stale.id);
    await panel.locator(".decision-actions:last-child button").first().click();
    await closed();
    assert.equal(requests.length,count);
    assert.equal(fs.readFileSync(marker,"utf8"),"x");
    const saved=await api(base+"/config",{key:"confirm_all",value:true});
    assert.equal(saved.data.state.confirm_all,true);
    script.push([{command:"printf z >> marker"}]);
    const strict=await send("strict");
    assert.equal(strict.kind,"approval");
    const race=await Promise.all([1,2].map(()=>api(base+"/decision",{id:strict.id,action:"approve"})));
    assert.deepEqual(race.map(x=>x.status).sort(),[200,409]);
    await closed();
    assert.equal(fs.readFileSync(marker,"utf8"),"xz");
    assert.equal(requests.length,count+2);
    console.log("PASS changed workspace, decline offline, strict policy, concurrent approve once");
    assert.ok((await api(base)).data.transcript.some(row=>row.kind==="decision" && row.subject.includes("选择一种格式") && row.text.includes("CSV")));
    script.push([{decision:{kind:"review",prompt:"第二版"}}]);
    await send("final review");
    await panel.locator(".ink").click();
    await closed();
    assert.ok(JSON.stringify(requests.at(-1).input).includes("Accepted"));
    // A mixed reply is rejected as a group before either command or question.
    script.push([{command:"printf forbidden >> marker"},{decision:{kind:"clarify",prompt:"mixed?"}}]);
    const beforeMixed=requests.length;
    assert.equal((await api(base+"/message",{text:"mixed"})).status,200);
    await closed();
    const mixed=(await api(base)).data;
    assert.equal(mixed.transcript.at(-2).text,"mixed");
    assert.equal(requests.length,beforeMixed+2);
    assert.equal(requests.at(-1).input.filter(i=>i.output?.includes("Request one decision alone")).length,2);
    assert.equal(fs.readFileSync(marker,"utf8"),"xz");
    console.log("PASS decision history, accept review and mixed call rejection");

    // Kill the consenting client after a real write but before it can publish
    // any receipt. No owner may submit this group again, even across restarts.
    script.push([{command:"printf q >> marker; sleep 3"}]);
    const pending=await send("interruption");
    await page.goto("about:blank");
    await stop();
    const args=["decide",sid,pending.id,"approve"];
    const run=spawn(binary,args,{cwd,env,stdio:"ignore"});
    const ended=once(run,"exit");
    try {
      for(let i=0;i<250 && fs.readFileSync(marker,"utf8")!=="xzq";i++)
        await new Promise(resolve=>setTimeout(resolve,20));
      assert.equal(fs.readFileSync(marker,"utf8"),"xzq");
    } finally { run.kill("SIGKILL"); await ended; }
    const used=requests.length;
    assert.deepEqual(JSON.parse((await cli(["decisions"])).stdout),[]);
    await assert.rejects(cli(args),/interrupted|no longer pending/);
    await assert.rejects(cli(["--resume",sid,"-p","retry"]),/interrupted|outstanding effects/);
    assert.equal(requests.length,used);
    assert.equal(fs.readFileSync(marker,"utf8"),"xzq");
    console.log("PASS killed after write, no pending approval, replay or extra request");
    assert.deepEqual(errors,[]);
  } finally {
    await context.close();
    await stop();
    fs.rmSync(root,{recursive:true,force:true});
  }
}
(async()=>{
  const browser=await chromium.launch();
  try {model.listen(0,"127.0.0.1");await once(model,"listening");await check(browser);}
  finally {model.close();model.closeAllConnections();await browser.close();}
})().catch(e=>{console.error(e);process.exitCode=1;});
