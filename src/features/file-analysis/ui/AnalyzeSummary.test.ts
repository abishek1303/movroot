import { summarizeAnalysis } from "../application/outcomes";
import { expect, test } from "vitest";
import { fileIdSchema } from "../../discovery/application/contracts";
import { semanticAnalysis } from "../application/contracts";
import type { FileProgress } from "../application/run";
import { projectSemanticCategories } from "../application/semantic-category";
import { projectPreview } from "../application/preview";
import { rankCategories } from "./AnalyzeSummary";

test("ranks a large synthetic collection and resolves stable category icons", () => {
  const items = Array.from({ length: 10_000 }, (_, index) => ({
    name: "Category " + (index % 5),
    icon: index % 2 === 0 ? ("wallet" as const) : ("plane" as const),
  }));
  const ranked = rankCategories([...items, { name: "Documents" }]);
  expect(
    ranked.slice(0, 3).map(({ name, count, icon }) => [name, count, icon]),
  ).toEqual([
    ["Category 0", 2000, "plane"],
    ["Category 1", 2000, "plane"],
    ["Category 2", 2000, "plane"],
  ]);
  expect(ranked.slice(3).reduce((sum, { count }) => sum + count, 0)).toBe(4001);
  expect(ranked.at(-1)?.icon).toBe("folder");
  expect(rankCategories([{ name: "New category" }])[0]?.icon).toBe("folder");
});

test("four successful replies stay classified when three carry review caveats", () => {
  const replies = [
    {
      semanticType: "Purchase receipt",
      categoryIcon: "wallet",
      uncertainty: ["Merchant name unclear"],
    },
    {
      semanticType: "Sprint handoff",
      categoryIcon: "file-text",
      uncertainty: ["Owner unspecified"],
    },
    {
      semanticType: "Inventory list",
      categoryIcon: "folder",
      uncertainty: ["Some SKU descriptions omitted"],
    },
    {
      semanticType: "Botanical illustration",
      categoryIcon: "palette",
      uncertainty: [],
    },
    { semanticType: "Unknown.", categoryIcon: "camera", uncertainty: [] },
  ];
  const files = replies.map((_, i) => ({
    fileId: fileIdSchema.parse("file-" + i),
    displayName: "sample-" + i + ".png",
  }));
  const progress: Record<string, FileProgress> = {};
  for (const [i, reply] of replies.entries()) {
    progress[files[i].fileId] = {
      state: "finished",
      attempt: {
        dispatch: "dispatched",
        result: semanticAnalysis.parse({
          presentation: "screenshot",
          summary: "Synthetic content summary",
          observations: [],
          topic: null,
          likelyPurpose: null,
          tags: [],
          entities: [],
          suggestedStem: null,
          sensitivity: [],
          ...reply,
        }),
      },
    };
  }
  const failed = fileIdSchema.parse("failed");
  progress[failed] = {
    state: "finished",
    attempt: { dispatch: "dispatched", error: { code: "invalidResponse" } },
  };
  const projection = projectSemanticCategories(
    [...files.map(({ fileId }) => fileId), files[0].fileId, failed],
    progress,
  );
  expect([...projection.categories.values()]).toEqual([
    "Purchase receipt",
    "Sprint handoff",
    "Inventory list",
    "Botanical illustration",
    "Unclassified",
  ]);
  expect(projection).toMatchObject({ unclassified: 1, withCaveats: 3 });
  const ranked = rankCategories(projection.classifications);
  expect(ranked.slice(0, 3)).toEqual([
    { name: "Botanical illustration", icon: "palette", count: 1 },
    { name: "Inventory list", icon: "folder", count: 1 },
    { name: "Purchase receipt", icon: "wallet", count: 1 },
  ]);
  expect(ranked.slice(3)).toEqual([
    { name: "Sprint handoff", icon: "file-text", count: 1 },
  ]);
  const draft = projectPreview(files, progress);
  expect(draft.unchanged).toEqual(files.slice(0, 3));
});

test("current cohort counts cached, skipped and unsupported files and ignores stale results", () => {
  const result = semanticAnalysis.parse({
    presentation: "document",
    semanticType: "Meeting notes",
    summary: "Synthetic meeting notes",
    observations: [],
    topic: null,
    likelyPurpose: null,
    tags: [],
    entities: [],
    suggestedStem: null,
    sensitivity: [],
    uncertainty: [],
  });
  const cached: FileProgress = {
    state: "finished",
    attempt: { dispatch: "local", result },
  };
  const unsupported: FileProgress = {
    state: "excluded",
    reason: "unsupportedResource",
  };
  const [cachedId, unsupportedId, skippedId, changedId, retryId, staleId] = [
    "cached",
    "unsupported",
    "skipped",
    "changed",
    "retry",
    "stale",
  ].map((value) => fileIdSchema.parse(value));
  expect(
    summarizeAnalysis(
      [cachedId, unsupportedId, skippedId, changedId, retryId],
      {
        [cachedId]: cached,
        [unsupportedId]: unsupported,
        [skippedId]: { state: "skipped" },
        [retryId]: {
          state: "finished",
          attempt: { dispatch: "local", error: { code: "retryRequired" } },
        },
        [staleId]: cached,
      },
    ),
  ).toEqual({
    total: 5,
    success: 1,
    unsupported: 1,
    settled: 4,
    pendingSelection: [skippedId, changedId, retryId],
    retryRequiredIds: [retryId],
  });
});
