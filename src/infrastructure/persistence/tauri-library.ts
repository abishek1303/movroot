import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import {
  fileIdSchema,
  selectionSchema,
  type ScopeId,
  type FileId,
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
  async files(query, offset, workspace) {
    return filesPage.parse(
      await invoke("list_library_files", {
        request: { query, offset, workspace },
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

const checkpointSchema = z
  .strictObject({
    checkpoint: z.strictObject({
      workspace: z.uuid(),
      analysis: z.uuid().nullable(),
      plan: z.uuid().nullable(),
      proposal: z.uuid().nullable(),
      resumeAnalysis: z.boolean(),
    }),
    selection: selectionSchema.nullable(),
  })
  .nullable();

export async function restoreActiveWorkspace() {
  const restored = checkpointSchema.parse(
    await invoke("restore_active_workspace"),
  );
  if (restored?.selection?.status === "selected") {
    trackScope(restored.selection.scope.scopeId, false);
  }
  if (!restored) return undefined;
  return {
    ...restored.checkpoint,
    scope:
      restored.selection?.status === "selected"
        ? restored.selection.scope
        : undefined,
  };
}

export async function workflowSelection(
  scopeId: ScopeId,
  generation: string,
  selected?: FileId[],
) {
  return z
    .array(fileIdSchema)
    .nullable()
    .parse(
      await invoke("workspace_selection", {
        request: { scopeId, generation, selected },
      }),
    );
}
