import type { FileId } from "../../discovery/application/contracts";
import type { FileProgress } from "./run";

function unsupportedOutcome(outcome: FileProgress | undefined): boolean {
  return (
    outcome?.state === "excluded" &&
    [
      "unsupportedResource",
      "pdfEncrypted",
      "limitExceeded",
      "decodeFailed",
    ].includes(outcome.reason)
  );
}

export function summarizeAnalysis(
  cohort: readonly FileId[],
  progress: Partial<Record<FileId, FileProgress>>,
) {
  let unsupported = 0;
  let success = 0;
  const pendingSelection: FileId[] = [];
  const retryRequiredIds: FileId[] = [];
  for (const id of cohort) {
    const outcome = progress[id];
    if (outcome?.state === "finished" && "result" in outcome.attempt) {
      success++;
    } else if (unsupportedOutcome(outcome)) {
      unsupported++;
    } else {
      pendingSelection.push(id);
      if (
        outcome?.state === "finished" &&
        "error" in outcome.attempt &&
        outcome.attempt.error.code === "retryRequired"
      )
        retryRequiredIds.push(id);
    }
  }
  return {
    total: cohort.length,
    unsupported,
    success,
    pendingSelection,
    retryRequiredIds,
  };
}
