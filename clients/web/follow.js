// Owner controls shared by the local web and desktop clients. All user text is plain text.
"use strict";
(() => {
  const endpoint = "/api/follow-ups", nav = $("follow-ups");
  const tr = (en, zh) => document.documentElement.lang.startsWith("zh") ? zh : en;
  const time = minutes => new Date(minutes * 60000).toLocaleString(document.documentElement.lang,
    { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", year: "numeric" });
  const local = date => new Date(date.getTime() - date.getTimezoneOffset() * 60000).toISOString().slice(0,16);
  const tomorrow = () => {
    const date = new Date();
    date.setDate(date.getDate()+1);
    date.setHours(9,0,0,0);
    return date;
  };
  const btn = (label, run, cls = "btn") => {
    const b = el("button", cls, label);
    b.type = "button";
    b.addEventListener("click", guard(async () => {
      b.disabled = true;
      try { await run(); } finally { b.disabled = false; }
    }));
    return b;
  };
  const field = (name, control) => {
    const label = el("label", "follow-field", name);
    label.append(control);
    return label;
  };
  const title = () => tr("Follow-ups", "跟进");
  const newTitle = () => tr("New follow-up", "新建跟进");
  const reschedule = () => tr("Reschedule", "改期");
  const back = () => tr("All follow-ups", "全部跟进");
  let data = {items:[]}, selected = null, serial = 0, problem = "";
  let tasks = [], selectedTask = null, taskError = "", taskSerial = 0;
  const change = (item, edit, fields = {}) => ({
    action:"change", id:item.id, revision:item.revision, change:{edit, ...fields}
  });
  const pending = item => ["queued","running"].includes(item.result?.outcome);
  const outcome = item => ({
    queued:tr("Queued","等待执行"), running:tr("In progress","正在处理"), passed:tr("Check passed","检查通过"),
    failed:tr("Check failed","检查未通过"), blocked:tr("Action blocked","操作已阻止"),
    drafted:item.result?.draft_exit===0 ? tr("Verified candidate","候选稿已通过检查") : tr("Unverified candidate","候选稿待验证"),
    unknown:tr("Outcome unknown · no retry","结果待核实 · 未重试"), stale:tr("Source changed · review again","文件再次变化 · 请重新核对"),
    cancelled:tr("Cancelled","已撤销")
  })[item.result?.outcome];
  const needs = item => item.status === "NeedsApproval" ||
    (item.simulation && !item.simulation_closed && item.report?.status!=="running") ||
    (item.unread && item.checks.at(-1)?.arrival) ||
    (item.unread && ["drafted","failed","unknown","blocked","stale"].includes(item.result?.outcome)) ||
    (item.status === "Paused" && item.checks.at(-1)?.finding === "unavailable");
  const group = item => needs(item) ? 0 : item.unread ? 1 : item.active ? 2 : 3;
  const groups = () => [tr("Needs your decision","需要我决定"), tr("New results","有新结果"),
    tr("Following","跟进中"), tr("History","历史记录")];
  const describe = finding => ({
    same:tr("Unchanged","没有变化"), changed:tr("File changed","文件已变更"),
    unavailable:tr("Unable to check the file","无法检查文件"), reminder:tr("Reminder","到期提醒")
  })[finding];
  function status(item) {
    if (item.simulation) {
      if (item.report?.status==="delivered" && item.simulation_closed && item.simulation_observed!==item.simulation.input_ref)
        return tr("Arrived · review file version","已到达 · 请核对文件版本");
      return simulation.label(item.report?.status);
    }
    if (item.status === "Revoked" && pending(item)) return tr("Stopping","等待停止");
    if (outcome(item)) return outcome(item);
    if (item.status === "Revoked") return tr("Cancelled", "已撤销");
    if (needs(item)) return tr("Review required", "需要核对");
    if (item.status === "Paused") return tr("Paused", "已暂停");
    if (!item.active) return describe(item.checks.at(-1)?.finding) || tr("Closed","已结束");
    return (item.next_check < data.now ? tr("Overdue · ", "待补查 · ") : tr("Next · ", "下次 · ")) + time(item.next_check);
  }

  function summary(box) {
    box.querySelector(".follow-summary")?.remove();
    const counts = [0,1].map(i => data.items.filter(w => group(w) === i).length);
    if (!counts.some(Boolean)) return;
    const s = btn(counts.map((n,i) => n && groups()[i]+" "+n).filter(Boolean).join("   ·   "), () => show(), "follow-summary");
    s.prepend(icon("clock"));
    s.append(icon("chev"));
    box.append(s);
  }
  function navigation() {
    nav.hidden = !(data.enabled || problem);
    nav.dataset.decisions = String(data.enabled ? data.items.filter(needs).length : 0);
    window.dispatchEvent(new Event("jeeves-follow-decisions"));
    nav.replaceChildren(icon("clock"),el("span","",title()));
    const count = data.items.filter(item => group(item)<2).length;
    if (problem || count) nav.append(el("span","badge",problem ? "!" : String(count)));
    nav.classList.toggle("quiet-nav",!count);
    const home = document.querySelector("#log .welcome");
    if (home) summary(home);
  }
  function update(next) {
    const changed = problem || JSON.stringify(data) !== JSON.stringify(next);
    problem = "";
    data = next;
    if (changed) {
      navigation();
      if (view.drawer === "follow") draw(true);
    }
  }
  async function refresh() {
    const n = ++serial;
    try {
      const next = await api(endpoint);
      if (n === serial) update(next);
    } catch (err) {
      if (n !== serial || problem === err.message) return;
      problem = err.message;
      navigation();
      if (view.drawer === "follow") draw(true);
    }
  }
  async function save(request) {
    ++serial;
    try {
      const next = await api(endpoint,request);
      ++serial;
      update(next);
    } catch (err) { await refresh(); throw err; }
  }
  async function edit(item, action, values) {
    await save(change(item,action,values));
  }

  // Only suggest a form for a clear scheduling request. The original text
  // remains in the composer until the owner approves or sends it as a turn.
  function proposal(text) {
    const explicit = /^\/follow(?:\s|$)/i.test(text);
    const goal = text.replace(/^\/follow\s*/i,"");
    if (!explicit && (/^[!\/]/.test(text) || /[?？]\s*$/.test(text) || text.includes("\n") ||
      !/(提醒我|帮我盯|有变化.*[告通]|再[看查]|复查|跟进|检查一下|再检查|\b(?:remind me|follow up|check again|recheck|notify me)\b)/i.test(goal))) return null;
    const after = goal.match(/(\d+)\s*(分钟|小时)后|\bin (\d+)\s*(minutes?|hours?)\b/i);
    const relative = /明早|明天|tomorrow/i.test(goal);
    const weeklyDay=goal.match(/每周([一二三四五六日天])|every (monday|tuesday|wednesday|thursday|friday|saturday|sunday)/i);
    if (!explicit && !relative && !after && !weeklyDay) return null;
    const date = tomorrow();
    if (after) {
      const n=Number(after[1]||after[3]);
      if (!Number.isSafeInteger(n) || n<1 || n>100000) return null;
      date.setTime(Date.now()+n*(/小时|hour/i.test(after[0]) ? 3600000 : 60000));
    } else {
      const when=(weeklyDay ? goal.replace(weeklyDay[0],"") : goal).match(/(上午|下午|晚上|中午)?\s*([零一二两三四五六七八九十]{1,3}|\d{1,2})(?:[点时](半|\d{1,2}分?)?|[:：](\d\d)|\s*(am|pm)\b)/i);
      if (when) {
        const digit = s=>"零一二三四五六七八九".indexOf(s?.replace("两","二"));
        const [a,b]=when[2].split("十");
        let h=Number(when[2]);
        if (!Number.isFinite(h)) h=b===undefined ? digit(a) : (a?digit(a):1)*10+(b?digit(b):0);
        if ((/下午|晚上|中午|pm/i.test(when[0])) && h<12) h+=12;
        if (/上午|am/i.test(when[0]) && h===12) h=0;
        const m=when[3]==="半"?30:parseInt(when[3]||when[4]||"0",10);
        if (h<0 || h>23 || m>59) return null;
        date.setHours(h,m,0,0);
      }
    }
    const named=goal.match(/(?:^|[\s"'“《])([\p{L}\p{N}_.\/-]+\.[a-z\d]{1,12})(?=[\s"'”》，。,.]|$)/iu)?.[1];
    const wantsFile=!!named || /变化|变更|改动|changes?|复查|再看一眼|recheck/i.test(goal);
    const current=view.drawer==="files" && activeFile?.sid===view.session ? activeFile.path : "";
    if (weeklyDay) {
      const weekday = weeklyDay[1] ? "日一二三四五六天".indexOf(weeklyDay[1])%7 :
        ["sunday","monday","tuesday","wednesday","thursday","friday","saturday"].indexOf(weeklyDay[2].toLowerCase());
      date.setDate(date.getDate()-1);
      date.setDate(date.getDate()+(weekday-date.getDay()+7)%7);
      if (+date<=Date.now()) date.setDate(date.getDate()+7);
    }
    return {text:goal,date,path:view.session && wantsFile ? named || current : "",fromChat:true,wantsFile,initialWeekly:!!weeklyDay};
  }
  async function review(plan, text) {
    const session=view.session;
    const result=await schedule(plan);
    if (session!==view.session || input.value.trim()!==text) return true;
    if (result===true) { setInput(""); grow(); }
    return result!=="send";
  }
  const choice = (name, label) => {
    const line=el("label","follow-choice"), control=el("input");
    control.type="checkbox";
    control.name=name;
    line.append(control,el("span","",label));
    return {line,control};
  };

  // Require a fresh review whenever the file or destination changes.
  function responseOptions() {
    const root=el("div","follow-options");
    const early=choice("on_change",tr("Check on the first change, or at the deadline","首次发现变化时提前检查，最晚到期检查"));
    const verify=choice("verify",tr("Run a check on an isolated copy","在隔离副本上运行检查"));
    const draft=choice("draft",tr("Prepare a candidate for my review","准备一份候选稿给我审阅"));
    const command=el("input"), instruction=el("textarea"), destination=el("small"), until=el("small");
    command.name="command";
    command.placeholder="grep -q 'ready' report.md";
    instruction.name="instruction";
    instruction.rows=2;
    const cmd=field(tr("Exact shell command · single-file copy, no network, 20s","检查命令 · 单文件副本，禁用网络，限时 20 秒"),command);
    const prompt=field(tr("Draft instructions","候选稿要求"),instruction);
    const unavailable=el("small","",tr("Isolated checks unavailable here.","当前环境不支持隔离检查。"));
    const noRoute=el("small","",tr("Set a fixed model destination to draft.","请先设置固定的模型地址，才能生成候选稿。"));
    root.append(early.line,verify.line,unavailable,cmd,draft.line,noRoute,prompt,destination,until);
    function show(snap,when) {
      root.hidden=!snap;
      const dest=snap?.destination;
      unavailable.hidden=!!snap?.isolation;
      noRoute.hidden=!!dest;
      verify.line.hidden=!unavailable.hidden;
      draft.line.hidden=!dest;
      cmd.hidden=command.disabled=!snap || !verify.control.checked;
      prompt.hidden=instruction.disabled=destination.hidden=!dest || !draft.control.checked;
      command.required=!cmd.hidden;
      instruction.required=!prompt.hidden;
      until.hidden=cmd.hidden && prompt.hidden;
      if (!until.hidden && Number.isFinite(+new Date(when))) {
        until.textContent=tr("Only on change. Authorization expires ","仅文件有变化时执行。授权截止于 ")+
          time(Math.floor(+new Date(when)/60000)+60)+tr(". Original stays untouched.","。不改动原文件。");
      }
      if (!destination.hidden) destination.textContent=(cmd.hidden ? "" : tr("Only if the check fails. ","仅检查失败时生成，随后对候选稿重新检查。"))+
        tr("Send the changed text (≤64 KiB), instructions and check exit code to ","将变更后的全文（≤64 KiB）、要求和检查退出码发送给 ")+
        [dest.origin,dest.provider,dest.model,dest.effort].join(" · ")+
        tr(". One potentially paid request, output limit ","。最多 1 次可能收费的请求，输出上限 ")+dest.output_limit+" tokens.";
    }
    function value(snap,due) {
      if (!snap) return {};
      const verifyText=verify.control.checked && command.value.trim();
      if (verify.control.checked && !verifyText) throw Error(tr("Enter a command.","请填写检查命令。"));
      const generate=draft.control.checked;
      const options={on_change:early.control.checked};
      if (verifyText || generate) options.response={
        expires_at:due+60,
        ...(verifyText && {verify:verifyText}),
        ...(generate && {draft:{instruction:instruction.value.trim(),route:snap.destination.route}})
      };
      return options;
    }
    const reset=()=>{verify.control.checked=draft.control.checked=early.control.checked=false;};
    return {root,show,value,reset};
  }

  async function schedule({session = view.session, path = "", text = "", date = tomorrow(), item = null,
    fromChat=false, wantsFile=false, initialWeekly=false} = {}) {
    const id = item?.id || crypto.randomUUID();
    const saved = await openDialog((box,done) => {
      const form = el("form"), task = el("input"), when = el("input"), file = el("input");
      task.type = file.type = "text";
      task.name = "goal";
      task.required = true;
      task.value = item?.title || text || (path ? tr("Check ","复查 ") + baseName(path) : "");
      task.placeholder = tr("What should I follow up on?", "需要我跟进什么？");
      task.readOnly = !!item;
      file.name = "source";
      file.value = path;
      file.placeholder = tr("A file in this conversation, optional","本次对话中的文件，可选");
      when.type = "datetime-local";
      when.name = "when";
      when.required = true;
      when.value = local(date);
      const heading = item ? reschedule() : newTitle();
      box.setAttribute("aria-label",heading);
      form.append(el("h2","",heading), field(tr("Goal","目标"),task));
      if (session && !item) form.append(field(tr("File to compare","对比文件"),file));
      const version = el("p","follow-version raw");
      const scope = el("p","follow-scope"), hint = el("p","follow-problem");
      hint.setAttribute("role","alert");
      const actions = el("div","row");
      const submit = el("button","btn ink");
      const presets = el("div","follow-actions");
      presets.append(btn(tr("In one hour","一小时后"),()=>when.value=local(new Date(Date.now()+3600000)),"chip"),
        btn(tr("Tomorrow at 9","明早九点"),()=>when.value=local(tomorrow()),"chip"));
      if (fromChat) actions.append(btn(tr("Send as message","作为消息发送"),()=>done("send"),"quiet"));
      actions.append(btn(tr("Cancel","取消"),()=>done(false)),submit);
      const options=responseOptions();
      const recurrence=weekly.plan(form,item,when,initialWeekly);
      form.append(version,field(tr("Local time","本地时间"),when),presets,recurrence.root,options.root,scope,hint,actions);
      let snap = null, checking = 0;
      const explain = () => {
        const watch = item ? item.path : file.value.trim();
        options.show(recurrence.value() ? null : snap,when.value);
        scope.textContent = (watch ? tr("Read this file only. Notify me if it changes or cannot be checked.",
          "只读取这份文件。有变化或检查失败时通知我。") : tr("Remind me in Jeeves. No files will be read.",
          "在 Jeeves 内提醒我，不读取文件。")) + " " +
          tr("Runs while the local service is on. Missed checks run on restart.","本机服务运行时检查，错过的检查会在重启后补做。");
        if (!watch && wantsFile) scope.textContent=tr("Reminder only. Select a file in a conversation to check for changes.",
          "当前只能设置提醒。跟进文件变化需要在对话中选择文件。");
        if (item?.options?.response) scope.textContent+=" "+tr("Approved actions expire ","已授权动作截止于 ")+time(item.options.response.expires_at);
        submit.textContent = item ? reschedule() : watch && !snap ? tr("Review version","核对版本") : !watch && wantsFile ?
          tr("Reminder only","仅设置提醒") : tr("Schedule","确认跟进");
      };
      const inspect = async () => {
        const raw = file.value.trim(), seq = ++checking;
        if (!raw || !session || item) return;
        submit.disabled = true;
        try {
          const result = await api(endpoint,{action:"inspect",session,path:raw});
          if (seq !== checking) return;
          snap = result;
          file.value = result.path;
          version.textContent = result.path + "  ·  SHA-256 " + result.version.slice(0,12);
          version.title = result.version;
          hint.textContent = "";
        } catch (err) {
          if (seq === checking) hint.textContent = err.message;
        } finally {
          if (seq === checking) { submit.disabled = false; explain(); }
        }
      };
      when.addEventListener("input",explain);
      options.root.addEventListener("change",explain);
      recurrence.root.addEventListener("change",()=>{options.reset();explain();});
      presets.addEventListener("click",explain);
      file.addEventListener("input",()=>{
        options.reset();
        ++checking;
        version.textContent = hint.textContent = "";
        snap = null;
        submit.disabled = false;
        explain();
      });
      explain();
      box.append(form);
      if (path) void inspect();
      form.addEventListener("submit",async event => {
        event.preventDefault();
        if (submit.disabled) return;
        if (!item && file.value.trim() && !snap) return inspect();
        const instant = new Date(when.value);
        if (!Number.isFinite(+instant) || local(instant)!==when.value) {
          hint.textContent = tr("Check the local time.","请检查本地时间。");
          return;
        }
        const due_at = Math.floor(+instant/60000);
        submit.disabled = true;
        try {
          if (item) await edit(item,"reschedule",{due_at});
          else await save({action:"create",id,session,title:task.value.trim(),due_at,
            options:recurrence.value() ? {weekly:recurrence.value()} : options.value(snap,due_at),
            ...(snap && {path:snap.path,version:snap.version})});
          done(true);
        } catch (err) {
          if (snap) { snap=null; options.reset(); version.textContent=""; explain(); }
          hint.textContent=err.message;
        } finally { submit.disabled = false; }
      });
    },"follow-form");
    if (saved===true) { show(id); toast(tr("Follow-up scheduled","已安排跟进")); }
    return saved;
  }

  function listing(root) {
    weekly.listing(root);
    const taskSection = el("section");
    taskSection.append(el("h3","",tr("Tasks","事项")));
    for (const task of tasks) {
      const row = btn("",()=>showTask(task.goal.id),"follow-row");
      row.append(icon("checkCircle"),el("b","raw",task.goal.text),icon("chev"));
      taskSection.append(row);
    }
    taskSection.append(btn(tr("New task","新建事项"),createTask));
    root.append(taskSection);
    if (!data.items.length) {
      root.append(panelEmpty("clock",tr("Keep track of what happens next","把下一步交给 Jeeves"),
        tr("Set a reminder here, or choose Check later in a file preview.","在这里设置提醒，或在文件预览中选择“稍后检查”。"),
        btn(newTitle(),()=>schedule(),"btn ink")));
      return;
    }
    groups().forEach((label,index)=>{
      const list = data.items.filter(w=>group(w)===index);
      if (!list.length) return;
      list.sort((a,b)=>index===2 ? a.due_at-b.due_at : (b.checks.at(-1)?.at||b.due_at)-(a.checks.at(-1)?.at||a.due_at));
      const section = el("section");
      section.append(el("h3","",label));
      for (const item of list) {
        const row = btn("",()=>show(item.id),"follow-row");
        row.dataset.id = item.id;
        const details = el("span");
        details.append(el("b","raw",item.title),el("small","",item.unread && !item.result && !item.simulation && !needs(item) ?
          describe(item.checks.findLast(c=>c.notice)?.finding) : status(item)));
        row.append(icon(index===0 ? "stop" : index===1 ? "inbox" : index===2 ? "clock" : "checkCircle"),
          details, icon("chev"));
        section.append(row);
      }
      root.append(section);
    });
  }
  async function refreshTasks() {
    const serial = ++taskSerial;
    try {
      const next = await api("/api/tasks");
      if (serial !== taskSerial) return;
      const unchanged = !taskError && JSON.stringify(tasks) === JSON.stringify(next.tasks);
      tasks = next.tasks;
      taskError = "";
      if (unchanged) return;
    } catch (err) {
      if (serial !== taskSerial) return;
      taskError = err.message;
    }
    if (view.drawer === "follow" && !selected) draw(true);
  }
  async function saveTask(body) {
    ++taskSerial;
    const task = await api("/api/tasks",body);
    ++taskSerial;
    tasks = [...tasks.filter(item=>item.goal.id!==task.goal.id),task];
    taskError = "";
    return task;
  }
  async function createTask() {
    const id = "task-"+crypto.randomUUID();
    const session = view.session || null;
    const saved = await openDialog((box,done)=>{
      const form = el("form"), name = el("input"), error = el("p","follow-problem");
      name.required = true;
      name.name = "task_title";
      name.maxLength = 2000;
      const controls = el("div","row");
      const submit = el("button","btn ink",tr("Create","创建"));
      submit.type = "submit";
      controls.append(btn(tr("Cancel","取消"),()=>done(false)),submit);
      form.append(field(tr("Goal","目标"),name),error,controls);
      box.append(el("h2","",tr("New task","新建事项")),form);
      form.addEventListener("submit",async event=>{
        event.preventDefault();
        submit.disabled = true;
        error.textContent = "";
        try {
          await saveTask({action:"create",id,title:name.value,session});
          done(true);
        } catch (err) {
          error.textContent = err.message;
        } finally {
          submit.disabled = false;
        }
      });
    },"follow-form");
    if (saved) showTask(id);
  }
  async function linkTask(task,kind,id) {
    await saveTask({action:"link",id:task.goal.id,link:{kind,id}});
    await refresh();
    if (view.drawer === "follow" && selectedTask === task.goal.id) draw(true);
  }
  function taskDetail(root,task) {
    root.append(el("h2","raw",task.goal.text));
    if (task.sessions.length) root.append(el("h3","",tr("Conversations","关联对话")));
    for (const session of task.sessions) {
      if (!session.available) {
        root.append(el("p","raw",tr("Unavailable conversation · ","对话已不可用 · ")+session.id));
        continue;
      }
      const row = btn("",async ()=>{
        if (view.session!==session.id && !await openSession(session.id)) return;
        closeDrawer();
        input.focus();
      },"follow-row");
      const info = el("span");
      info.append(el("b","raw",session.title),el("small","raw",session.workspace));
      row.append(icon("inbox"),info,icon("chev"));
      root.append(row);
    }
    if (view.session && !task.sessions.some(item=>item.id===view.session)) {
      root.append(btn(tr("Link current conversation","关联当前对话"),()=>linkTask(task,"session",view.session)));
    }
    if (task.follow_ups.length) root.append(el("h3","",tr("Linked follow-ups","关联跟进")));
    for (const id of task.follow_ups) {
      const item = data.items.find(item=>item.id===id);
      if (item) {
        const row = btn("",()=>show(id),"follow-row");
        const info = el("span");
        info.append(el("b","raw",item.title),el("small","",status(item)));
        row.append(icon("clock"),info,icon("chev"));
        root.append(row);
      }
    }
    const unlinked = data.items.filter(item=>!item.task && !task.follow_ups.includes(item.id));
    if (unlinked.length) {
      const picker = el("select"), placeholder = el("option","",tr("Choose a follow-up","选择一项跟进"));
      placeholder.value = "";
      picker.append(placeholder);
      for (const item of unlinked) {
        const option = el("option","",item.title);
        option.value = item.id;
        picker.append(option);
      }
      const link = btn(tr("Link follow-up","关联跟进"),()=>linkTask(task,"follow_up",picker.value));
      link.disabled = true;
      picker.addEventListener("change",()=>{link.disabled = !picker.value;});
      const actions = el("div","follow-actions");
      actions.append(link);
      root.append(field(tr("Existing follow-up","已有跟进"),picker),actions);
    }
  }
  async function candidate(item) {
    const artifact=await api(endpoint,{action:"artifact",id:item.id});
    const latest=await api(endpoint,{action:"inspect",session:item.session,path:item.path}).catch(()=>null);
    await openDialog((box,done)=>{
      box.append(el("h2","",tr("Review candidate","审阅候选稿")),
        el("p","raw",item.path+" · "+artifact.version.slice(0,12)));
      if (latest?.version!==artifact.source) box.append(el("p","follow-problem",
        tr("The original has changed or cannot be read. Recheck before using.","原文件已变化或无法读取，请重新检查后再使用。")));
      box.append(el("pre","raw follow-candidate",artifact.content));
      const row=el("div","row");
      row.append(btn(tr("Copy text","复制全文"),async ()=>{
        await navigator.clipboard.writeText(artifact.content);
        toast(tr("Copied","已复制"));
      }),btn(tr("Close","关闭"),()=>done(true),"btn ink"));
      box.append(row);
    },"follow-form");
  }
  function responseDetails(root,item) {
    const plan=item.options?.response, result=item.result;
    if (item.options?.on_change) root.append(el("small","",tr("First change or deadline","首次变化触发，到期补查")));
    if (!plan) return;
    root.append(el("h3","",tr("Authorized on change","变化后允许的操作")),
      el("small","",tr("Expires ","授权截止于 ")+time(plan.expires_at)));
    if (plan.verify) root.append(el("pre","raw follow-candidate",plan.verify));
    if (plan.draft) {
      root.append(el("p","raw",plan.draft.instruction));
      if (plan.draft.destination) root.append(el("small","raw",plan.draft.destination));
    }
    if (!result) return;
    if (result.original_exit!=null) root.append(el("small","",tr("Original exit code ","原件检查退出码 ")+result.original_exit));
    if (result.draft_exit!=null) root.append(el("small","",tr("Candidate exit code ","候选稿检查退出码 ")+result.draft_exit));
    if (result.requests) root.append(el("small","",tr("Model requests admitted ","已准入模型请求 ")+result.requests+" · "+
      (result.input_tokens??"?")+" / "+(result.output_tokens??"?")+tr(" input / output tokens"," 输入 / 输出 tokens")));
    if (result.error) root.append(el("p","follow-problem",result.error));
    if (result.artifact) root.append(btn(tr("Review candidate","审阅候选稿"),()=>candidate(item),"btn ink"));
  }
  function detail(root,item) {
    const actions = el("div","follow-actions");
    root.append(el("h2","raw",item.title),el("p","follow-status",status(item)));
    if (item.path) {
      root.append(el("p","raw",item.path), el("p","follow-version",tr("Version on record","记录对应版本")+"  ·  "+item.baseline.slice(0,12)));
    }
    if (item.session) actions.append(btn(tr("Open conversation","回到对话"),async ()=>{
      if (view.session!==item.session && !await openSession(item.session)) return;
      closeDrawer();
      input.focus();
    },"btn ink"));
    if (item.session && item.path && item.checks.length && !pending(item)) actions.append(btn(
      tr("Continue with current file","按新版本继续"),async ()=>{
        if (view.session!==item.session && !await openSession(item.session)) return;
        const latest=await api(endpoint,{action:"inspect",session:item.session,path:item.path});
        if (view.session!==item.session) return;
        closeDrawer();
        if (input.value.trim()) {toast(tr("Existing draft kept","已保留现有输入"));input.focus();return;}
        setInput(tr("Review the current file ","请按当前版本重新核对 ")+item.path+" ("+latest.version.slice(0,12)+").\n"+
          tr("Previous goal: ","原目标为 ")+item.title);
        grow();
      }));
    if (item.path) actions.append(btn(tr("Check current version","查看当前版本"),async ()=>{
      const latest = await api(endpoint,{action:"inspect",session:item.session,path:item.path});
      if (!root.isConnected) return;
      if (latest.version!==item.baseline) root.querySelector(".follow-status").textContent=
        tr("File changed · past checks only cover the recorded version","文件已变化，原检查只适用于记录中的版本");
      root.querySelector(".follow-version").textContent =
        tr("On record","记录版本")+" "+item.baseline.slice(0,12)+"\n"+tr("Now","当前")+" "+latest.version.slice(0,12);
    }));
    if (item.unread && !pending(item)) actions.append(btn(tr("Mark read","标为已读"),()=>edit(item,"seen",{through:item.checks.length})));
    root.append(actions);
    if (item.active && !item.simulation && item.status!=="Revoked") {
      const controls = el("div","follow-actions");
      if (item.status==="Waiting") controls.append(btn(tr("Pause","暂停"),()=>edit(item,"pause")));
      if (!pending(item)) controls.append(btn(item.status==="Paused" ? tr("Resume","恢复跟进") : reschedule(),()=>
        schedule({item,date:item.due_at>data.now ? new Date(item.due_at*60000) : tomorrow()})));
      controls.append(btn(tr("Cancel follow-up","撤销跟进"),async ()=>{
        if (await confirmDialog(tr("Cancel this follow-up?","撤销这项跟进？"),item.title,tr("Cancel follow-up","撤销跟进"),
          {danger:true})) await edit(item,"revoke");
      },"btn danger"));
      root.append(controls);
    }
    responseDetails(root,item);
    simulation.detail(root,item);
    if (item.checks.length) root.append(el("h3","",tr("Check history","检查记录")));
    for (const check of item.checks.slice().reverse()) {
      const line = el("div","follow-check");
      const reason=check.arrival ? tr("At simulated arrival · ","模拟到达时 · ") : "";
      line.append(el("b","",reason+describe(check.finding)),el("time","",time(check.at)));
      if (check.at>check.due_at) line.append(el("small","",tr("Scheduled for ","原定 ")+time(check.due_at)));
      if (check.before) line.append(el("code","",check.before.slice(0,12)+" → "+(check.observed?.slice(0,12)||"?")));
      root.append(line);
    }
    weekly.detail(root,item);
  }
  function draw(keepPosition=false) {
    const scroll = $("drawer-body").scrollTop;
    const item = data.items.find(i=>i.id===selected);
    const task = tasks.find(item=>item.goal.id===selectedTask);
    const root = el("div","follow-view");
    const tools = [previewIcon("refresh",tr("Refresh","刷新"),()=>Promise.all([refresh(),refreshTasks()]))];
    if (!item && !task) tools.unshift(previewIcon("plus",newTitle(),()=>schedule()));
    if (problem) root.append(el("p","follow-problem",problem));
    if (!item && taskError) root.append(el("p","follow-problem",taskError));
    if (item) {
      root.append(btn("‹  "+back(),()=>show(),"quiet"));
      detail(root,item);
    } else if (task) {
      root.append(btn("‹  "+back(),()=>show(),"quiet"));
      taskDetail(root,task);
    } else listing(root);
    openDrawer("follow",title(),tools,[root]);
    if (keepPosition) $("drawer-body").scrollTop=scroll;
  }
  function show(id=null) {
    selected=id;
    selectedTask=null;
    draw();
    void refresh();
    if (!id) void refreshTasks();
  }
  function showTask(id) {
    selected=null;
    selectedTask=id;
    draw();
    void refreshTasks();
  }
  const shared={tr,btn,field,choice,time,local,save,edit,show,data:()=>data,refresh};
  const weekly=window.jeevesWeekly(shared);
  const simulation=window.jeevesSimulation(shared);
  nav.addEventListener("click",()=>show());
  new MutationObserver(()=>{navigation();if (view.drawer==="follow") draw(true);})
    .observe(document.documentElement,{attributeFilter:["lang"]});
  window.jeevesFollow = {
    enabled:()=>data.enabled, summary, review, propose:text=>data.enabled && proposal(text),
    fileButton:tab=>previewIcon("clock",tr("Check later","稍后检查"),()=>schedule({session:tab.sid,path:tab.path}))
  };
  void refresh();
  setInterval(()=>{ if (!document.hidden) void refresh(); }, 5000);
  document.addEventListener("visibilitychange",()=>{if(!document.hidden) void refresh();});
})();
