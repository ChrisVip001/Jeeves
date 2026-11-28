import assert from "node:assert/strict";
import test from "node:test";
import { taskReporter } from "../src/reports.ts";

test("an ambiguous status notice keeps its reservation while a later run has its own send", async () => {
  const notices = ["first", "followup"].map(id => ({id, chatId:"oc", messageId:"om", text:"Done: report"}));
  const sent: string[] = [];
  const ack: string[] = [];
  const logs: string[] = [];
  const deps = {
    claim: async () => notices.shift() ?? null,
    send: async (notice: {id: string}) => {
      sent.push(notice.id);
      if (notice.id === "first") throw new Error("reply lost");
      return "remote-2";
    },
    ack: async (id: string, remote: string) => { ack.push(id, remote); },
    onLog: (message: string) => { logs.push(message); },
  };
  const drain = taskReporter(deps);
  await Promise.all([drain(), drain()]);
  await taskReporter(deps)();
  assert.deepEqual(sent, ["first", "followup"]);
  assert.deepEqual(ack, ["followup", "remote-2"]);
  assert.match(logs[0]!, /first/);
});
