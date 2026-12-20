// A follow-up owns its approved snapshot. Show the exact version being chosen,
// even if a second client publishes an update while this dialog is open.
"use strict";
window.jeevesWeekly = ({tr,btn,field,choice,time,local,save,edit,show,data,refresh}) => {
  const actions = (...buttons) => {
    const row=el("div","follow-actions");
    row.append(...buttons);
    return row;
  };
  const note = text=>el("small","",text);
  const summary = skill=>"v"+skill.version+" · "+skill.message+" · "+
    (skill.requires.length ? tr("Scope ","范围 ")+skill.requires.join(", ") : tr("No extra scope","无额外范围"));
  const mode = follow=>follow==="Live" ? tr("Follow updates","跟随更新") : tr("Pinned version","固定版本");
  const repeat = ()=>tr("Repeat weekly","每周重复");
  const settingsTitle = ()=>tr("Follow-up settings","跟进设置");
  const statsTitle = ()=>tr("Statistics","统计");
  const pref = (state,key,value)=>({action:"preference",key,revision:state.preferences?.[key]?.revision||0,value});

  function plan(form,item,when,initialWeekly) {
    const root=el("div","follow-options");
    if (item) {
      if (item.weekly) root.append(note(repeat()+" · "+mode(item.weekly.follow)+" · "+summary(item.weekly.approved)));
      return {root,value:()=>item.weekly ? {} : null};
    }
    const {skills={}}=data();
    const weekly=choice("weekly",repeat()), live=choice("live",tr("Follow updates within this scope","在当前范围内跟随更新"));
    weekly.control.checked=!!initialWeekly;
    const select=el("select"), description=note(""), options=el("div");
    select.name="skill";
    select.append(new Option(tr("Use the goal as written","沿用当前目标"),""));
    for (const [name,skill] of Object.entries(skills)) select.append(new Option(name+" · v"+skill.version,name));
    if (select.options.length>1) options.append(field(tr("Weekly skill","每周技能"),select));
    options.append(description,live.line,note(tr(
      "Every seven days until cancelled. Reminders or file comparisons only. No model or shell runs.",
      "从所选时间起每七天一次，直至撤销。仅提醒或对比文件，不调用模型或运行命令。")));
    root.append(weekly.line,options);
    function update() {
      options.hidden=!weekly.control.checked;
      const skill=skills[select.value];
      description.hidden=live.line.hidden=!skill;
      description.textContent=skill ? summary(skill) : "";
    }
    // Native change events bubble to the scheduling form, including changes
    // made with a keyboard. Never opt into updates for a different skill.
    select.addEventListener("change",()=>live.control.checked=false);
    root.addEventListener("change",update);
    update();
    return {root,value:()=>{
      if (!weekly.control.checked) return null;
      const name=select.value;
      return name ? {name,version:skills[name].version,follow:live.control.checked ? "Live" : "Pinned"} : {};
    }};
  }

  function listing(root) {
    const state=data();
    root.append(actions(btn(settingsTitle(),()=>settings()),btn(statsTitle(),()=>settings("stats"))));
    if (!state.conflicts?.length) return;
    const section=el("section","follow-conflicts");
    section.append(el("h3","",tr("Overlapping follow-ups","跟进时间冲突")));
    const items=new Map(state.items.map(item=>[item.id,item]));
    for (const {ids,at} of state.conflicts) {
      const list=ids.map(id=>items.get(id)).filter(Boolean);
      if (list.length<2) continue;
      section.append(el("b","",time(at)),note(list[0].path ?
        tr("Same file. Open a follow-up to reschedule.","同一文件将在此时重复检查，打开一项即可改期。")+" "+list[0].path :
        tr("Same reminder. Open a follow-up to reschedule.","同一时间有相同提醒，打开一项即可改期。")));
      list.forEach(item=>section.append(actions(btn(item.title,()=>show(item.id)),
        btn(tr("Dismiss this time","本次忽略"),()=>edit(item,"dismiss",{due_at:item.due_at}),"quiet"))));
    }
    section.append(btn(tr("Turn off conflict suggestions","关闭冲突提示"),()=>save(pref(state,"conflicts","off")),"quiet"));
    root.append(section);
  }

  function detail(root,item) {
    const lines=root.querySelectorAll(".follow-check");
    if (item.weekly) {
      const {approved,name,follow}=item.weekly, latest=name && data().skills?.[name];
      const section=el("section","follow-weekly");
      section.append(el("h3","",[repeat(),name,mode(follow)].filter(Boolean).join(" · ")),
        note(tr("Approved ","已批准 ")+summary(approved)));
      if (latest && latest.version!==approved.version) {
        section.append(note(tr("Latest ","最新 ")+summary(latest)));
        if (item.status==="NeedsApproval") section.append(
          el("p","follow-problem",tr("The scope changed. Checks are on hold until you approve the new version.",
            "新版所需范围扩大，检查已暂停。请核对后再批准。")),
          actions(btn(tr("Approve v","批准 v")+latest.version,()=>edit(item,"approve",{version:latest.version}),"btn ink")));
      }
      if (item.next_check!=null && item.next_check!==item.due_at)
        section.append(note(tr("Originally due ","原定 ")+time(item.due_at)+tr(" · Next check "," · 实际安排 ")+time(item.next_check)));
      root.insertBefore(section,lines[0]?.previousElementSibling||null);
    }
    if (["queued","running"].includes(item.result?.outcome)) return;
    // History is displayed newest first. The server indexes the original order.
    lines.forEach((line,i)=>{
      const index=item.checks.length-1-i, check=item.checks[index];
      const labels={missed:tr("Missed alert","漏报"),unnecessary:tr("Unnecessary alert","多余打扰")};
      const mark=value=>edit(item,"feedback",{index,value});
      if (check.skill_version!=null) line.append(note("v"+check.skill_version+" · "+check.message));
      if (check.merged) line.append(note(tr("Additional weeks merged · ","合并的额外周数 · ")+check.merged));
      const row=actions();
      if (check.feedback) row.append(note(labels[check.feedback]),btn(tr("Undo feedback","撤回反馈"),()=>mark(null),"quiet"));
      else {
        row.append(btn(labels.missed,()=>mark("missed"),"chip"));
        if (check.notice) row.append(btn(labels.unnecessary,()=>mark("unnecessary"),"chip"));
      }
      line.append(row);
    });
  }

  function control(name,type="text",value="") {
    return Object.assign(el("input"),{name,type,value});
  }
  const codeField = name=>Object.assign(control(name),{required:true,pattern:"[A-Za-z0-9\\-]+",
    placeholder:tr("Letters, numbers and hyphens","英文字母、数字、短横线")});
  const pad=n=>String(n).padStart(2,"0");
  const clock=m=>pad(Math.floor(m/60))+":"+pad(m%60);
  function policy(box,state,commit) {
    const {quiet,vacation_until,utc_offset}=state.policy||{};
    const zone=-new Date().getTimezoneOffset();
    // Changing the saved offset rebases weekly schedules. A first visit to
    // quiet hours must preserve any plans made before the first policy edit.
    const keepOffset=state.policy_revision || state.items.some(w=>w.weekly && w.active);
    const offset=control("utc_offset","number",keepOffset ? utc_offset : zone);
    Object.assign(offset,{min:-840,max:840,required:true});
    const start=control("quiet_start","time",quiet ? clock(quiet[0]) : "");
    const end=control("quiet_end","time",quiet ? clock(quiet[1]) : "");
    const vacation=control("vacation_until","datetime-local",vacation_until>state.now ? local(new Date(vacation_until*60000)) : "");
    box.append(el("p","",tr("Quiet hours use the UTC offset below. Checks wait until quiet hours and vacations end. Clear both times to turn quiet hours off.",
      "免打扰按下方 UTC 时差计算。免打扰和休假期间会推迟检查。清空起止时间即可关闭免打扰。")),
      field(tr("Quiet hours start","免打扰开始"),start),field(tr("Quiet hours end","免打扰结束"),end),
      field(tr("Vacation until · local time","休假至 · 本机时间"),vacation),
      field(tr("Fixed UTC offset in minutes","与 UTC 的固定时差（分钟）"),offset),
      el("p","",tr("Changing the offset shifts weekly checks to keep their local time. This device uses ",
        "更改时差会调整每周检查，保持原定的当地钟点。当前设备时差为 ")+zone+tr(" minutes."," 分钟。")));
    commit(tr("Save schedule","保存时间设置"),()=>{
      if (!!start.value!==!!end.value || (start.value && start.value===end.value))
        throw Error(tr("Choose two different times or clear both.","请选择不同的起止时间，或同时清空。"));
      const date=new Date(vacation.value);
      if (vacation.value && (!Number.isFinite(+date) || local(date)!==vacation.value))
        throw Error(tr("Check the end of your vacation.","请检查休假结束时间。"));
      return {action:"policy",revision:state.policy_revision||0,policy:{utc_offset:offset.valueAsNumber,
        quiet:start.value ? [start.valueAsNumber/60000,end.valueAsNumber/60000] : null,
        vacation_until:vacation.value ? +date/60000 : null}};
    });
  }

  function preferences(box,state,commit) {
    const {preferences={}}=state, off=preferences.conflicts?.value==="off";
    const name=codeField("preference"), content=control("value");
    content.required=true;
    box.append(actions(commit(off ? tr("Turn on conflict suggestions","开启冲突提示") : tr("Turn off conflict suggestions","关闭冲突提示"),
      ()=>pref(state,"conflicts",off ? null : "off"),true)));
    for (const [key,p] of Object.entries(preferences)) {
      if (p.value==null || key==="conflicts") continue;
      box.append(el("b","raw",key+" · "+p.value),el("p","raw",p.source+" · v"+p.revision),
        actions(btn(tr("Edit","更正"),()=>{ name.value=key; content.value=p.value; content.focus(); }),
          commit(tr("Forget","遗忘"),()=>pref(state,key,null),true)));
    }
    box.append(el("p","",tr("These local notes grant no permissions.","偏好仅保存在本机，不会授权任何操作。")),
      field(tr("Preference name","偏好名称"),name),field(tr("Value","偏好内容"),content));
    commit(tr("Save preference","保存偏好"),()=>{
      if (name.value==="conflicts") throw Error(tr("Use the conflict switch above.","请使用上方的冲突提示开关。"));
      return pref(state,name.value,content.value.trim());
    });
  }

  function skills(box,state,commit) {
    const name=codeField("skill_name"), message=control("message"), tags=control("requires");
    message.required=true;
    const version=control("version","number",1);
    Object.assign(version,{min:1,required:true});
    box.append(el("p","",tr("A weekly skill is a reminder template. Scope labels let Jeeves pause updates for approval. They grant no access.",
      "每周技能是一份提醒模板。新版本增加范围标签时需再次批准，标签本身不授予权限。")));
    for (const [key,s] of Object.entries(state.skills||{})) {
      box.append(el("p","raw",key+" · "+summary(s)),btn(tr("New version","发布新版"),()=>{
        name.value=key; version.value=s.version+1; message.value=s.message; tags.value=s.requires.join(", "); message.focus();
      },"chip"));
    }
    box.append(field(tr("Skill name","技能名称"),name),field(tr("Version","版本号"),version),
      field(tr("Reminder text","提醒内容"),message),field(tr("Scope labels · optional, comma-separated","范围标签 · 选填，用逗号分隔"),tags));
    commit(tr("Publish locally","在本机发布"),()=>({action:"publish",name:name.value,skill:{version:version.valueAsNumber,
      message:message.value.trim(),requires:tags.value.split(/[,，]/).map(s=>s.trim()).filter(Boolean)}}));
  }

  function stats(box,state) {
    const labels={checks:tr("Checks","检查"),notices:tr("Notices","提醒"),late:tr("Late","迟到"),
      overdue:tr("Overdue","待补查"),merged:tr("Merged","合并"),unavailable:tr("Unavailable","无法检查"),
      unknown:tr("Unknown outcomes","结果待核实"),missed:tr("Missed alerts","漏报"),unnecessary:tr("Unnecessary alerts","多余打扰")};
    for (const [key,label] of Object.entries(labels)) box.append(el("p","",label+" · "+(state.metrics?.[key]||0)));
    box.append(el("p","follow-scope",tr("Late checks include delays for quiet hours and vacations. Missed and unnecessary alerts come from your feedback in check history.",
      "迟到包括免打扰和休假导致的延后。漏报和多余打扰来自你在检查记录中的反馈。")));
  }

  function settings(first="policy") {
    return openDialog((box,done)=>{
      box.setAttribute("aria-label",settingsTitle());
      const tabs={policy:[tr("Schedule","时间"),policy],preferences:[tr("Preferences","偏好"),preferences],
        skills:[tr("Weekly skills","每周技能"),skills],stats:[statsTitle(),stats]};
      const nav=actions(), pane=el("div"), buttons={};
      box.append(el("h2","",settingsTitle()),nav,pane,actions(btn(tr("Close","关闭"),()=>done(true))));
      function render(tab,saved=false) {
        // Keep the revision associated with what the user saw. Refreshing
        // another window must never make a stale form overwrite a newer edit.
        const state=data(), form=el("form"), status=el("p","",saved ? tr("Saved","已保存") : "");
        status.setAttribute("role","status");
        pane.replaceChildren(status,form);
        for (const [key,b] of Object.entries(buttons)) {
          b.classList.toggle("ink",key===tab);
          b.setAttribute("aria-pressed",String(key===tab));
        }
        let busy=false;
        async function submit(request) {
          if (busy) return;
          busy=true;
          try {
            await save(request());
            if (form.isConnected) render(tab,true);
          } catch (err) {
            status.className="follow-problem";
            status.textContent=err.message;
            status.append(btn(tr("Reload","重新加载"),async()=>{await refresh(); if (form.isConnected) render(tab);},"quiet"));
            status.scrollIntoView({block:"nearest"});
          } finally { busy=false; }
        }
        function commit(label,request,inline=false) {
          if (inline) return btn(label,()=>submit(request));
          form.append(actions(el("button","btn ink",label)));
          form.addEventListener("submit",e=>{e.preventDefault(); void submit(request);});
        }
        tabs[tab][1](form,state,commit);
      }
      for (const [key,[title]] of Object.entries(tabs)) {
        buttons[key]=btn(title,()=>render(key));
        nav.append(buttons[key]);
      }
      render(first);
    },"follow-form");
  }
  return {plan,listing,detail,settings};
};
