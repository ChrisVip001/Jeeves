// Exercise the embedded workbench, CLI and scheduler against the same disposable owner.
const assert = require("node:assert/strict");
const { spawn, execFileSync } = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs"), os = require("node:os"), path = require("node:path");
const readline = require("node:readline");
const { chromium } = require(process.env.JEEVES_TEST_PLAYWRIGHT || "playwright");
const binary = path.resolve(process.env.CARGO_TARGET_DIR || "target","debug","jeeves");
const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(),"jeeves-follow-")));
const home = path.join(dir,"owner"), cwd = path.join(dir,"project"), source = path.join(cwd,"report.md");
const env = { HOME:dir, JEEVES_HOME:home, PATH:process.env.PATH, TMPDIR:dir };
fs.mkdirSync(cwd);
fs.writeFileSync(source,"# Initial report\n");
let service, base, headers;
const requests=[];
const candidate="# Ready\n<script>throw new Error('untrusted')</script>\n";
const provider=require("node:http").createServer(async (req,res)=>{
  if (req.method!=="POST") return res.end('{"data":[]}');
  let raw="";
  for await (const chunk of req) raw+=chunk;
  requests.push(JSON.parse(raw));
  // Model accepted this request but never returned a completion.
  if (raw.includes("interruption-test")) return;
  const text=JSON.stringify({content:candidate});
  const output=[{type:"message",role:"assistant",content:[{type:"output_text",text}]}];
  res.writeHead(200,{"Content-Type":"text/event-stream"});
  res.end("data: "+JSON.stringify({type:"response.completed",response:{status:"completed",output,
    usage:{input_tokens:112,output_tokens:25}}})+"\n\n");
});
async function start() {
  service = spawn(binary,["web","--json","--no-open"],{cwd,env,stdio:["ignore","pipe","inherit"]});
  const [line] = await once(readline.createInterface({input:service.stdout}),"line",{signal:AbortSignal.timeout(20000)});
  const {url} = JSON.parse(line);
  base = new URL(url).origin;
  headers = {Authorization:"Bearer "+new URL(url).searchParams.get("token"), "Content-Type":"application/json"};
  return url;
}
async function stop() {
  if (service && service.exitCode===null && !service.signalCode) {
    const wait = once(service,"exit");
    service.kill("SIGTERM");
    await wait;
  }
}
const cli = body => JSON.parse(execFileSync(binary,body ? ["follow","--json"] : ["follow"],
  {cwd,env,input:body && JSON.stringify(body), encoding:"utf8"}));
async function post(route,body) {
  const res = await fetch(base+route,{method:"POST",headers,body:JSON.stringify(body)});
  const value = await res.json();
  assert.ok(res.ok, JSON.stringify(value));
  return value;
}

async function check() {
  const browser = await chromium.launch({headless:true});
  const context = await browser.newContext({viewport:{width:1320,height:820},reducedMotion:"reduce"});
  const page = await context.newPage();
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on("pageerror",err=>errors.push(err.message));
  const find = s=>page.locator(s);
  const shot = async name=>{
    if (process.env.JEEVES_UI_SCREENSHOTS) await page.screenshot({path:path.join(process.env.JEEVES_UI_SCREENSHOTS,name+".png")});
  };
  await page.addInitScript(()=>{
    localStorage.setItem("jeeves.appearance",JSON.stringify({language:"zh",font:"system",size:14,density:"comfortable"}));
    sessionStorage.setItem("jeeves.splashed","1");
  });
  try {
    provider.listen(0,"127.0.0.1");
    await once(provider,"listening");
    fs.mkdirSync(path.join(home,"general"),{recursive:true});
    env.OPENAI_API_KEY="workbench-test";
    fs.writeFileSync(path.join(home,"general/config.json"),JSON.stringify({
      provider:"openai-responses",model:"gpt-6.2-sol",reasoning:"medium",
      api_base:"http://127.0.0.1:"+provider.address().port+"/v1", api_key_env:"OPENAI_API_KEY"
    }));
    let url = await start();
    const {id} = await post("/api/sessions",{cwd,title:"交付检查"});
    assert.equal((await fetch(base+"/api/follow-ups")).status,403);
    const ticket = await (await fetch(base+"/api/ticket?scope="+encodeURIComponent("/api/sessions/"+id+"/"),{headers})).json();
    assert.equal((await fetch(base+"/api/follow-ups?ticket="+ticket.ticket)).status,403);
    await page.goto(url+"#"+id);
    await find("#follow-ups").waitFor({state:"attached"});
    await find("#title").filter({hasText:"交付检查"}).waitFor();
    assert.equal(cli().items.length,0);
    await page.keyboard.press("Alt+1");
    await find(".file-row .file-name").filter({hasText:"report.md"}).click();
    await find('.preview-tools [title="稍后检查"]').click();
    const form = find("dialog.follow-form[open]");
    await form.locator(".follow-version").filter({hasText:"SHA-256"}).waitFor();
    await form.locator("[name=goal]").fill("复查演示报告");
    await shot("follow-plan");
    for (const width of [320,390,1320]) {
      await page.setViewportSize({width,height:820});
      assert.ok(await form.evaluate(n=>n.scrollWidth<=n.clientWidth+1 && n.getBoundingClientRect().right<=innerWidth));
    }
    await form.locator(".ink").click();
    const detail = find(".follow-view");
    const click = name => detail.locator("button").filter({hasText:name}).first().click();
    await click("暂停");
    await click("恢复跟进");
    await form.locator(".ink").click();
    await detail.locator(".follow-status").filter({hasText:"下次"}).waitFor();
    const linked = cli().items[0];
    assert.equal(linked.path,"report.md");
    assert.equal(linked.revision,3);
    assert.equal(linked.session,id);
    await stop();
    fs.writeFileSync(source,"# Updated report\n");
    cli({action:"change",id:linked.id,revision:3,change:{edit:"reschedule",due_at:Math.floor(Date.now()/60000)}});
    url = await start();
    await page.goto(url);
    await find("#follow-ups .badge").waitFor({state:"attached"});
    if (!await find("#follow-ups").isVisible()) await find("#menu").click();
    await find("#follow-ups").click();
    await find(".follow-row").filter({hasText:"文件已变更"}).click();
    await detail.locator(".follow-check").waitFor();
    await shot("follow-result");
    assert.equal(cli().items[0].checks.length,1);
    await click("标为已读");
    await detail.locator("button").filter({hasText:"标为已读"}).waitFor({state:"detached"});
    assert.ok(!cli().items[0].unread);
    await click("回到对话");
    await find("#title").filter({hasText:"交付检查"}).waitFor();
    assert.equal(fs.readFileSync(source,"utf8"),"# Updated report\n");
    assert.equal(requests.length,0);
    const composer=find("#input");
    const message="明早九点再检查一次 report.md，有变化才告诉我";
    await composer.fill(message);
    await composer.press("Enter");
    await form.locator(".follow-version").filter({hasText:"SHA-256"}).waitFor();
    assert.equal(await form.locator("[name=source]").inputValue(),"report.md");
    assert.ok((await form.locator("[name=when]").inputValue()).endsWith("T09:00"));
    await form.locator("button").filter({hasText:"取消"}).click();
    assert.equal(await composer.inputValue(),message);
    assert.equal(cli().items.length,1);
    await composer.press("Enter");
    await form.locator("[name=on_change]").check();
    if (process.platform==="darwin") {
      await form.locator("[name=verify]").check();
      await form.locator("[name=command]").fill("grep -q 'Ready' report.md");
    }
    await form.locator("[name=draft]").check();
    await form.locator("[name=instruction]").fill("Update the heading");
    await shot("follow-action");
    await form.locator(".ink").click();
    await detail.locator("h2").filter({hasText:message}).waitFor();
    assert.equal(requests.length,0);
    fs.writeFileSync(source,"# Another update\n");
    await detail.locator("button").filter({hasText:"审阅候选稿"}).waitFor({timeout:30000});
    await click("审阅候选稿");
    await form.locator("pre").waitFor();
    assert.equal(await form.locator("pre").textContent(),candidate);
    await shot("follow-candidate");
    await form.locator(".ink").click();
    const job=cli().items.find(i=>i.title===message);
    assert.equal(job.result.outcome,"drafted");
    assert.equal(job.result.requests,1);
    assert.match(job.options.response.draft.destination,/127\.0\.0\.1.*gpt-6.2-sol.*medium/);
    assert.equal(job.result.input_tokens,112);
    assert.equal(job.result.output_tokens,25);
    if (process.platform==="darwin") {
      assert.equal(job.result.original_exit,1);
      assert.equal(job.result.draft_exit,0);
    }
    assert.equal(requests.length,1);
    assert.equal(requests[0].max_output_tokens,8192);
    assert.equal(requests[0].tools?.length||0,0);
    assert.match(JSON.stringify(requests),/Another update/);
    assert.doesNotMatch(JSON.stringify(requests),/交付检查|复查演示报告|workbench-test|明早九点/);
    assert.equal(fs.readFileSync(source,"utf8"),"# Another update\n");
    await click("回到对话");
    await require("./weekly.cjs")({page,url,id,cli,find,form,detail,click,shot,post});
    await find("#follow-ups").click();
    await detail.getByRole("button",{name:"新建事项",exact:true}).click();
    await form.locator("[name=task_title]").fill("准备演示");
    await form.getByRole("button",{name:"创建",exact:true}).click();
    await detail.locator("h2").filter({hasText:"准备演示"}).waitFor();
    await detail.locator("select").selectOption(job.id);
    await detail.getByRole("button",{name:"关联跟进",exact:true}).click();
    await detail.locator(".follow-row").filter({hasText:message}).waitFor();
    const secondFolder = path.join(dir,"second");
    fs.mkdirSync(secondFolder);
    const second = await post("/api/sessions",{cwd:secondFolder,title:"第二个工作区"});
    await page.goto(url+"#"+second.id);
    await page.reload();
    await find("#title").filter({hasText:"第二个工作区"}).waitFor();
    await find("#follow-ups").click();
    await detail.getByRole("button",{name:"准备演示",exact:true}).click();
    await detail.getByRole("button",{name:"关联当前对话"}).click();
    await detail.locator(".follow-row").filter({hasText:"第二个工作区"}).waitFor();
    await detail.locator(".follow-row").filter({hasText:"交付检查"}).waitFor();
    await page.setViewportSize({width:320,height:700});
    assert.ok(await detail.evaluate(node=>node.scrollWidth<=node.clientWidth+1));
    await page.setViewportSize({width:1320,height:820});
    const taskCli = (...args) => JSON.parse(execFileSync(binary,["task",...args],{cwd,env,encoding:"utf8"}));
    const task = taskCli().tasks[0];
    assert.deepEqual(task.sessions.map(s=>s.workspace).sort(),[cwd,secondFolder].sort());
    assert.deepEqual(task.follow_ups,[job.id]);
    const device = taskCli("issue-device",task.goal.id,"phone").token;
    const readTask = async () => {
      const res = await fetch(base+"/api/tasks/"+task.goal.id,{headers:{Authorization:"Bearer "+device}});
      assert.equal(res.status,200);
      return res.json();
    };
    await shot("linked-task");
    await detail.locator(".follow-row").filter({hasText:message}).click();
    await click("标为已读");
    await detail.locator("button").filter({hasText:"标为已读"}).waitFor({state:"detached"});
    await click("模拟交接");
    await form.locator("[name=parcel]").fill("kit-2");
    await form.locator("[name=destination]").fill("booth-b");
    await form.locator(".ink").click();
    const panel=detail.locator(".follow-simulation");
    const state=text=>panel.locator(".follow-status").filter({hasText:text}).waitFor();
    const event=async name=>{
      const b=panel.locator('[data-command="'+name+'"]');
      await b.waitFor({state:"attached"});
      if (!await b.isVisible()) await panel.locator("summary").click();
      await b.click();
    };
    await state("等待确认交接");
    const viewOf=key=>cli().items.find(i=>i.id===key);
    const ready=viewOf(job.id);
    const op=ready.simulation.operation;
    const submit={action:"simulate",id:job.id,revision:job.revision,operation:op,command:"submit",observation:ready.report.observation};
    const denied=async body=>{
      const res=await fetch(base+"/api/follow-ups",{method:"POST",headers,body:JSON.stringify(body)});
      assert.equal(res.status,400);
    };
    await denied({...submit,operation:"another"});
    await denied({...submit,observation:"wrong"});
    await denied({...submit,destination:"elsewhere"});
    fs.writeFileSync(source,"# A later change\n");
    await denied(submit);
    assert.equal(viewOf(job.id).report.submissions,0);
    fs.writeFileSync(source,"# Another update\n");
    await event("move_parcel");
    await state("需要重新观察");
    await event("reset_scene");
    await event("observe");
    await state("等待确认交接");
    await denied(submit);
    await event("submit");
    await find("dialog[open] .ink").click();
    await state("交接进行中");
    await event("lose_receipt");
    await state("结果待核实");
    assert.deepEqual((await readTask()).follow_ups[0].handoff,{operation:op,status:"unknown"});
    await shot("follow-sim-unknown");
    assert.equal(viewOf(job.id).report.queries,0);
    await stop();
    fs.writeFileSync(source,"# Third version\n");
    url=await start();
    await page.goto(url+"#"+id);
    await find("#title").filter({hasText:"交付检查"}).waitFor();
    await find("#follow-ups").click();
    await detail.locator('.follow-row[data-id="'+job.id+'"]').click();
    await state("结果待核实");
    await denied(submit);
    await event("reconnect");
    await event("query");
    await state("已核实到达");
    await panel.getByText(/文件版本已变化/).waitFor();
    const delivered=viewOf(job.id);
    assert.equal(delivered.report.operation,op);
    assert.equal(delivered.report.submissions,1);
    assert.equal(delivered.report.queries,1);
    assert.ok(delivered.report.receipt);
    assert.ok(delivered.simulation_closed);
    assert.ok(delivered.unread);
    assert.equal(delivered.checks.length,2);
    assert.equal(delivered.checks[1].arrival,true);
    assert.ok(delivered.checks[1].notice);
    assert.notEqual(delivered.simulation_observed,delivered.simulation.input_ref);
    const sharedTask = await readTask();
    assert.deepEqual(sharedTask.follow_ups[0].handoff,{operation:op,status:"delivered"});
    assert.equal(sharedTask.sessions,undefined);
    console.log("PASS linked task across workspaces and scoped device status after restart");
    await shot("follow-sim-delivered");
    await denied(submit);
    fs.writeFileSync(source,"# Updated report\n");
    await click("全部跟进");
    await detail.locator('.follow-row[data-id="'+linked.id+'"]').click();
    await click("模拟交接");
    await form.locator("[name=parcel]").fill("kit-1");
    await form.locator("[name=destination]").fill("booth-a");
    await form.locator(".ink").click();
    await state("等待确认交接");
    await event("submit");
    await find("dialog[open] .ink").click();
    await state("交接进行中");
    await event("stage");
    await panel.getByText("包裹仍在暂存区").waitFor();
    await event("cancel");
    await state("尚未停下");
    await event("acknowledge");
    await state("尚未证实停下");
    assert.ok(viewOf(linked.id).active);
    await event("stop");
    await state("已核实停止");
    const stopped=viewOf(linked.id);
    assert.equal(stopped.report.status,"stopped");
    assert.equal(stopped.report.staged,true);
    assert.equal(stopped.report.receipt,null);
    assert.ok(!stopped.active);
    assert.equal(requests.length,1);
    await click("按新版本继续");
    await find("#drawer").waitFor({state:"hidden"});
    assert.match(await composer.inputValue(),/report\.md.*\n.*复查演示报告/);
    await composer.fill("");
    const before=cli({action:"inspect",session:id,path:"report.md"});
    const now=Math.floor(Date.now()/60000);
    cli({action:"create",id:"interrupted",title:"interrupt",session:id,path:before.path,version:before.version,
      due_at:now+10,options:{on_change:true,response:{expires_at:now+60,
        draft:{instruction:"interruption-test",route:before.destination.route}}}});
    fs.writeFileSync(source,"# Wait for provider\n");
    const waitFor=async test=>{
      const deadline=Date.now()+25000;
      while (!test()) {
        if (Date.now()>deadline) throw new Error("Timed out waiting for the recovery fixture");
        await new Promise(resolve=>setTimeout(resolve,200));
      }
    };
    await waitFor(()=>requests.length===2);
    await stop();
    const unfinished=viewOf("interrupted");
    assert.equal(unfinished.result.outcome,"running");
    assert.equal(unfinished.result.requests,1);
    await start();
    await waitFor(()=>viewOf("interrupted").result.outcome==="unknown");
    assert.equal(viewOf("interrupted").result.requests,1);
    assert.equal(viewOf("interrupted").result.artifact,null);
    assert.equal(requests.length,2);
    console.log("PASS admitted model request survives interruption without a duplicate");
    assert.deepEqual(errors,[]);
    console.log("PASS simulated handoff, stale review, restart, lost receipt, version mismatch and actual stop");
    console.log("PASS consent, single isolated draft request, source unchanged, candidate review");
    console.log("PASS follow-ups: preview, bilingual controls, pause, resume, CLI, startup catch-up, inbox and return");
  } catch (err) {
    await shot("follow-error").catch(()=>{});
    console.error(errors, (await find("body").innerText().catch(()=>"")).slice(-650));
    throw err;
  } finally {
    provider.close();
    await browser.close();
    await stop();
  }
}
check().catch(err=>{console.error(err);process.exitCode=1;}).finally(()=>fs.rmSync(dir,{recursive:true,force:true}));
