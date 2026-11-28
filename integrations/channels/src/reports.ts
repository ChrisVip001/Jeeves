import type { ChannelNotice } from "@jeeves/client";

interface ReportDeps {
  claim(): Promise<ChannelNotice | null>;
  send(notice: ChannelNotice): Promise<string>;
  ack(id: string, remoteId: string): Promise<void>;
  onLog(text: string): void;
}

/** Drain frozen status notices. A lost send acknowledgment leaves the Runtime reservation in place. */
export function taskReporter(deps: ReportDeps): () => Promise<void> {
  let draining: Promise<void> | undefined;
  async function drain(): Promise<void> {
    for (;;) {
      const notice = await deps.claim();
      if (notice === null) return;
      try {
        const remoteId = await deps.send(notice);
        await deps.ack(notice.id, remoteId);
      } catch (error) {
        deps.onLog(`Check channel notice ${notice.id}: ${String(error)}`);
      }
    }
  }
  return () => draining ??= drain()
    .catch((error: unknown) => deps.onLog(`Could not claim channel notices: ${String(error)}`))
    .finally(() => { draining = undefined; });
}
