import { beforeEach, expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  fileIdSchema,
  scopeIdSchema,
} from "../../features/discovery/application/contracts";
import { tauriDevice } from "./tauri-device";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const mockInvoke = vi.mocked(invoke);
const scopeId = scopeIdSchema.parse("d447126b-9f5c-4797-a3cb-b54a150c1cdb");

beforeEach(() => {
  mockInvoke.mockReset();
});

test("validates the native camel-case selection contract", async () => {
  const response = {
    status: "selected",
    scope: { scopeId, label: "Synthetic", capabilities: [] },
  };
  mockInvoke.mockResolvedValue(response);
  expect(await tauriDevice.selectScope()).toEqual({
    ok: true,
    value: response,
  });
  expect(mockInvoke).toHaveBeenCalledWith("select_device_scope", {
    request: {},
  });
});

test("rejects unexpected path fields and normalizes unknown errors", async () => {
  mockInvoke.mockResolvedValue({ status: "cancelled", path: "unexpected" });
  expect(await tauriDevice.selectScope()).toEqual({
    ok: false,
    error: "transportError",
  });
  mockInvoke.mockRejectedValue("scopeInactive");
  expect(await tauriDevice.clearScope(scopeId)).toEqual({
    ok: false,
    error: "scopeInactive",
  });
});

test("keeps cancellation distinct from a failed selection", async () => {
  mockInvoke.mockResolvedValue({ status: "cancelled" });
  expect(await tauriDevice.selectScope()).toEqual({
    ok: true,
    value: { status: "cancelled" },
  });
});

test("accepts bounded binary IPC and rejects a JSON array fallback", async () => {
  mockInvoke.mockResolvedValueOnce({
    status: "selected",
    scope: { scopeId, label: "Synthetic", capabilities: ["discover", "read"] },
  });
  await tauriDevice.selectScope();
  const fileId = fileIdSchema.parse("synthetic-file");
  const signal = new AbortController().signal;
  mockInvoke.mockResolvedValueOnce(Uint8Array.of(0, 255, 17, 128).buffer);
  expect(await tauriDevice.readFile(scopeId, fileId, 4, signal)).toEqual({
    ok: true,
    value: Uint8Array.of(0, 255, 17, 128),
  });
  mockInvoke.mockResolvedValueOnce([0, 255, 17, 128]);
  expect(await tauriDevice.readFile(scopeId, fileId, 4, signal)).toEqual({
    ok: false,
    error: "transportError",
  });
  mockInvoke.mockResolvedValueOnce(new ArrayBuffer(2 * 1024 * 1024 + 1));
  expect(await tauriDevice.readFile(scopeId, fileId, 4, signal)).toEqual({
    ok: false,
    error: "transportError",
  });
});

test("assembles only consecutive pages of the live listing", async () => {
  const generation = "4c20fcb9-bd8e-4dd5-bacc-ae5801567157";
  const file = (index: number) => ({
    fileId: `file-${index}`,
    displayName: `Example ${index}.txt`,
  });
  mockInvoke
    .mockResolvedValueOnce({
      status: "selected",
      scope: { scopeId, label: "Synthetic", capabilities: ["discover"] },
    })
    .mockResolvedValueOnce({
      status: "complete",
      files: Array.from({ length: 256 }, (_, index) => file(index)),
      examined: 257,
      unavailable: 0,
      generation,
      nextOffset: 256,
    })
    .mockResolvedValueOnce({ files: [file(256)] });
  await tauriDevice.selectScope();
  const result = await tauriDevice.discover(
    scopeId,
    new AbortController().signal,
  );
  expect(result.ok && result.value.files).toHaveLength(257);
  expect(mockInvoke).toHaveBeenLastCalledWith("read_device_listing_page", {
    request: { scopeId, generation, offset: 256 },
  });

  mockInvoke.mockResolvedValueOnce({
    status: "complete",
    files: [file(0)],
    examined: 1,
    unavailable: 0,
    generation,
    nextOffset: 256,
  });
  expect(
    await tauriDevice.discover(scopeId, new AbortController().signal),
  ).toEqual({
    ok: false,
    error: "transportError",
  });
  expect(mockInvoke).toHaveBeenCalledTimes(4);
});

test("assembles a directory-only page and validates file parent references", async () => {
  const root = "d447126b-9f5c-4797-a3cb-b54a150c1cdb";
  const empty = "a447126b-9f5c-4797-a3cb-b54a150c1cdb";
  const generation = "4c20fcb9-bd8e-4dd5-bacc-ae5801567157";
  mockInvoke
    .mockResolvedValueOnce({
      status: "selected",
      scope: { scopeId, label: "Synthetic", capabilities: ["discover"] },
    })
    .mockResolvedValueOnce({
      status: "complete",
      generation,
      examined: 256,
      unavailable: 0,
      nextOffset: 256,
      files: Array.from({ length: 256 }, (_, index) => ({
        fileId: `file-${index}`,
        displayName: "Sample.txt",
        parentId: root,
      })),
    })
    .mockResolvedValueOnce({
      files: [],
      directories: [
        { id: root, parentId: null, name: "Workspace", selectable: true },
        { id: empty, parentId: root, name: "Empty", selectable: true },
      ],
    });
  await tauriDevice.selectScope();
  const result = await tauriDevice.discover(
    scopeId,
    new AbortController().signal,
  );
  expect(result.ok && result.value.directories?.map((dir) => dir.name)).toEqual(
    ["Workspace", "Empty"],
  );
});
