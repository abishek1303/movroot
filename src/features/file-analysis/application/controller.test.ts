import { emptyTotals } from "./persistence";
import { expect, test, vi } from "vitest";
import {
  fileIdSchema,
  scopeIdSchema,
} from "../../discovery/application/contracts";
import { semanticAnalysis } from "./contracts";
import { createAnalysisController } from "./controller";
import { createFileAnalysis, type AnalysisRunPort } from "./run";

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
  const port: AnalysisRunPort = {
    start: vi.fn(),
    approve: vi.fn(),
    updates: vi.fn(),
    validate: vi.fn(),
    cancel: vi.fn(),
    continuation: vi.fn(),
    detail: vi.fn(),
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
  await controller.restore(
    scopeIdSchema.parse("fixture-scope"),
    [{ fileId, displayName: "fixture.txt", extension: "txt" }],
    "prepared",
    new AbortController().signal,
    observer.restored,
  );
  expect(observer.restored).toHaveBeenCalledWith(
    [expect.objectContaining({ fileId, status: "ready" })],
    new Map([[fileId, result]]),
  );

  expect(port.start).not.toHaveBeenCalled();
  expect(port.approve).not.toHaveBeenCalled();
  expect(port.updates).not.toHaveBeenCalled();
});

test("Analyze submits a staged verdict before observing durable success", async () => {
  vi.useFakeTimers();
  try {
    const scopeId = scopeIdSchema.parse("scope");
    const fileId = fileIdSchema.parse("file");
    const binding = {
      scopeId,
      sessionId: "a64c6d37-9f02-43e4-b895-1233fd02830a",
      listingGeneration: "9d981d9a-1f09-4d92-ab11-3bd69a695e60",
      runId: "d3b33299-80c5-4793-81af-1561a80416f4",
    };
    const receipt = "d3b33299-80c5-4793-81af-1561a80416f5";
    const result = semanticAnalysis.parse({
      presentation: "document",
      semanticType: "fixture",
      summary: "Fixture",
      observations: [],
      topic: null,
      likelyPurpose: null,
      tags: [],
      entities: [],
      suggestedStem: null,
      sensitivity: [],
      uncertainty: [],
    });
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
    const scheduler: AnalysisRunPort = {
      start: vi.fn(async () => binding),
      approve: vi.fn(),
      updates: vi
        .fn<AnalysisRunPort["updates"]>()
        .mockResolvedValueOnce({
          binding,
          phase: "awaitingConsent",
          reason: null,
          cursor: 0,
          highWater: 0,
          counts: {},
          finalSequence: null,
          rows: [],
          candidates: [],
        })
        .mockResolvedValueOnce({
          binding,
          phase: "running",
          reason: null,
          cursor: 0,
          highWater: 0,
          counts: {},
          finalSequence: null,
          rows: [],
          candidates: [{ receipt, value: result }],
        })
        .mockResolvedValueOnce({
          binding,
          phase: "terminal",
          reason: null,
          cursor: 1,
          highWater: 1,
          counts: { succeeded: 1 },
          finalSequence: 1,
          candidates: [],
          rows: [
            {
              fileId,
              sequence: 1,
              receipt,
              state: "succeeded",
              entry: null,
              result,
              error: null,
            },
          ],
        }),
      validate: vi.fn(async () => {
        expect(observer.progress).not.toHaveBeenCalled();
      }),
      cancel: vi.fn(async () => undefined),
      detail: vi.fn(),
      continuation: vi.fn(),
    };
    const controller = createAnalysisController(createFileAnalysis(scheduler));
    const running = controller.start(
      {
        scope: scopeId,
        generation: binding.listingGeneration,
        ids: [fileId],
        budget: 10_000_000,
        imageMode: "prepared",
        resetSignal: new AbortController().signal,
      },
      observer,
    );
    await vi.runAllTimersAsync();
    await running;
    expect(scheduler.approve).toHaveBeenCalledExactlyOnceWith(binding);
    expect(scheduler.validate).toHaveBeenCalledExactlyOnceWith(binding, [
      { receipt, accepted: true },
    ]);
    expect(observer.progress).toHaveBeenCalledExactlyOnceWith(fileId, {
      state: "finished",
      attempt: { dispatch: "dispatched", result, receipt },
    });
    expect(observer.finished).toHaveBeenCalledWith({
      cancelled: false,
      failure: undefined,
      message: "",
    });
  } finally {
    vi.useRealTimers();
  }
});
