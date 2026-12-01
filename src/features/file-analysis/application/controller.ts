import type {
  Discovery,
  FileId,
  ScopeId,
} from "../../discovery/application/contracts";
import {
  failureSchema,
  type Failure,
} from "../../inference/application/contracts";
import {
  semanticAnalysis,
  type Entry,
  type ImageMode,
  type SemanticFileAnalysis,
} from "./contracts";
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
  parentRunId?: string;
  retryIds?: FileId[];
  ids: FileId[];
  wholeSource?: boolean;
  imageMode: ImageMode;
  budget: number;
  resetSignal: AbortSignal;
}

interface Observer {
  started(): void;
  stage(stage: "checking" | "running"): void;
  prepared(items: Entry[]): void;
  running(ids: FileId[]): void;
  restored(
    entries: Entry[],
    results: Map<FileId, SemanticFileAnalysis>,
    receipts?: Map<FileId, string>,
  ): void;
  progress(file: FileId, value: FileProgress): void;
  progressBatch?(updates: [FileId, FileProgress][]): void;
  finished(outcome: {
    cancelled: boolean;
    failure?: Failure["code"];
    message: string;
  }): void;
  idle(): void;
  usage?(): void;
}

export function createAnalysisController(analysis: FileAnalysis) {
  let active: (() => void) | undefined;
  let restoration:
    | {
        scope: ScopeId;
        files: Discovery["files"];
        mode: ImageMode;
        checked: Set<FileId>;
      }
    | undefined;
  return {
    refreshUsage: () => analysis.refreshUsage(),
    cancel() {
      active?.();
    },
    async restore(
      scope: ScopeId,
      files: Discovery["files"],
      mode: ImageMode,
      signal: AbortSignal,
      restore: Observer["restored"],
    ) {
      if (!analysis.repository?.cached) return;
      const candidates = analysis.repository?.candidates
        ? new Set(await analysis.repository?.candidates(scope, mode))
        : undefined;
      if (
        !restoration ||
        restoration.scope !== scope ||
        restoration.files !== files ||
        restoration.mode !== mode
      ) {
        restoration = { scope, files, mode, checked: new Set() };
      }
      const current = restoration;
      const eligible = files.filter(
        (file) =>
          (!candidates || candidates.has(file.fileId)) &&
          !current.checked.has(file.fileId),
      );
      for (
        let index = 0;
        index < eligible.length && !signal.aborted;
        index += 64
      ) {
        const page = eligible.slice(index, index + 64);
        const hits = await analysis.repository?.cached(
          scope,
          page.map((item) => item.fileId),
          mode,
          signal,
        );
        if (signal.aborted || !hits) return;
        for (const { fileId } of page) current.checked.add(fileId);
        presentHits(page, hits, restore);
      }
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
      const abort = () => {
        controller.abort();
        if (binding)
          void analysis.scheduler?.cancel(binding).catch(() => undefined);
      };
      const message = (text: string, cancelled = false) =>
        observer.finished({ message: text, cancelled });
      active = abort;
      submission.resetSignal.addEventListener("abort", abort, { once: true });
      observer.started();
      observer.stage("checking");
      try {
        const scheduler = analysis.scheduler;
        if (!submission.generation)
          return message("Refresh discovery before analyzing.");
        binding = await scheduler.start(
          submission.scope,
          submission.generation,
          ids,
          submission.imageMode,
          submission.budget,
          submission.parentRunId,
          submission.retryIds?.filter((id) => ids.includes(id)),
          ...(submission.wholeSource ? [true] : []),
        );
        if (signal.aborted) await scheduler.cancel(binding);
        let cursor = 0;
        let running = false;
        let failure: Failure["code"] | undefined;
        let updateFailures = 0;
        while (true) {
          const packet = await scheduler
            .updates(binding, cursor)
            .catch((error: unknown) => {
              if (error === "scopeInactive" || ++updateFailures >= 5)
                throw error;
            });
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
          if (
            !running &&
            ["running", "draining", "terminal"].includes(packet.phase)
          ) {
            observer.running(ids);
            observer.stage("running");
            running = true;
          }
          const entries = packet.rows.flatMap((row) =>
            row.entry ? [row.entry] : [],
          );
          if (entries.length) observer.prepared(entries);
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
          if (packet.finalSequence !== null && cursor >= packet.finalSequence) {
            const status = failureSchema.safeParse({ code: packet.reason });
            await analysis.refreshUsage().catch(() => undefined);
            observer.finished({
              cancelled:
                signal.aborted ||
                packet.reason === "cancelled" ||
                packet.reason === "declined",
              failure: status.success ? status.data.code : failure,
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
      } catch {
        message(
          signal.aborted
            ? "Analysis cancelled."
            : "Analysis was interrupted. Try again.",
        );
      } finally {
        try {
          if (binding)
            await analysis.scheduler?.cancel(binding).catch(() => undefined);
        } finally {
          submission.resetSignal.removeEventListener("abort", abort);
          active = undefined;
          observer.idle();
        }
      }
    },
  };
}

function presentHits(
  files: Discovery["files"],
  hits: Awaited<
    ReturnType<NonNullable<NonNullable<FileAnalysis["repository"]>["cached"]>>
  >,
  restore: Observer["restored"],
) {
  if (!hits.length) return;
  const byId = new Map(files.map((file) => [file.fileId, file]));
  const entries: Entry[] = [];
  const results = new Map<FileId, SemanticFileAnalysis>();
  const receipts = new Map<FileId, string>();
  for (const { fileId, format, coverage, result, receipt } of hits) {
    const file = byId.get(fileId);
    if (!file) continue;
    entries.push({
      status: "ready",
      fileId,
      name: file.displayName,
      extension: file.extension ?? "",
      format,
      coverage,
    });
    results.set(fileId, result);
    if (receipt) receipts.set(fileId, receipt);
  }
  if (entries.length) {
    if (receipts.size) restore(entries, results, receipts);
    else restore(entries, results);
  }
}
