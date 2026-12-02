import type { FileId } from "../../discovery/application/contracts";
import type { FileProgress } from "./run";

export function exclusionLabel(
  outcome: FileProgress | undefined,
  extension?: string,
) {
  if (outcome?.state !== "excluded") return undefined;
  if (outcome.metadataOnly) return "Summary unavailable";
  switch (outcome.reason) {
    case "limitExceeded":
      return "Exceeds file preparation limits";
    case "unsupportedResource":
      return "Content format unsupported";
    case "decodeFailed":
      return /^(mov|mp4|m4v)$/i.test(extension ?? "")
        ? "Could not extract a video frame"
        : "Could not read file content";
    case "pdfEncrypted":
      return "Encrypted PDF";
    default:
      return undefined;
  }
}

function unsupportedOutcome(outcome: FileProgress | undefined): boolean {
  return (
    outcome?.state === "summarized" ||
    (outcome?.state === "excluded" &&
      [
        "unsupportedResource",
        "pdfEncrypted",
        "limitExceeded",
        "decodeFailed",
      ].includes(outcome.reason))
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
