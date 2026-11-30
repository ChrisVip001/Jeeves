/** Wait before reconnecting the event stream after `failures` attempts in a row: 3s, doubling, capped at 60s. */
export function reconnectDelay(failures: number): number {
  return Math.min(3000 * 2 ** Math.max(0, failures - 1), 60_000);
}

interface VisibilitySource {
  readonly visibilityState: DocumentVisibilityState;
  addEventListener(type: "visibilitychange", listener: () => void): void;
  removeEventListener(type: "visibilitychange", listener: () => void): void;
}

/**
 * Run `work` every `ms` while the page is visible. A hidden tab skips its ticks and catches
 * up once when it is shown again, so background tabs do not keep the Runtime busy.
 */
export function whileVisible(ms: number, work: () => void, doc: VisibilitySource = document): () => void {
  let missed = false;
  const timer = setInterval(() => {
    if (doc.visibilityState === "hidden") missed = true;
    else work();
  }, ms);
  const onChange = (): void => {
    if (doc.visibilityState === "visible" && missed) {
      missed = false;
      work();
    }
  };
  doc.addEventListener("visibilitychange", onChange);
  return () => {
    clearInterval(timer);
    doc.removeEventListener("visibilitychange", onChange);
  };
}
