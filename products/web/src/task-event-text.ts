import type { TaskEventView } from "./ui/types";
import type { UiTranslator } from "./ui/translate";

/** Localize only the known event vocabulary; historic/unrecognized events keep their evidence. */
export function taskEventText(event: TaskEventView, t: UiTranslator) {
  const labels: Record<string, string> = {
    verify: t("验收"),
    self_check: t("交付前自查"),
    goal_draft_answered: t("完成标准已回复"),
    budget: t("预算用完"),
    contradiction: t("发现矛盾"),
    job_finished: t("后台作业结束"),
    run_started: t("本次执行开始"),
    run_finished: t("本次执行结束"),
    run_state_changed: t("状态"),
    approval_requested: t("请求确认"),
    approval_decided: t("确认结果"),
    git_checkpoint: t("Git 检查点"),
  };
  const kind = event.kind === "run_finished" && ["waiting", "running", "suspended"].includes(event.detail ?? "")
    ? "run_state_changed" : event.kind;
  const known = Object.hasOwn(labels, kind);
  const label = known ? labels[kind]! : kind;
  let detail = event.detail;
  if ((kind === "run_finished" || kind === "run_state_changed") && detail) {
    const states: Record<string, string> = {
      running: t("运行中"),
      completed: t("本次执行完成"),
      waiting: t("等待人工处理"),
      suspended: t("已暂停"),
      failed: t("执行失败"),
      cancelled: t("已取消"),
    };
    if (Object.hasOwn(states, detail)) detail = states[detail]!;
  }
  if (event.kind === "approval_decided" && detail) {
    const match = /^([^·]+) · (approved|denied|timeout|voided) · (.*)$/s.exec(detail);
    if (match) {
      detail = [match[1], approvalOutcome(match[2]!, t), match[3]].filter(Boolean).join(" · ");
    }
  }
  return { label, detail, known };
}

export function approvalOutcome(outcome: string, t: UiTranslator): string {
  switch (outcome) {
    case "approved": return t("已允许");
    case "denied": return t("已拒绝");
    case "timeout": return t("已超时");
    case "voided": return t("确认已失效");
    default: return outcome;
  }
}
