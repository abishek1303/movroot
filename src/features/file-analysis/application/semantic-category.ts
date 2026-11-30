import type { FileId } from "../../discovery/application/contracts";
import type { FileProgress } from "./run";
import type { SemanticFileAnalysis } from "./contracts";

export const unclassifiedLabel = "Unclassified";

const placeholders = new Set([
  "unknown",
  "unclassified",
  "uncertain",
  "undetermined",
  "other",
  "needs review",
  "n/a",
]);

export function semanticCategory(result: SemanticFileAnalysis) {
  const label = result.semanticType
    .normalize("NFKC")
    .replace(/\s+/gu, " ")
    .trim()
    .toLowerCase();
  if (
    !label ||
    /[\p{Cc}\p{Cf}]/u.test(label) ||
    !/[\p{L}\p{N}]/u.test(label) ||
    placeholders.has(label.replace(/[.!?]+$/u, ""))
  )
    return undefined;
  return {
    name: label.charAt(0).toUpperCase() + label.slice(1),
    icon: result.categoryIcon,
  };
}

export function projectSemanticCategories(
  ids: readonly FileId[],
  progress: Partial<Record<FileId, FileProgress>>,
) {
  const categories = new Map<FileId, string>();
  const classifications: NonNullable<ReturnType<typeof semanticCategory>>[] =
    [];
  let unclassified = 0;
  let withCaveats = 0;
  for (const id of new Set(ids)) {
    const outcome = progress[id];
    if (outcome?.state !== "finished" || !("result" in outcome.attempt))
      continue;
    const result = outcome.attempt.result;
    const category = semanticCategory(result);
    categories.set(id, category?.name ?? unclassifiedLabel);
    if (category) classifications.push(category);
    else unclassified++;
    if (result.uncertainty.length) withCaveats++;
  }
  return { categories, classifications, unclassified, withCaveats };
}
