// Simulation is a capability of the selected goal. No real-device controls.
"use strict";
window.jeevesSimulation = ({tr,btn,field,time,local,save,data}) => {
  const label = status => ({
    observe_again:tr("Observe again","需要重新观察"), ready:tr("Awaiting confirmation","等待确认交接"),
    running:tr("In transit","交接进行中"), cancel_requested:tr("Cancellation requested · still moving","已请求取消 · 尚未停下"),
    acknowledged:tr("Cancellation acknowledged · stop unverified","已收到取消请求 · 尚未证实停下"),
    stopped:tr("Stop verified","已核实停止"), delivered:tr("Arrival verified","已核实到达"),
    failed:tr("Handoff failed","交接失败"), withdrawn:tr("Authorization withdrawn","授权已撤回"),
    unknown:tr("Outcome unknown · check the original operation","结果待核实 · 请查询原操作")
  })[status||"unknown"];
  const request=(item,command,extra={})=>save({action:"simulate",id:item.id,revision:item.revision,
    command,operation:item.simulation?.operation,...extra});
  const title=()=>tr("Simulated handoff","模拟交接");
  const create=item=>openDialog((box,done)=>{
    const form=el("form"),parcel=el("input"),destination=el("input"),end=el("input");
    parcel.name="parcel";
    destination.name="destination";
    end.type="datetime-local";
    end.name="expires";
    end.value=local(new Date(Date.now()+3600000));
    parcel.required=destination.required=end.required=true;
    const hint=el("p","follow-problem"),row=el("div","row"),submit=el("button","btn ink",tr("Observe","观察现场"));
    row.append(btn(tr("Cancel","取消"),()=>done(false)),submit);
    form.append(el("h2","",title()),el("p","raw",item.path+" · "+item.baseline.slice(0,12)),
      field(tr("Parcel ID","包裹编号"),parcel),field(tr("Destination","目的地"),destination),
      field(tr("Expires within 24 hours","授权截止时间 · 24 小时内"),end),
      el("p","",tr("Simulation only. Review the scene before confirming. Recheck this file once at verified arrival, while authorized.",
        "仅仿真。观察后需要单独确认交接。核实到达后，在授权期内复查一次这份文件。")),hint,row);
    box.append(form);
    form.addEventListener("submit",async e=>{
      e.preventDefault();
      if (submit.disabled) return;
      submit.disabled=true;
      try {
        const date=new Date(end.value);
        if (local(date)!==end.value) throw Error(tr("Check the local time.","请检查本地时间。"));
        await request(item,"observe",{approval:{version:item.baseline,parcel:parcel.value.trim(),
          destination:destination.value.trim(),expires_unix:+date/1000}});
        done(true);
      } catch (err) {hint.textContent=err.message;}
      finally {submit.disabled=false;}
    });
  },"follow-form");
  function detail(root,item) {
    const plan=item.simulation, report=item.report;
    if (!plan) {
      if (data().device_enabled && item.path && !item.weekly && item.status==="Delivered" && !item.active)
        root.append(btn(tr("Simulate a handoff","模拟交接"),()=>create(item)));
      return;
    }
    const status=report?.status||"unknown",section=el("section","follow-simulation");
    section.append(el("h3","",title()),el("b","raw",plan.parcel+" → "+plan.destination),
      el("p","follow-status",label(status)),el("small","raw",plan.operation),
      el("small","",tr("Expires ","授权截止于 ")+time(plan.expires_unix/60)));
    root.append(section);
    if (!data().device_enabled) {
      section.append(el("p","",tr("Open a workbench with simulation enabled.","请在启用仿真的工作台核对。")));
      return;
    }
    if (report) {
      section.append(el("small","",tr("Submissions ","提交 ")+report.submissions+tr(" · Queries "," · 查询 ")+report.queries));
      if (report.observation) section.append(el("small","raw",tr("Observation ","观察记录 ")+report.observation));
      if (report.receipt) section.append(el("small","raw",tr("Receipt ","回执 ")+report.receipt));
      if (report.failure) section.append(el("p","follow-problem",report.failure));
      if (report.staged) section.append(el("p","",tr("Parcel in staging area","包裹仍在暂存区")));
      if (report.withdrawn) section.append(el("small","",tr("Permission withdrawn","授权已撤回")));
    }
    if (item.simulation_closed) {
      if (status==="delivered") {
        const observed=item.simulation_observed;
        section.append(el("p","",!observed ? tr("Arrival file check unavailable.","到达时未能复查文件。") :
          observed===plan.input_ref ? tr("File version matches. Parcel contents not verified.","文件版本一致，包裹内容未核验。") :
          tr("File version changed. Review before continuing.","文件版本已变化，请重新核对。")),
          el("code","",plan.input_ref.slice(0,12)+" → "+(observed?.slice(0,12)||"?")));
      }
      return;
    }
    const main=el("div","follow-actions"), events=el("details"), buttons=el("div","follow-actions");
    events.append(el("summary","",tr("Simulate events","模拟现场事件")),buttons);
    const add=(command,text,target=main,cls="btn")=>{
      const b=btn(text,async ()=>{
        const extra={};
        if (command==="submit") {
          if (!await confirmDialog(tr("Confirm simulated handoff?","确认模拟交接？"),
            plan.parcel+" → "+plan.destination+" · "+plan.input_ref.slice(0,12),tr("Submit","提交"))) return;
          extra.observation=report.observation;
        }
        await request(item,command,extra);
      },cls);
      b.dataset.command=command;
      target.append(b);
    };
    const authorized=plan.expires_unix>Date.now()/1000 && !report?.withdrawn;
    if (authorized && status==="ready") add("submit",tr("Confirm handoff","确认交接"),main,"btn ink");
    if (authorized && (!report || status==="observe_again")) {
      add("observe",tr("Observe","观察现场"));
      if (report) add("reset_scene",tr("Restore scene","复原现场"),buttons);
    }
    if (status==="unknown") add("reconnect",tr("Reconnect","重新连接"));
    add("query",tr("Query original","查询原操作"));
    if (status==="running") add("cancel",tr("Request cancellation","请求取消"));
    if (status==="cancel_requested") add("acknowledge",tr("Acknowledge request","模拟收到请求"),buttons);
    if (["cancel_requested","acknowledged"].includes(status)) add("stop",tr("Simulate actual stop","模拟实际停止"),buttons);
    if (authorized && status==="running" && report.staged===false) add("stage",tr("Stage parcel","暂存包裹"),buttons);
    if (authorized && ["running","cancel_requested","acknowledged"].includes(status)) {
      add("arrive",tr("Arrive","模拟到达"),buttons);
      add("lose_receipt",tr("Lose arrival receipt","模拟到达回执丢失"),buttons);
    }
    if (authorized && ["ready","running","observe_again"].includes(status)) {
      add("move_parcel",tr("Move parcel","模拟包裹移位"),buttons);
      add("disconnect",tr("Disconnect","模拟断连"),buttons);
    }
    if (!report?.withdrawn) add("withdraw",tr("Withdraw permission","撤回授权"),main,"btn danger");
    section.append(main);
    if (buttons.childElementCount) section.append(events);
  }
  return {detail,label};
};
