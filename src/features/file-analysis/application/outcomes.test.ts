import { expect, test } from "vitest";
import { fileIdSchema } from "../../discovery/application/contracts";
import { exclusionLabel, summarizeAnalysis } from "./outcomes";
import type { FileProgress } from "./run";

test("metadata-only and over-limit files explain their exclusion and stay out of retry", () => {
  const archive = fileIdSchema.parse("archive");
  const image = fileIdSchema.parse("image");
  const video = fileIdSchema.parse("video");
  const progress = {
    [archive]: {
      state: "excluded",
      reason: "unsupportedResource",
      metadataOnly: true,
    },
    [image]: { state: "excluded", reason: "limitExceeded" },
    [video]: { state: "summarized", summary: "A saved screen recording." },
  } satisfies Record<string, FileProgress>;
  expect(exclusionLabel(progress[archive])).toBe("Summary unavailable");
  expect(
    exclusionLabel({ state: "excluded", reason: "decodeFailed" }, "MOV"),
  ).toBe("Could not extract a video frame");
  expect(exclusionLabel(progress[image])).toBe(
    "Exceeds file preparation limits",
  );
  expect(summarizeAnalysis([archive, image, video], progress)).toEqual({
    total: 3,
    unsupported: 3,
    success: 0,
    pendingSelection: [],
    retryRequiredIds: [],
  });
});
