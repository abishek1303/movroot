const kib = 1024;
const scaffolding = 8192;
const providerContext = 1_048_576;
const providerMaxOutput = 524_288;
const contextHeadroom = 16_384;

export function outputBudget(
  files: number,
  remainingFolders: number,
  assignment = false,
) {
  const folders = assignment ? 0 : Math.min(files, 32, remainingFolders);
  const stems = Math.min(files, 24);
  return {
    folders,
    stems,
    tokens: 1792 + 27 * files + 100 * folders + 72 * stems,
  };
}

export function fitsRequest(
  bodyBytes: number,
  outputTokens: number,
  stage: "direct" | "taxonomy" | "assign" | "evidence",
) {
  const bodyLimit = (stage === "direct" ? 96 : 160) * kib;
  const outputLimit =
    stage === "evidence" ? 4096 : stage === "assign" ? 8192 : 12000;
  const input = bodyBytes + scaffolding;
  return (
    Number.isSafeInteger(bodyBytes) &&
    bodyBytes > 0 &&
    Number.isSafeInteger(outputTokens) &&
    outputTokens > 0 &&
    bodyBytes <= bodyLimit &&
    outputTokens <= outputLimit &&
    input <= 180_000 &&
    outputTokens <= providerMaxOutput &&
    input + outputTokens + contextHeadroom <= providerContext
  );
}

export function reserveNanodollars(bodyBytes: number, outputTokens: number) {
  return 300 * (bodyBytes + scaffolding) + 1500 * outputTokens;
}
