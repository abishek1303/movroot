import { organizationWire } from "../../features/organization/application/wire";
import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import {
  organizationPlan,
  proposalUpdate,
  type OrganizationPort,
  type OrganizationScope,
} from "../../features/organization/application/organization";

async function bound(scope: OrganizationScope) {
  const sessionId = z.uuid().parse(await invoke("file_analysis_session"));
  return { ...scope, sessionId };
}

export const tauriOrganization: OrganizationPort = {
  async generate(
    scope,
    originalImages,
    parent,
    base,
    selected,
    retryPossible,
    onPreview,
    signal,
  ) {
    const binding = await bound(scope);
    if (signal?.aborted) throw "cancelled";
    const requestId = crypto.randomUUID();
    const cancel = () => {
      void invoke("cancel_organization_run", { binding, requestId }).catch(
        () => undefined,
      );
    };
    signal?.addEventListener("abort", cancel, { once: true });
    let finished = false;
    const result = invoke("start_organization_run", {
      request: {
        binding,
        requestId,
        originalImages,
        parent: parent ?? null,
        base: base ?? null,
        selected: selected ?? [],
        retryPossible: retryPossible ?? false,
      },
    })
      .then(
        (value) => ({ ok: true as const, value }),
        (error: unknown) => ({ ok: false as const, error }),
      )
      .finally(() => {
        finished = true;
      });
    const candidateContract = z
      .strictObject({
        receipt: z.uuid(),
        schema: z.enum(["direct", "evidence", "taxonomy", "assign"]),
        value: z.unknown(),
      })
      .nullable();
    const updatesContract = z.strictObject({
      candidate: candidateContract,
      preview: z.array(z.unknown()).max(8),
    });
    try {
      let cursor = 0;
      while (!finished && !signal?.aborted) {
        await new Promise((resolve) => globalThis.setTimeout(resolve, 150));
        if (finished || signal?.aborted) break;
        try {
          const { candidate, preview } = updatesContract.parse(
            await invoke("organization_run_updates", { binding, cursor }),
          );
          if (signal?.aborted) break;
          if (candidate) {
            const accepted = organizationWire[candidate.schema].safeParse(
              candidate.value,
            ).success;
            await invoke("validate_organization_results", {
              binding,
              receipt: candidate.receipt,
              accepted,
            });
          }
          cursor += preview.length;
          const updates = z.array(proposalUpdate).safeParse(preview);
          if (
            !finished &&
            !signal?.aborted &&
            updates.success &&
            updates.data.length
          )
            onPreview?.(updates.data);
        } catch {
          // A revoked listing or a transient read is resolved by the bound native run.
        }
      }
      if (signal?.aborted) throw "cancelled";
      const completion = await result;
      if (!completion.ok) throw completion.error;
      return z.uuid().parse(completion.value);
    } finally {
      signal?.removeEventListener("abort", cancel);
    }
  },
  async bindCurrentFolder(scope, planId, editRevision, listingFileId) {
    return z
      .strictObject({
        folderId: z.uuid(),
        editRevision: z.number().int().nonnegative(),
      })
      .parse(
        await invoke("bind_organization_current_folder", {
          binding: await bound(scope),
          planId,
          editRevision,
          listingFileId,
        }),
      );
  },
  async addFolder(scope, folder) {
    await invoke("add_organization_folder", {
      binding: await bound(scope),
      folder,
    });
  },
  async cancel(scope) {
    await invoke("cancel_organization_run", { binding: await bound(scope) });
  },
  async read(scope, plan) {
    return organizationPlan.nullable().parse(
      await invoke("read_organization_workspace", {
        binding: await bound(scope),
        plan: plan ?? null,
      }),
    );
  },
  async repair(scope, plan, revision, excluded) {
    await invoke("repair_organization_plan", {
      binding: await bound(scope),
      repair: { plan, revision, excluded },
    });
  },
  async edit(scope, edit) {
    await invoke("edit_organization_plan", {
      binding: await bound(scope),
      edit,
    });
  },
  async acceptMoves(scope, plan, revision) {
    await invoke("accept_organization_moves", {
      binding: await bound(scope),
      plan,
      revision,
    });
  },
};
