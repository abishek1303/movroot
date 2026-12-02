import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import {
  workspaceExclusionState,
  type ExclusionChange,
  selectionSchema,
  type ScopeId,
} from "../../features/discovery/application/contracts";
import {
  fileDetails,
  fileRow,
  libraryPageSize,
  sourceRow,
  type LibraryPort,
} from "../../features/library/application/library";
import { trackScope } from "../device/tauri-device";

const count = z.number().int().nonnegative();
const filesPage = z.strictObject({
  rows: z.array(fileRow).max(libraryPageSize),
  count,
});
const sourcesPage = z.strictObject({
  rows: z.array(sourceRow).max(libraryPageSize),
  count,
});

export const tauriLibrary: LibraryPort = {
  async files(query, offset, size) {
    return filesPage.parse(
      await invoke("list_library_files", {
        request: { query, offset, size },
      }),
    );
  },
  async sources(query, offset) {
    return sourcesPage.parse(
      await invoke("list_library_sources", { request: { query, offset } }),
    );
  },
  async details({ id, version, result }) {
    return fileDetails.parse(
      await invoke("library_file_details", {
        request: { id, version, result },
      }),
    );
  },
  async fileAction({ id, version, result }, action) {
    await invoke("library_file_action", {
      request: { id, version, result },
      action,
    });
  },
  async recordSync(sourceId, outcome) {
    await invoke("record_library_sync", { sourceId, outcome });
  },
  async reopenFile(fileId) {
    const response = selectionSchema.parse(
      await invoke("reopen_library_file", { fileId }),
    );
    if (response.status !== "selected")
      throw new Error("Could not verify the file.");
    trackScope(response.scope.scopeId, true);
    return response.scope;
  },
  async reopen(sourceId) {
    const response = selectionSchema.parse(
      await invoke("reopen_library_source", { sourceId }),
    );
    if (response.status !== "selected")
      throw new Error("Could not verify the source.");
    trackScope(response.scope.scopeId, true);
    return response.scope;
  },
  async remove(sourceId) {
    await invoke("remove_library_source", { sourceId });
  },
  async refreshWatch() {
    await invoke("refresh_library_watch");
  },
  async changed() {
    return z.boolean().parse(await invoke("library_changes"));
  },
  async register(scopeId) {
    await invoke("register_library_scope", { scopeId });
  },
};

export async function releaseSpendingLimit(value?: number) {
  return count.parse(await invoke("release_spending_limit", { value }));
}

export async function workflowExclusions(
  scopeId: ScopeId,
  generation: string,
  change?: ExclusionChange,
) {
  return workspaceExclusionState.parse(
    await invoke("workspace_exclusions", {
      request: { scopeId, generation, change },
    }),
  );
}
