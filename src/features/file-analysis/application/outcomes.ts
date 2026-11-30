import type { FileProgress } from "./run";

export function unsupportedOutcome(outcome: FileProgress | undefined): boolean {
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
  outcomes: readonly (FileProgress | undefined)[],
) {
  let unsupported = 0;
  let restored = 0;
  let success = 0;
  for (const outcome of outcomes) {
    if (unsupportedOutcome(outcome)) unsupported++;
    if (outcome?.state === "finished" && "result" in outcome.attempt) {
      success++;
      if (outcome.attempt.dispatch === "local") restored++;
    }
  }
  return {
    unsupported,
    restored,
    success,
    total: outcomes.length - unsupported,
  };
}
