import { emptyTotals } from "./persistence";
import { expect, test, vi } from "vitest";
import {
  fileIdSchema,
  scopeIdSchema,
} from "../../discovery/application/contracts";
import type { CredentialSettings } from "../../inference/application/provider";
import { semanticAnalysis } from "./contracts";
import { createAnalysisController } from "./controller";
import { createFileAnalysis, type FileAnalysisPort } from "./workflow";

test("a verified cached selection completes without credentials, preparation, consent, or transport", async () => {
  const fileId = fileIdSchema.parse("fixture-file");
  const result = semanticAnalysis.parse({
    presentation: "document",
    semanticType: "fixture",
    summary: "Fixture summary",
    observations: [],
    topic: null,
    likelyPurpose: null,
    tags: [],
    entities: [],
    suggestedStem: null,
    sensitivity: [],
    uncertainty: [],
  });
  const port: FileAnalysisPort = {
    prepare: vi.fn(),
    approve: vi.fn(),
    discard: vi.fn(),
    infer: vi.fn(),
  };
  const credentials: CredentialSettings = {
    status: vi.fn(),
    save: vi.fn(),
    remove: vi.fn(),
  };
  const controller = createAnalysisController(
    createFileAnalysis(port, {
      loadUsage: async () => emptyTotals,
      cached: vi.fn(async () => [
        {
          fileId,
          format: "text" as const,
          result,
          coverage: {
            kind: "text" as const,
            sourceBytes: 2,
            coveredBytes: 2,
            transmittedBytes: 2,
            bomRemoved: false,
            lineEndingsNormalized: false,
          },
        },
      ]),
    }),
    credentials,
  );
  const observer = {
    started: vi.fn(),
    stage: vi.fn(),
    prepared: vi.fn(),
    running: vi.fn(),
    restored: vi.fn(),
    progress: vi.fn(),
    finished: vi.fn(),
    idle: vi.fn(),
  };
  await controller.start(
    {
      scope: scopeIdSchema.parse("fixture-scope"),
      ids: [fileId],
      files: [{ fileId, displayName: "fixture.txt", extension: "txt" }],
      budget: 10_000_000,
      imageMode: "prepared",
      resetSignal: new AbortController().signal,
    },
    observer,
  );
  expect(observer.restored).toHaveBeenCalledWith(
    [expect.objectContaining({ fileId, status: "ready" })],
    new Map([[fileId, result]]),
  );
  expect(observer.finished).toHaveBeenCalledWith({
    cancelled: false,
    message: "",
  });
  expect(credentials.status).not.toHaveBeenCalled();
  expect(port.prepare).not.toHaveBeenCalled();
  expect(port.approve).not.toHaveBeenCalled();
  expect(port.infer).not.toHaveBeenCalled();
});
