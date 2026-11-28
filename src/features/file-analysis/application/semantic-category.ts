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
    label.length > 80 ||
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
