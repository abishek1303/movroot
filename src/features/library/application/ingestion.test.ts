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
  ["budgetExceeded", "allowance"],
  ["cancelled", "cancelled"],
] as const)(
  "ingestion retains reused results after %s",
  async (reason, issue) => {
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
        { fileId: "remaining", displayName: "remaining.txt" },
      ],
      examined: 2,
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
    const scheduler: AnalysisRunPort = {
      start: vi.fn(async () => binding),
      updates: vi.fn<AnalysisRunPort["updates"]>(async () => ({
        binding,
        phase: "terminal",
        reason,
        cursor: 2,
        highWater: 2,
        finalSequence: 2,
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
          {
            sequence: 2,
            fileId: listing.files[1].fileId,
            state: "skipped",
            receipt: null,
            result: null,
            entry: null,
            error: reason,
          },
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
      ),
    ).resolves.toEqual({ workspace, ready: 1, issue });
    expect(progress.mock.calls).toEqual([
      [{ total: 2, completed: 0 }],
      [{ total: 2, completed: 2 }],
    ]);
    expect(scheduler.start).toHaveBeenCalledWith(
      scope.scopeId,
      workspace,
      listing.files.map((file) => file.fileId),
      "prepared",
      10_000_000,
      undefined,
      undefined,
      undefined,
      expect.any(AbortSignal),
    );
  },
);
