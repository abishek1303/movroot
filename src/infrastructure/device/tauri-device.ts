import { invoke } from "@tauri-apps/api/core";
import {
  deviceErrorSchema,
  discoveryStartSchema,
  listingPageSchema,
  fileIdSchema,
  scopeIdSchema,
  selectionSchema,
} from "../../features/discovery/application/contracts";
import type { DeviceAdapter } from "../../features/discovery/application/device";

function normalizeError(value: unknown) {
  const error = deviceErrorSchema.safeParse(value);
  return error.success ? error.data : "transportError";
}

let activeScope: { scopeId: string; requestId: number } | undefined;

export async function runScopedDeviceOperation<T>(
  scopeId: Parameters<DeviceAdapter["discover"]>[0],
  signal: AbortSignal,
  execute: (request: { scopeId: string; requestId: number }) => Promise<T>,
) {
  if (signal.aborted) throw "cancelled";
  if (activeScope?.scopeId !== scopeId) throw "scopeInactive";
  const request = { scopeId, requestId: ++activeScope.requestId };
  const cancel = () => {
    void invoke("cancel_device_operation", { request }).catch(() => undefined);
  };
  signal.addEventListener("abort", cancel, { once: true });
  try {
    return await execute(request);
  } finally {
    signal.removeEventListener("abort", cancel);
  }
}

export const tauriDevice: DeviceAdapter = {
  async selectScope(workspaceId, files) {
    try {
      const response = selectionSchema.safeParse(
        await invoke("select_device_scope", {
          request: files ? { files: true } : workspaceId ? { workspaceId } : {},
        }),
      );
      if (response.success && response.data.status === "selected") {
        activeScope = { scopeId: response.data.scope.scopeId, requestId: 0 };
      }
      return response.success
        ? { ok: true, value: response.data }
        : { ok: false, error: "transportError" };
    } catch (error) {
      return { ok: false, error: normalizeError(error) };
    }
  },

  async discover(scopeId, signal) {
    if (signal.aborted) return { ok: false, error: "cancelled" };
    if (activeScope?.scopeId !== scopeId)
      return { ok: false, error: "scopeInactive" };
    const request = { scopeId, requestId: ++activeScope.requestId };
    const cancel = () => {
      void invoke("cancel_device_operation", { request }).catch(
        () => undefined,
      );
    };
    signal.addEventListener("abort", cancel, { once: true });
    try {
      const response = discoveryStartSchema.parse(
        await invoke("discover_device_files", { request }),
      );
      const { generation, nextOffset, ...listing } = response;
      let next = nextOffset;
      while (next !== undefined) {
        if (signal.aborted) return { ok: false, error: "cancelled" };
        if (
          !generation ||
          next !== listing.files.length + (listing.directories?.length ?? 0)
        )
          return { ok: false, error: "transportError" };
        const page = listingPageSchema.parse(
          await invoke("read_device_listing_page", {
            request: { scopeId, generation, offset: next },
          }),
        );
        if (
          page.files.length + (page.directories?.length ?? 0) === 0 ||
          page.files.length + (page.directories?.length ?? 0) > 256 ||
          (listing.directories?.length ?? 0) + (page.directories?.length ?? 0) >
            40_001 ||
          listing.files.length + page.files.length > 10_000
        )
          return { ok: false, error: "transportError" };
        listing.files.push(...page.files);
        if (page.directories?.length)
          (listing.directories ??= []).push(...page.directories);
        next = page.nextOffset;
      }
      if (signal.aborted) return { ok: false, error: "cancelled" };
      if (listing.directories?.length) {
        const directoryById = new Map(
          listing.directories.map((directory) => [directory.id, directory]),
        );
        const roots = listing.directories.filter(
          (directory) => directory.parentId === null,
        );
        if (
          directoryById.size !== listing.directories.length ||
          roots.length !== 1
        )
          return { ok: false, error: "transportError" };
        for (const directory of listing.directories) {
          let parent = directory.parentId;
          let depth = 0;
          while (parent) {
            const node = directoryById.get(parent);
            if (!node?.selectable || ++depth > (directory.selectable ? 32 : 33))
              return { ok: false, error: "transportError" };
            parent = node.parentId;
          }
        }
        if (
          listing.files.some(
            (file) =>
              !file.parentId || !directoryById.get(file.parentId)?.selectable,
          )
        )
          return { ok: false, error: "transportError" };
      }
      return {
        ok: true,
        value: { ...listing, ...(generation && { generation }) },
      };
    } catch (error) {
      return { ok: false, error: normalizeError(error) };
    } finally {
      signal.removeEventListener("abort", cancel);
    }
  },

  async readFile(scopeId, fileId, maxBytes, signal) {
    if (signal.aborted) return { ok: false, error: "cancelled" };
    if (activeScope?.scopeId !== scopeId)
      return { ok: false, error: "scopeInactive" };
    if (
      !fileIdSchema.safeParse(fileId).success ||
      !Number.isSafeInteger(maxBytes) ||
      maxBytes < 1 ||
      maxBytes > 8 * 1024 * 1024
    ) {
      return { ok: false, error: "invalidRequest" };
    }
    const operation = { scopeId, requestId: ++activeScope.requestId };
    const cancel = () => {
      void invoke("cancel_device_operation", { request: operation }).catch(
        () => undefined,
      );
    };
    signal.addEventListener("abort", cancel, { once: true });
    try {
      const bytes = await invoke("read_device_file", {
        request: { ...operation, fileId, maxBytes },
      });
      const limit = 2 * 1024 * 1024;
      return !signal.aborted &&
        bytes instanceof ArrayBuffer &&
        bytes.byteLength <= limit
        ? { ok: true, value: new Uint8Array(bytes) }
        : { ok: false, error: signal.aborted ? "cancelled" : "transportError" };
    } catch (error) {
      return { ok: false, error: normalizeError(error) };
    } finally {
      signal.removeEventListener("abort", cancel);
    }
  },

  async clearScope(scopeId) {
    if (!scopeIdSchema.safeParse(scopeId).success) {
      return { ok: false, error: "invalidRequest" };
    }
    try {
      const response = await invoke("clear_device_scope", {
        request: { scopeId },
      });
      if (
        (response === null || response === undefined) &&
        activeScope?.scopeId === scopeId
      ) {
        activeScope = undefined;
      }
      return response === null || response === undefined
        ? { ok: true, value: undefined }
        : { ok: false, error: "transportError" };
    } catch (error) {
      return { ok: false, error: normalizeError(error) };
    }
  },
};
