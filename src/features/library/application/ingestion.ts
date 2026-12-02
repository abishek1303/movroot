import type { DeviceAdapter } from "../../discovery/application/device";
import type {
  DeviceScope,
  FileId,
} from "../../discovery/application/contracts";
import {
  createAnalysisController,
  needsKey,
} from "../../file-analysis/application/controller";
import type { ImageMode } from "../../file-analysis/application/contracts";
import type {
  FileAnalysis,
  FileProgress,
} from "../../file-analysis/application/run";
import type { Failure } from "../../inference/application/contracts";

export type IngestionOutcome = {
  workspace?: string;
  ready: number;
  issue?:
    | "cancelled"
    | "allowance"
    | "credentials"
    | "partial"
    | "empty"
    | "unavailable";
};

export function createLibraryIngestion(
  device: DeviceAdapter,
  analysis: FileAnalysis,
) {
  return async (
    scope: DeviceScope,
    filesOnly: boolean,
    imageMode: ImageMode,
    budget: number,
    signal: AbortSignal,
    onProgress: (progress: { total: number; completed: number }) => void,
    register?: (scope: DeviceScope["scopeId"]) => Promise<void>,
    overviewOnly = false,
  ): Promise<IngestionOutcome> => {
    const found = await device.discover(scope.scopeId, signal, overviewOnly);
    if (signal.aborted || (found.ok && found.value.status === "cancelled"))
      return { ready: 0, issue: "cancelled" };
    if (!found.ok || !found.value.generation || !found.value.workspaceId)
      return { ready: 0, issue: "unavailable" };

    const listing = found.value;
    const workspace = listing.workspaceId;
    if (register) {
      try {
        await register(scope.scopeId);
      } catch {
        return { workspace, ready: 0, issue: "unavailable" };
      }
    }
    if (signal.aborted) return { workspace, ready: 0, issue: "cancelled" };
    const wholeSource = overviewOnly && listing.fileCount !== undefined;
    const total =
      listing.eligibleFileCount ?? listing.fileCount ?? listing.files.length;
    if (!total)
      return {
        workspace,
        ready: 0,
        issue: listing.unavailable ? "unavailable" : "empty",
      };
    const completed = new Set<FileId>();
    const saved = new Set<FileId>();
    let failure: Failure["code"] | undefined;
    let interrupted = false;
    let cancelled = false;
    onProgress({ total, completed: 0 });

    function record(id: FileId, state: FileProgress) {
      if (state.state === "finished" && "result" in state.attempt)
        saved.add(id);
      if (
        ["finished", "excluded", "skipped", "cancelled"].includes(state.state)
      )
        completed.add(id);
    }

    await createAnalysisController(analysis).start(
      {
        scope: scope.scopeId,
        generation: listing.generation,
        ids: wholeSource ? [] : listing.files.map(({ fileId }) => fileId),
        wholeSource,
        imageMode,
        budget,
        resetSignal: signal,
      },
      {
        started() {},
        stage() {},
        prepared() {},
        running() {},
        progress(id, state) {
          record(id, state);
          onProgress({ total, completed: completed.size });
        },
        progressBatch(updates) {
          for (const [id, state] of updates) record(id, state);
          onProgress({ total, completed: completed.size });
        },
        finished(outcome) {
          cancelled = outcome.cancelled;
          failure = outcome.failure;
          interrupted = outcome.interrupted || !!outcome.message;
        },
        idle() {},
      },
    );
    const ready = saved.size;
    if (cancelled || signal.aborted)
      return { workspace, ready, issue: "cancelled" };
    if (failure === "budgetExceeded")
      return { workspace, ready, issue: "allowance" };
    if (needsKey(failure)) return { workspace, ready, issue: "credentials" };
    if (!ready)
      return {
        workspace,
        ready,
        issue: interrupted || failure ? "unavailable" : "empty",
      };
    const incomplete =
      ready < total ||
      listing.unavailable > 0 ||
      (!filesOnly && listing.status !== "complete") ||
      interrupted;
    return {
      workspace,
      ready,
      ...(incomplete ? { issue: "partial" as const } : {}),
    };
  };
}
