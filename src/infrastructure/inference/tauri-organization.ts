import { organizationWire } from "../../features/organization/application/wire";
import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import {
  organizationPlan,
  type OrganizationPort,
  type OrganizationScope,
} from "../../features/organization/application/organization";

async function bound(scope: OrganizationScope) {
  const sessionId = z.uuid().parse(await invoke("file_analysis_session"));
  return { ...scope, sessionId };
}

export const tauriOrganization: OrganizationPort = {
  async generate(scope, originalImages, parent, base, excluded) {
    const binding = await bound(scope);
    let finished = false;
    const result = invoke("start_organization_run", {
      request: {
        binding,
        originalImages,
        parent: parent ?? null,
        base: base ?? null,
        excluded: excluded ?? [],
      },
    })
      .then(
        (value) => ({ ok: true as const, value }),
        (error: unknown) => ({ ok: false as const, error }),
      )
      .finally(() => {
        finished = true;
      });
    const contract = z
      .strictObject({
        receipt: z.uuid(),
        schema: z.enum(["direct", "evidence", "taxonomy", "assign"]),
        value: z.unknown(),
      })
      .nullable();
    while (!finished) {
      await new Promise((resolve) => globalThis.setTimeout(resolve, 150));
      if (finished) break;
      try {
        const candidate = contract.parse(
          await invoke("organization_run_updates", { binding }),
        );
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
      } catch {
        // A revoked listing or a transient read is resolved by the bound native run.
      }
    }
    const completion = await result;
    if (!completion.ok) throw completion.error;
    return z.uuid().parse(completion.value);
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
  async check(scope, plan, revision, acknowledged) {
    return z.uuid().parse(
      await invoke("check_organization_plan", {
        binding: await bound(scope),
        plan,
        revision,
        acknowledged,
      }),
    );
  },
  async approve(scope, plan, revision, acknowledged, validation) {
    await invoke("approve_organization_plan", {
      binding: await bound(scope),
      plan,
      revision,
      acknowledged,
      validation,
    });
  },
};
