import { expect, test } from "vitest";
import { z } from "zod";
import config from "../../../../fixtures/file-semantic-v1.json";
import { fileIdSchema } from "../../discovery/application/contracts";
import {
  entrySchema,
  semanticAnalysis,
  semanticShape,
  suggestedName,
} from "./contracts";

const receipt = {
  presentation: "screenshot",
  semanticType: "purchase receipt",
  summary: "A grocery receipt.",
  observations: ["A grocery total is visible."],
  topic: "Grocery shopping",
  likelyPurpose: "Record an expense",
  tags: ["Groceries", "groceries"],
  entities: [],
  suggestedStem: " Grocery receipt ",
  sensitivity: [],
  uncertainty: [],
};
const first = fileIdSchema.parse("first");
const item = {
  fileId: first,
  name: "receipt.PNG",
  extension: "PNG",
  format: "png" as const,
  status: "ready" as const,
  coverage: {
    kind: "image" as const,
    original: [100, 100] as [number, number],
    transmitted: [100, 100] as [number, number],
    resized: false,
    orientationApplied: false,
    sourceBytes: 140,
    transmittedBytes: 120,
  },
};

test("shares the exact semantic wire schema and normalizes filename proposals", () => {
  const [dialect, schema] = Object.entries(
    z.toJSONSchema(semanticShape),
  ).reduce<[unknown, Record<string, unknown>]>(
    (acc, [key, value]) => {
      if (key === "$schema") acc[0] = value;
      else acc[1][key] = value;
      return acc;
    },
    [undefined, {}],
  );
  expect(dialect).toBeDefined();
  expect(schema).toEqual(config.schema);
  const output = semanticAnalysis.parse(receipt);
  expect(output.presentation).toBe("screenshot");
  expect(output.semanticType).toBe("purchase receipt");
  expect(output.tags).toEqual(["groceries"]);
  expect(suggestedName(output.suggestedStem, item)).toBe("Grocery receipt.PNG");
  for (const suggestedStem of [
    "../file",
    "CON",
    "LPT²",
    "a.txt",
    "a\nb",
    "  ",
  ]) {
    expect(
      semanticAnalysis.parse({ ...receipt, suggestedStem }).suggestedStem,
    ).toBeNull();
  }
});

test("normalizes a bounded provider tag list without discarding distinct tags", () => {
  expect(
    semanticAnalysis.parse({
      ...receipt,
      tags: [
        "Apples",
        "apples",
        "Red",
        "Fruit",
        "Still life",
        "Table",
        "Studio",
      ],
    }).tags,
  ).toEqual(["apples", "red", "fruit", "still life", "table", "studio"]);
  expect(
    semanticAnalysis.safeParse({
      ...receipt,
      tags: Array.from({ length: 33 }, () => "tag"),
    }).success,
  ).toBe(false);
});

test("preserves semantic prose and lists that exceed presentation preview lengths", () => {
  const prose = "Grounded semantic detail. ".repeat(20).trim();
  const list = Array.from({ length: 12 }, (_, index) => `${index} ${prose}`);
  const payload = {
    ...receipt,
    semanticType: prose,
    summary: prose,
    topic: prose,
    likelyPurpose: prose,
    observations: list,
    tags: list,
    entities: list,
    uncertainty: list,
  };
  expect(semanticAnalysis.parse(payload)).toEqual({
    ...payload,
    tags: list.map((tag) => tag.toLowerCase()),
    suggestedStem: "Grocery receipt",
  });
});

test("reports processing limits for all prose fields and lists", () => {
  const oversized = "a".repeat(2049);
  for (const key of ["semanticType", "summary", "topic", "likelyPurpose"]) {
    const result = semanticAnalysis.safeParse({ ...receipt, [key]: oversized });
    expect(result.error?.issues[0]).toMatchObject({
      path: [key],
      code: "too_big",
    });
  }
  for (const key of [
    "observations",
    "tags",
    "entities",
    "uncertainty",
    "sensitivity",
  ]) {
    const result = semanticAnalysis.safeParse({
      ...receipt,
      [key]: Array(33).fill(key === "sensitivity" ? "financial" : "detail"),
    });
    expect(result.error?.issues[0]).toMatchObject({
      path: [key],
      code: "too_big",
    });
  }
  for (const key of ["observations", "tags", "entities", "uncertainty"]) {
    const result = semanticAnalysis.safeParse({
      ...receipt,
      [key]: [oversized],
    });
    expect(result.error?.issues[0]).toMatchObject({
      path: [key, 0],
      code: "too_big",
    });
  }
});

test("preserves complete safety caveats and still rejects structural errors", () => {
  const uncertainty = [
    "Only the transmitted excerpt was available. " +
      "The remaining content was not reviewed. ".repeat(4).trim(),
    "The source does not name an author.",
    "The excerpt cannot establish the document date.",
    "Later sections may differ.",
  ];
  const raw = {
    ...receipt,
    uncertainty,
    sensitivity: ["financial", "health", "financial"],
    suggestedStem: "/".repeat(300),
  };
  const result = semanticAnalysis.parse(raw);
  expect(result.uncertainty).toEqual(uncertainty);
  expect(result.sensitivity).toEqual(["financial", "health"]);
  expect(result.suggestedStem).toBeNull();
  const missing = { ...receipt } as Partial<typeof receipt>;
  delete missing.summary;
  for (const invalid of [
    missing,
    { ...receipt, presentation: "invalid" },
    { ...receipt, tags: [7] },
    { ...receipt, sensitivity: ["invalid"] },
    { ...receipt, uncertainty: [null] },
    { ...receipt, suggestedStem: 42 },
  ]) {
    expect(semanticAnalysis.safeParse(invalid).success).toBe(false);
  }
});

test("accepts allowlisted icon hints and ignores invalid or absent hints", () => {
  expect(
    semanticAnalysis.parse({ ...receipt, categoryIcon: "wallet" }).categoryIcon,
  ).toBe("wallet");
  for (const categoryIcon of [
    undefined,
    null,
    "unknown",
    "<svg/>",
    { icon: "wallet" },
  ])
    expect(semanticAnalysis.parse({ ...receipt, categoryIcon })).toEqual(
      semanticAnalysis.parse(receipt),
    );
});

test("keeps local archive metadata separate from sampled content evidence", () => {
  const archive = {
    fileId: first,
    name: "archive.zip",
    extension: "zip",
    status: "excluded",
    error: "unsupportedResource",
    metadata: {
      kind: "archive",
      sourceBytes: 2000,
      entries: 300,
      examinedEntries: 256,
      archiveTypes: { xml: 250 },
    },
  };
  expect(entrySchema.parse(archive)).toEqual(archive);
  const document = {
    ...item,
    format: "text",
    coverage: {
      kind: "sample",
      strategy: "officeText",
      sourceBytes: 4000,
      transmittedBytes: 120,
    },
  };
  expect(entrySchema.parse(document)).toEqual(document);
  expect(
    entrySchema.safeParse({ ...archive, status: "ready", format: "text" })
      .success,
  ).toBe(false);
});
