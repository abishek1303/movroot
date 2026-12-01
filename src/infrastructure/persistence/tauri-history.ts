import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import {
  historyRows,
  type HistoryPage,
  type HistoryQuery,
  type HistoryRepository,
} from "../../features/history/application/history";

export const tauriHistory: HistoryRepository = {
  async read<Q extends HistoryQuery>(
    query: Q,
    before?: number,
    search?: string,
  ) {
    const page = z.strictObject({
      rows: z
        .array(historyRows[query.kind])
        .max(query.kind === "organizationSnapshot" ? 256 : 25),
      next: z.number().int().positive().nullable(),
    });
    return page.parse(
      await invoke("read_workspace_history", {
        request: { query, before, search },
      }),
    ) as HistoryPage<Q["kind"]>;
  },
};
