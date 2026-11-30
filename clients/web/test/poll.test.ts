import assert from "node:assert/strict";
import { test } from "node:test";
import { reconnectDelay, whileVisible } from "../src/poll.ts";

test("reconnects back off from 3s and stop growing at a minute", () => {
  assert.deepEqual([1, 2, 3, 4, 5, 6, 10].map(reconnectDelay), [3000, 6000, 12000, 24000, 48000, 60000, 60000]);
});

test("a hidden page skips its polls and catches up once when shown", (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const listeners = new Set<() => void>();
  const doc = {
    visibilityState: "visible" as DocumentVisibilityState,
    addEventListener: (_: "visibilitychange", listener: () => void) => listeners.add(listener),
    removeEventListener: (_: "visibilitychange", listener: () => void) => listeners.delete(listener),
  };
  const show = (state: DocumentVisibilityState): void => {
    doc.visibilityState = state;
    for (const listener of listeners) listener();
  };
  let runs = 0;
  const stop = whileVisible(1000, () => runs++, doc);
  t.mock.timers.tick(2000);
  assert.equal(runs, 2);
  show("hidden");
  t.mock.timers.tick(5000);
  assert.equal(runs, 2, "no polling while hidden");
  show("visible");
  assert.equal(runs, 3, "one catch-up on return");
  show("hidden");
  show("visible");
  assert.equal(runs, 3, "no catch-up when no tick was missed");
  stop();
  t.mock.timers.tick(5000);
  assert.equal(runs, 3);
  assert.equal(listeners.size, 0);
});
