import { semanticAnalysis } from "../../features/file-analysis/application/contracts";
import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import {
  bindingSchema,
  continuationPageSchema,
  packetSchema,
  type AnalysisRunPort,
} from "../../features/file-analysis/application/run";

let nextStart = 0;

export const tauriFileAnalysisRun: AnalysisRunPort = {
  async start(
    scopeId,
    listingGeneration,
    fileIds,
    imageMode,
    budgetNanos,
    parentRunId,
    retryIds,
    wholeSource,
    signal,
    freshScan,
  ) {
    const sessionId = z.uuid().parse(await invoke("file_analysis_session"));
    if (signal?.aborted) throw "cancelled";
    const request = {
      sessionId,
      scopeId,
      listingGeneration,
      fileIds,
      imageMode,
      budgetNanos,
      parentRunId,
      retryIds,
      wholeSource,
      freshScan,
      startRequestId: ++nextStart,
    };
    const start = () => invoke("start_file_analysis_run", { request });
    const cancel = () => {
      void invoke("cancel_file_analysis_run", {
        start: {
          sessionId,
          scopeId,
          listingGeneration,
          startRequestId: request.startRequestId,
        },
      }).catch(() => undefined);
    };
    signal?.addEventListener("abort", cancel, { once: true });
    try {
      return bindingSchema.parse(
        await start().catch((error: unknown) => {
          if (signal?.aborted) throw "cancelled";
          if (error === "busy") throw error;
          return start();
        }),
      );
    } finally {
      signal?.removeEventListener("abort", cancel);
    }
  },
  async updates(binding, afterSequence) {
    const packet = packetSchema.parse(
      await invoke("file_analysis_run_updates", { binding, afterSequence }),
    );
    if (
      packet.binding.runId !== binding.runId ||
      packet.binding.scopeId !== binding.scopeId ||
      packet.binding.listingGeneration !== binding.listingGeneration ||
      packet.binding.sessionId !== binding.sessionId ||
      packet.cursor < afterSequence ||
      packet.cursor > packet.highWater
    ) {
      throw new Error("Invalid analysis progress binding");
    }
    return packet;
  },
  async validate(binding, verdicts) {
    z.array(z.boolean())
      .length(verdicts.length)
      .parse(
        await invoke("validate_file_analysis_results", { binding, verdicts }),
      );
  },
  async detail(scopeId, listingGeneration, fileId, imageMode, receipt) {
    const sessionId = z.uuid().parse(await invoke("file_analysis_session"));
    return semanticAnalysis.parse(
      await invoke("get_file_analysis_result", {
        request: {
          scopeId,
          listingGeneration,
          fileId,
          imageMode,
          receipt,
          sessionId,
        },
      }),
    );
  },
  async continuation(scopeId, listingGeneration, parentRunId, cursor) {
    const sessionId = z.uuid().parse(await invoke("file_analysis_session"));
    return continuationPageSchema.parse(
      await invoke("preview_file_analysis_continuation", {
        request: { scopeId, listingGeneration, parentRunId, cursor, sessionId },
      }),
    );
  },
  async cancel(binding) {
    await invoke("cancel_file_analysis_run", { binding });
  },
};
