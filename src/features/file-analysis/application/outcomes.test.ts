import { expect, test } from "vitest";
import { fileIdSchema } from "../../discovery/application/contracts";
import { exclusionLabel, summarizeAnalysis } from "./outcomes";
import type { FileProgress } from "./run";

test("metadata-only and over-limit files explain their exclusion and stay out of retry", () => {
  const archive = fileIdSchema.parse("archive");
  const image = fileIdSchema.parse("image");
  const progress = {
    [archive]: {
      state: "excluded",
      reason: "unsupportedResource",
      metadataOnly: true,
    },
    [image]: { state: "excluded", reason: "limitExceeded" },
  } satisfies Record<string, FileProgress>;
  expect(exclusionLabel(progress[archive])).toBe("Metadata only");
  expect(exclusionLabel(progress[image])).toBe(
    "Exceeds file preparation limits",
  );
  expect(summarizeAnalysis([archive, image], progress)).toEqual({
    total: 2,
    unsupported: 2,
    success: 0,
    pendingSelection: [],
    retryRequiredIds: [],
  });
});
