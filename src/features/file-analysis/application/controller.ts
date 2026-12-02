import type { FileId, ScopeId } from "../../discovery/application/contracts";
import {
  failureSchema,
  type Failure,
} from "../../inference/application/contracts";
import { semanticAnalysis, type ImageMode } from "./contracts";
import type { Binding, FileAnalysis, FileProgress } from "./run";

export function needsKey(code?: Failure["code"]) {
  return (
    code === "credentialMissing" ||
    code === "authentication" ||
    code === "invalidCredential" ||
    code === "credentialConfiguration" ||
    code === "credentialStore"
  );
}

interface Submission {
  scope: ScopeId;
  generation?: string;
  retryIds?: FileId[];
  ids: FileId[];
  wholeSource?: boolean;
  freshScan?: boolean;
  imageMode: ImageMode;
  budget: number;
  resetSignal: AbortSignal;
}

interface Observer {
  started(): void;
  stage(stage: "checking" | "running"): void;
  running(ids: FileId[]): void;
  progress(file: FileId, value: FileProgress): void;
  progressBatch?(updates: [FileId, FileProgress][]): void;
  finished(outcome: {
    cancelled: boolean;
    failure?: Failure["code"];
    interrupted?: boolean;
    message: string;
  }): void;
  idle(): void;
  usage?(): void;
}

export function createAnalysisController(analysis: FileAnalysis) {
  let active: (() => void) | undefined;
  return {
    refreshUsage: () => analysis.refreshUsage(),
    cancel() {
      active?.();
    },
    async start(submission: Submission, observer: Observer) {
      if (
        active ||
        submission.resetSignal.aborted ||
        (!submission.ids.length && !submission.wholeSource)
      )
        return;
      const controller = new AbortController();
      const { signal } = controller;
      const ids = [...submission.ids];
      let binding: Binding | undefined;
      let detached: () => void;
      const cancelled = new Promise<void>((resolve) => {
        detached = resolve;
      });
      const abort = () => {
        if (signal.aborted) return;
        controller.abort();
        if (binding)
          void analysis.scheduler.cancel(binding).catch(() => undefined);
        active = undefined;
        observer.finished({ message: "", cancelled: true, interrupted: true });
        observer.idle();
        detached();
      };
      active = abort;
      submission.resetSignal.addEventListener("abort", abort, { once: true });
      observer.started();
      observer.stage("checking");
      async function run() {
        try {
          const scheduler = analysis.scheduler;
          if (!submission.generation) throw "scopeInactive";
          const deadline = Date.now() + 30_000;
          let retryDelay = 150;
          while (!signal.aborted) {
            try {
              binding = await scheduler.start(
                submission.scope,
                submission.generation,
                ids,
                submission.imageMode,
                submission.budget,
                undefined,
                submission.retryIds,
                submission.wholeSource || undefined,
                signal,
                submission.freshScan || undefined,
              );
              break;
            } catch (error) {
              if (signal.aborted) return;
              if (error !== "busy" || Date.now() >= deadline) throw error;
              await new Promise((resolve) => setTimeout(resolve, retryDelay));
              retryDelay = Math.min(retryDelay * 2, 1_000);
            }
          }
          if (!binding) return;
          if (signal.aborted) {
            void scheduler.cancel(binding).catch(() => undefined);
            return;
          }
          let cursor = 0;
          let running = false;
          let failure: Failure["code"] | undefined;
          let updateFailures = 0;
          while (!signal.aborted) {
            const packet = await scheduler
              .updates(binding, cursor)
              .catch((error: unknown) => {
                if (error === "scopeInactive" || ++updateFailures >= 5)
                  throw error;
              });
            if (signal.aborted) return;
            if (!packet) {
              await new Promise((resolve) => setTimeout(resolve, 200));
              continue;
            }
            updateFailures = 0;
            if (packet.usage) {
              analysis.acceptUsage(packet.usage);
              observer.usage?.();
            }
            if (packet.candidates.length && !signal.aborted) {
              await scheduler
                .validate(
                  binding,
                  packet.candidates.map(({ receipt, value }) => ({
                    receipt,
                    accepted: semanticAnalysis.safeParse(value).success,
                  })),
                )
                .catch(() => undefined);
            }
            if (signal.aborted) return;
            if (
              !running &&
              ["running", "draining", "terminal"].includes(packet.phase)
            ) {
              observer.running(ids);
              observer.stage("running");
              running = true;
            }
            const updates: [FileId, FileProgress][] = [];
            const record = (id: FileId, progress: FileProgress) =>
              updates.push([id, progress]);
            for (const row of packet.rows) {
              if (row.sequence <= cursor) continue;
              if (
                (row.state === "succeeded" || row.state === "reused") &&
                row.result
              ) {
                record(row.fileId, {
                  state: "finished",
                  attempt: {
                    dispatch: row.state === "reused" ? "local" : "dispatched",
                    result: row.result,
                    receipt: row.receipt ?? undefined,
                    ...(row.metrics && { metrics: row.metrics }),
                  },
                });
              } else if (row.state === "summarized" && row.result) {
                record(row.fileId, {
                  state: "summarized",
                  summary: row.result.summary,
                });
              } else if (
                row.state === "dispatching" ||
                row.state === "awaitingValidation"
              ) {
                record(row.fileId, { state: "analyzing" });
              } else if (row.state === "cancelled" || row.state === "skipped") {
                if (row.error === "budgetExceeded") failure ??= row.error;
                record(row.fileId, { state: row.state });
              } else if (
                row.state === "excluded" &&
                row.entry?.status === "excluded"
              ) {
                record(row.fileId, {
                  state: "excluded",
                  reason: row.entry.error,
                  ...(row.entry.metadata && { metadataOnly: true }),
                });
              } else if (row.state === "failed") {
                const error = failureSchema.safeParse({ code: row.error });
                const value = error.success
                  ? error.data
                  : { code: "transportError" as const };
                failure ??= value.code;
                record(row.fileId, {
                  state: "finished",
                  attempt: {
                    dispatch: row.metrics ? "dispatched" : "local",
                    error: value,
                    metrics: row.metrics,
                  },
                });
              }
            }
            if (observer.progressBatch && updates.length)
              observer.progressBatch(updates);
            else
              for (const [id, progress] of updates)
                observer.progress(id, progress);
            cursor = packet.cursor;
            if (
              packet.finalSequence !== null &&
              cursor >= packet.finalSequence
            ) {
              const status = failureSchema.safeParse({ code: packet.reason });
              await analysis.refreshUsage().catch(() => undefined);
              if (signal.aborted) return;
              observer.finished({
                cancelled:
                  packet.reason === "cancelled" || packet.reason === "declined",
                failure: status.success ? status.data.code : failure,
                ...([
                  "cancelled",
                  "declined",
                  "revoked",
                  "inactivityTimeout",
                ].includes(packet.reason ?? "") && {
                  interrupted: true,
                }),
                message:
                  packet.reason === "declined"
                    ? "Transmission cancelled."
                    : (packet.reason ?? ""),
              });
              return;
            }
            await new Promise((resolve) =>
              setTimeout(resolve, cursor < packet.highWater ? 0 : 200),
            );
          }
        } catch (error) {
          if (!signal.aborted) {
            const failure = failureSchema.safeParse({
              code: error === "scopeInactive" ? "staleSession" : error,
            });
            observer.finished({
              cancelled: false,
              interrupted: binding !== undefined,
              ...(failure.success ? { failure: failure.data.code } : {}),
              message: "",
            });
          }
        } finally {
          submission.resetSignal.removeEventListener("abort", abort);
          if (active === abort) {
            if (binding)
              void analysis.scheduler.cancel(binding).catch(() => undefined);
            active = undefined;
            observer.idle();
          }
        }
      }
      await Promise.race([run(), cancelled]);
    },
  };
}
