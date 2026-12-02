import { expect, test, vi } from "vitest";
import type { DeviceAdapter } from "../../discovery/application/device";
import {
  discoverySchema,
  scopeSchema,
} from "../../discovery/application/contracts";
import { semanticAnalysis } from "../../file-analysis/application/contracts";
import {
  createFileAnalysis,
  type AnalysisRunPort,
} from "../../file-analysis/application/run";
import { createLibraryIngestion } from "./ingestion";

test.each([
  ["budgetExceeded", "allowance", false],
  ["cancelled", "cancelled", false],
  [null, undefined, true],
] as const)(
  "ingestion retains reused results with terminal reason %s",
  async (reason, issue, singleFile) => {
    const scope = scopeSchema.parse({
      scopeId: "fixture",
      label: "Selected files",
      capabilities: ["discover", "read"],
    });
    const workspace = "43ea2944-204d-48d3-8ecb-dba7ccf3b387";
    const listing = discoverySchema.parse({
      status: "partial",
      workspaceId: workspace,
      generation: workspace,
      files: [
        { fileId: "saved", displayName: "saved.txt" },
        ...(singleFile
          ? []
          : [{ fileId: "remaining", displayName: "remaining.txt" }]),
      ],
      ...(singleFile ? { fileCount: 1 } : {}),
      examined: singleFile ? 1 : 2,
      unavailable: 0,
    });
    const binding = {
      scopeId: scope.scopeId,
      listingGeneration: workspace,
      sessionId: workspace,
      runId: workspace,
    };
    const cached = semanticAnalysis.parse({
      presentation: "document",
      semanticType: "Fixture",
      summary: "Saved evidence",
      observations: [],
      topic: null,
      likelyPurpose: null,
      tags: [],
      entities: [],
      suggestedStem: null,
      sensitivity: [],
      uncertainty: [],
    });
    const total = listing.files.length;
    const scheduler: AnalysisRunPort = {
      start: vi.fn(async () => binding),
      updates: vi.fn<AnalysisRunPort["updates"]>(async () => ({
        binding,
        phase: "terminal",
        reason,
        cursor: total,
        highWater: total,
        finalSequence: total,
        counts: {},
        candidates: [],
        rows: [
          {
            sequence: 1,
            fileId: listing.files[0].fileId,
            state: "reused",
            receipt: workspace,
            result: cached,
            entry: null,
            error: null,
          },
          ...(reason
            ? [
                {
                  sequence: 2,
                  fileId: listing.files[1].fileId,
                  state: "skipped" as const,
                  receipt: null,
                  result: null,
                  entry: null,
                  error: reason,
                },
              ]
            : []),
        ],
      })),
      validate: vi.fn(),
      cancel: vi.fn(async () => {}),
      detail: vi.fn(),
      continuation: vi.fn(),
    };
    const device: DeviceAdapter = {
      selectScope: vi.fn(),
      clearScope: vi.fn(),
      readFile: vi.fn(),
      discover: vi.fn<DeviceAdapter["discover"]>(async () => ({
        ok: true,
        value: listing,
      })),
    };
    const progress = vi.fn();
    const ingest = createLibraryIngestion(
      device,
      createFileAnalysis(scheduler),
    );
    await expect(
      ingest(
        scope,
        true,
        "prepared",
        10_000_000,
        new AbortController().signal,
        progress,
        undefined,
        singleFile,
      ),
    ).resolves.toEqual({ workspace, ready: 1, ...(issue ? { issue } : {}) });
    expect(progress.mock.calls).toEqual([
      [{ total, completed: 0 }],
      [{ total, completed: total }],
    ]);
    expect(scheduler.start).toHaveBeenCalledWith(
      scope.scopeId,
      workspace,
      singleFile ? [] : listing.files.map((file) => file.fileId),
      "prepared",
      10_000_000,
      undefined,
      undefined,
      singleFile ? true : undefined,
      expect.any(AbortSignal),
      undefined,
    );
  },
);
