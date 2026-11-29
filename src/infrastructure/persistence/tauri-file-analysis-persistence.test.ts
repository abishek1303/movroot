import { invoke } from "@tauri-apps/api/core";
import { expect, test, vi } from "vitest";
import {
  fileIdSchema,
  scopeIdSchema,
} from "../../features/discovery/application/contracts";
import { tauriFileAnalysisPersistence } from "./tauri-file-analysis-persistence";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

test("continues cache lookup at the native byte-budget boundary", async () => {
  const ids = Array.from({ length: 20 }, (_, index) =>
    fileIdSchema.parse(`fixture-${index}`),
  );
  const native = vi.mocked(invoke);
  native
    .mockResolvedValueOnce({ entries: [], examined: 4 })
    .mockResolvedValueOnce({ entries: [], examined: 16 });
  const scopeId = scopeIdSchema.parse("fixture-scope");
  await expect(
    tauriFileAnalysisPersistence.cached(
      scopeId,
      ids,
      "prepared",
      new AbortController().signal,
    ),
  ).resolves.toEqual([]);
  expect(native).toHaveBeenNthCalledWith(1, "load_file_analysis_cache", {
    request: { scopeId, fileIds: ids.slice(0, 16), imageMode: "prepared" },
  });
  expect(native).toHaveBeenNthCalledWith(2, "load_file_analysis_cache", {
    request: { scopeId, fileIds: ids.slice(4), imageMode: "prepared" },
  });
});
