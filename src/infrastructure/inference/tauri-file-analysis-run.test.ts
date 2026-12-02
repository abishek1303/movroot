import { beforeEach, expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  fileIdSchema,
  scopeIdSchema,
} from "../../features/discovery/application/contracts";
import { tauriFileAnalysisRun } from "./tauri-file-analysis-run";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const binding = {
  sessionId: "ebe35c93-ef45-4d5b-8a20-71de3ea2a42a",
  scopeId: scopeIdSchema.parse("7843be3d-30b1-47c6-afbb-925aa87685c7"),
  listingGeneration: "12eec70b-815a-4246-86c4-d77f18509900",
  runId: "008ffaef-7425-4dff-a479-a7ed8dbc6950",
};

beforeEach(() => vi.mocked(invoke).mockReset());

test("passes the full ordered selection and retries a lost start with the same request", async () => {
  const files = Array.from({ length: 10_000 }, (_, index) =>
    fileIdSchema.parse(
      `008ffaef-7425-4dff-a479-${String(index).padStart(12, "0")}`,
    ),
  );
  vi.mocked(invoke)
    .mockResolvedValueOnce(binding.sessionId)
    .mockRejectedValueOnce(new Error("reply lost"))
    .mockResolvedValueOnce(binding);
  await expect(
    tauriFileAnalysisRun.start(
      binding.scopeId,
      binding.listingGeneration,
      files,
      "prepared",
      250_000_000,
      undefined,
      undefined,
      undefined,
      undefined,
      true,
    ),
  ).resolves.toEqual(binding);
  expect(vi.mocked(invoke).mock.calls[1]).toEqual(
    vi.mocked(invoke).mock.calls[2],
  );
  expect(invoke).toHaveBeenLastCalledWith("start_file_analysis_run", {
    request: expect.objectContaining({
      fileIds: files,
      listingGeneration: binding.listingGeneration,
      budgetNanos: 250_000_000,
      freshScan: true,
    }),
  });
});

test("rejects unexpected progress fields and sends verdicts without semantic data", async () => {
  vi.mocked(invoke)
    .mockResolvedValueOnce({
      binding,
      phase: "running",
      reason: null,
      cursor: 0,
      highWater: 0,
      counts: {},
      finalSequence: null,
      rows: [],
      candidates: [],
      rawResponse: "unexpected",
    })
    .mockResolvedValueOnce([true]);
  await expect(tauriFileAnalysisRun.updates(binding, 0)).rejects.toThrow();
  const verdicts = [{ receipt: binding.runId, accepted: true }];
  await tauriFileAnalysisRun.validate(binding, verdicts);
  expect(invoke).toHaveBeenLastCalledWith("validate_file_analysis_results", {
    binding,
    verdicts,
  });
});
