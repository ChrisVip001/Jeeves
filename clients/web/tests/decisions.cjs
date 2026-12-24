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
    const sendPlain=async text=>{
      assert.equal((await api(base+"/message",{text})).status,200);
      await closed();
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
    // Ordinary local work runs on the thin default policy without a prompt.
    script.push([{command:"printf local >> local.txt"},{command:"rm discard"}]);
    await sendPlain("本地清理");
    assert.equal(requests.length-1,1);
    assert.equal(fs.readFileSync(path.join(cwd,"local.txt"),"utf8"),"local");
    assert.ok(!fs.existsSync(target));
    console.log("PASS ordinary local work runs without approval");

    // Recreate the disposable target for the critical action path.
    fs.writeFileSync(target,"disposable");
    fs.writeFileSync(marker,"");
    script.push([{command:"printf x >> marker; git push origin main"},{command:"rm discard"}]);
    const first=await send("请推送并清理");
    assert.equal(first.kind,"approval");
    assert.equal(first.commands.length,2);
    assert.equal(first.category,"external_irreversible");
    assert.match(first.prompt,/git push origin/);
    assert.equal(requests.length-1,2);
    assert.ok(fs.existsSync(target));
    assert.equal(fs.readFileSync(marker,"utf8"),"");
    const card=await panel.innerText();
    assert.match(card,/确认对外动作/);
    assert.match(card,/快照无法撤销/);
    assert.match(card,/检测到：git push origin/);
    assert.match(card,/仅允许一次/);
    assert.equal(await panel.locator("pre").count(),2);
    assert.equal(await panel.getByRole("button",{name:"要求修改",exact:true}).count(),1);
    assert.ok(await panel.getByRole("button",{name:"本会话内同类不再询问",exact:true}).isVisible());
    assert.equal((await api(base+"/message",{text:"approve"})).status,409);
    assert.equal((await api(base+"/decision",{id:first.id,action:"answer",text:"yes"})).status,409);
    assert.equal((await api(base+"/decision",{id:"stale",action:"approve"})).status,409);
    assert.equal((await api(base+"/decision",{id:first.id,action:"approve",command:"true"})).status,400);
    await nav.waitFor();
    await shot("approval");
    await page.goto("about:blank");
    await stop();
    const humanList=(await cli(["decisions"])).stdout;
    assert.match(humanList,/Approval needed: Allow this external action: git push origin/);
    assert.match(humanList,/1\. printf x >> marker; git push origin main \[60s\]/);
    const listed=JSON.parse((await cli(["decisions","--json"])).stdout);
    assert.equal(listed[0].decision.id,first.id);
    await start();
    await nav.click();
    assert.equal((await wait()).id,first.id);
    assert.equal(requests.length-1,2);
    await panel.locator(".ink").click();
    await closed();
    assert.equal(fs.readFileSync(marker,"utf8"),"x");
    assert.ok(!fs.existsSync(target));
    assert.equal(requests.length-1,3);
    assert.equal(requests.at(-1).input.filter(i=>i.type==="function_call_output").length,4);
    assert.equal((await api(base+"/decision",{id:first.id,action:"approve"})).status,409);
    console.log("PASS thin critical approval, readable card, restart, CLI list and exact approval");

    // Allowing the same category for this session skips only that target;
    // local work and revision feedback never trigger every-group prompts.
    script.push([{command:"git push origin main"}]);
    const second=await send("再次推送");
    assert.equal(second.kind,"approval");
    await panel.getByRole("button",{name:"本会话内同类不再询问",exact:true}).click();
    await closed();
    script.push([{command:"git push origin dev"}]);
    const beforeMemo=requests.length;
    await sendPlain("推送同仓库另一分支");
    assert.equal(requests.length,beforeMemo+2);
    script.push([{command:"npm publish"}]);
    const publish=await send("准备发布");
    assert.equal(publish.kind,"approval");
    script.push([{command:"printf revised >> marker"}]);
    await panel.getByRole("button",{name:"要求修改",exact:true}).click();
    await closed();
    assert.match(fs.readFileSync(marker,"utf8"),/^xrevised$/);
    console.log("PASS session category approval and visible request-changes without prompt cascade");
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
    await panel.getByRole("button",{name:"要求修改",exact:true}).click();
    await closed();
    assert.ok(JSON.stringify(requests.at(-1).input).includes("UTF-8"));
    console.log("PASS mobile question, option, review and revision receipts");
    script.push([{command:"printf y >> marker; git push upstream main"}]);
    const stale=await send("check revision");
    fs.writeFileSync(path.join(cwd,"changed"),"changed");
    const count=requests.length;
    await panel.locator(".ink").click();
    await page.getByText(/Workspace changed or snapshot unavailable/).first().waitFor();
    assert.equal((await wait()).id,stale.id);
    await panel.locator(".decision-actions:last-child button").first().click();
    await closed();
    assert.equal(requests.length,count);
    assert.equal(fs.readFileSync(marker,"utf8"),"xrevised");
    const saved=await api(base+"/config",{key:"confirm_all",value:true});
    assert.equal(saved.data.state.confirm_all,true);
    script.push([{command:"printf z >> marker"}]);
    const strict=await send("strict");
    assert.equal(strict.kind,"approval");
    const race=await Promise.all([1,2].map(()=>api(base+"/decision",{id:strict.id,action:"approve"})));
    assert.deepEqual(race.map(x=>x.status).sort(),[200,409]);
    await closed();
    assert.equal(fs.readFileSync(marker,"utf8"),"xrevisedz");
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
    assert.equal(fs.readFileSync(marker,"utf8"),"xrevisedz");
    console.log("PASS decision history, accept review and mixed call rejection");

    // Kill the consenting client after a real write but before it can publish
    // any receipt. No owner may submit this group again, even across restarts.
    script.push([{command:"printf q >> marker; sleep 3; git push upstream main"}]);
    const pending=await send("interruption");
    await page.goto("about:blank");
    await stop();
    const args=["decide",sid,pending.id,"approve"];
    const run=spawn(binary,args,{cwd,env,stdio:"ignore"});
    const ended=once(run,"exit");
    try {
      for(let i=0;i<250 && fs.readFileSync(marker,"utf8")!=="xrevisedzq";i++)
        await new Promise(resolve=>setTimeout(resolve,20));
      assert.equal(fs.readFileSync(marker,"utf8"),"xrevisedzq");
    } finally { run.kill("SIGKILL"); await ended; }
    const used=requests.length;
    assert.deepEqual(JSON.parse((await cli(["decisions","--json"])).stdout),[]);
    await assert.rejects(cli(args),/interrupted|no longer pending/);
    await assert.rejects(cli(["--resume",sid,"-p","retry"]),/interrupted|outstanding effects/);
    assert.equal(requests.length,used);
    assert.equal(fs.readFileSync(marker,"utf8"),"xrevisedzq");
    console.log("PASS killed after write, no pending approval, replay or extra request");

    // Persistent allow rules require user API/CLI and skip only matching
    // simple commands; unattended runs refuse critical actions with a receipt.
    await start();
    const invalidRule=await api("/api/allow-rules",{rule:"git push; rm -rf /"});
    assert.equal(invalidRule.status,400);
    const addedRule=await api("/api/allow-rules",{rule:"  Git  PUSH origin "});
    assert.equal(addedRule.status,200);
    assert.deepEqual(addedRule.data.rules,["git push origin"]);
    assert.equal((await api("/api/settings",{key:"confirm_all",value:false})).status,200);
    const ruleSession=(await api("/api/sessions",{cwd,title:"Rule test"})).data.id;
    const ruleBase="/api/sessions/"+ruleSession;
    const badLimit=await api(ruleBase+"/config",{key:"max_cost_usd",value:-1});
    assert.equal(badLimit.status,400);
    script.push([{command:"git push origin main"}]);
    const beforeRule=requests.length;
    assert.equal((await api(ruleBase+"/message",{text:"push with rule"})).status,200);
    for(let i=0;i<200;i++){
      const {state}=(await api(ruleBase)).data;
      if(!state.busy && !state.decision) break;
      if(i===199) assert.fail("allow rule did not complete");
      await new Promise(resolve=>setTimeout(resolve,25));
    }
    assert.equal(requests.length-beforeRule,2);
    assert.equal((await api(ruleBase)).data.state.decision,null);
    assert.deepEqual((await api("/api/allow-rules",{remove:"git push origin"})).data.rules,[]);

    script.push([{command:"git push origin main"}]);
    const unattended=await cli(["--unattended","-p","try critical","--json"]);
    assert.match(unattended.stdout,/unattended/);
    assert.doesNotMatch(unattended.stdout,/"type":"decision"/);
    console.log("PASS persistent allow rules, budget validation and unattended refusal");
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
