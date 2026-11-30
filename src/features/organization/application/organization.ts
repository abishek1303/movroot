import { z } from "zod";
import type { FileId } from "../../discovery/application/contracts";

export const organizationPlan = z.strictObject({
  id: z.uuid(),
  run: z.uuid(),
  revision: z.number().int().nonnegative(),
  approved: z.boolean(),
  approvedActionCount: z.number().int().min(0).max(10_000).optional(),
  applyRun: z.uuid().nullable().optional(),
  partial: z.boolean(),
  folders: z
    .array(
      z.strictObject({
        id: z.string(),
        parent: z.string().nullable(),
        name: z.string(),
        kind: z.enum(["create", "existing"]),
        why: z.string().nullable(),
      }),
    )
    .max(128),
  rows: z
    .array(
      z.strictObject({
        file: z.uuid(),
        version: z.uuid(),
        listingFile: z.uuid().nullable(),
        name: z.string(),
        kind: z.enum([
          "keep",
          "place",
          "review",
          "held",
          "reasoningIncomplete",
          "inherited",
        ]),
        reason: z.string().nullable(),
        folder: z.string().nullable(),
        stem: z.string().nullable(),
        useStem: z.boolean(),
        decision: z.enum(["pending", "accepted", "rejected"]),
        stale: z.boolean(),
        applied: z.boolean().optional(),
      }),
    )
    .max(10_000),
});

export type Plan = z.infer<typeof organizationPlan>;
export type PlanRow = Plan["rows"][number];
export type Decision = PlanRow["decision"];
export type OrganizationScope = { scopeId: string; listingGeneration: string };
export type Edit = {
  plan: string;
  revision: number;
  file: FileId | string;
  folder: string | null;
  stem: string | null;
  decision: Decision;
};
export interface OrganizationPort {
  generate(
    scope: OrganizationScope,
    originalImages: boolean,
    parent?: string,
    base?: string,
    excluded?: string[],
  ): Promise<string>;
  bindCurrentFolder?(
    scope: OrganizationScope,
    planId: string,
    editRevision: number,
    listingFileId: FileId,
  ): Promise<{ folderId: string; editRevision: number }>;
  addFolder(
    scope: OrganizationScope,
    folder: NewOrganizationFolder,
  ): Promise<void>;
  cancel(scope: OrganizationScope): Promise<void>;
  read(scope: OrganizationScope, plan?: string): Promise<Plan | null>;
  edit(scope: OrganizationScope, edit: Edit): Promise<void>;
  acceptMoves(
    scope: OrganizationScope,
    plan: string,
    revision: number,
  ): Promise<void>;
  check(
    scope: OrganizationScope,
    plan: string,
    revision: number,
    acknowledged: boolean,
  ): Promise<string>;
  approve(
    scope: OrganizationScope,
    plan: string,
    revision: number,
    acknowledged: boolean,
    validation: string,
  ): Promise<void>;
}

export type NewOrganizationFolder = {
  plan: string;
  revision: number;
  parent: string | null;
  name: string;
  existing: boolean;
};

export const proposalResponseMessages: Readonly<Record<string, string>> = {
  schemaMismatch:
    "Ember returned an unusable proposal. Usage may still be recorded.",
  proposalWireShape:
    "Ember returned an unexpected proposal structure. Usage may still be recorded.",
  invalidFolderGraph:
    "Ember returned an invalid folder hierarchy or exceeded folder limits. Usage may still be recorded.",
  invalidProposalChoices:
    "Ember returned invalid file assignments or destinations. Usage may still be recorded.",
  proposalVerdictRejected:
    "Movroot could not validate the staged proposal. Usage may still be recorded.",
  privateOutput:
    "Movroot withheld the proposal because its output did not pass privacy checks.",
  invalidJson:
    "Ember did not return readable proposal data. Usage may still be recorded.",
  invalidResponse:
    "Ember returned an unexpected response. Usage may still be recorded.",
  unexpectedOutput:
    "Ember returned unexpected proposal content. Usage may still be recorded.",
  outputExhausted:
    "Ember ran out of output space before completing the proposal. Usage may still be recorded.",
  missingOutput: "Ember returned no proposal. Usage may still be recorded.",
  refused: "Ember declined to generate a proposal.",
  publicationFailed:
    "Movroot could not save the proposal. Refresh the workspace and check History.",
  authentication: "Ember rejected the configured credential. Check Settings.",
  accessDenied:
    "The configured credential does not have access to this Ember operation.",
  rateLimited: "Ember is limiting requests. Wait before trying again.",
  requestRejected:
    "Ember rejected the proposal request. Check History before trying again.",
};
