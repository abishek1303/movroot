import { z } from "zod";
import {
  fileIdSchema,
  type FileId,
} from "../../discovery/application/contracts";

export const organizationPlan = z.strictObject({
  id: z.uuid(),
  run: z.uuid(),
  revision: z.number().int().nonnegative(),
  approved: z.boolean(),
  current: z.boolean().optional(),
  approvedActionCount: z.number().int().min(0).optional(),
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
  rows: z.array(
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
      explicitOperation: z.boolean().optional(),
      decision: z.enum(["pending", "accepted", "rejected"]),
      included: z.boolean(),
      sourceName: z.string().nullable().optional(),
      sourceExtension: z.string().optional(),
      sourceParents: z.array(z.string()).optional(),
      effectiveName: z.string().nullable().optional(),
      stale: z.boolean(),
      applied: z.boolean().optional(),
    }),
  ),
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
const previewFolders = z
  .array(
    z.strictObject({
      id: z.string(),
      parent: z.string().nullable(),
      name: z.string(),
      proposed: z.boolean(),
    }),
  )
  .max(128);
const previewAssignments = z
  .array(
    z.strictObject({
      fileId: fileIdSchema,
      folder: z.string().nullable(),
    }),
  )
  .max(150);
export const proposalUpdate = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("folders"), folders: previewFolders }),
  z.strictObject({
    kind: z.literal("assignments"),
    assignments: previewAssignments,
  }),
]);
export type ProposalUpdate = z.infer<typeof proposalUpdate>;

export interface OrganizationPort {
  generate(
    scope: OrganizationScope,
    originalImages: boolean,
    parent?: string,
    base?: string,
    selected?: string[],
    retryPossible?: boolean,
    onPreview?: (updates: ProposalUpdate[]) => void,
    signal?: AbortSignal,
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
  repair(
    scope: OrganizationScope,
    plan: string,
    revision: number,
    excluded: string[],
  ): Promise<void>;
  edit(scope: OrganizationScope, edit: Edit): Promise<void>;
  acceptMoves(
    scope: OrganizationScope,
    plan: string,
    revision: number,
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
  proposalFolderCount:
    "Ember proposed more folders than the workspace limit allows.",
  proposalDirectFolderCount:
    "Ember proposed more folders than allowed for these files.",
  proposalFolderShape:
    "Ember returned a folder entry with missing or invalid fields.",
  proposalFolderName:
    "Ember proposed a folder name that does not meet naming rules.",
  proposalFolderId: "Ember returned an invalid folder identifier.",
  proposalFolderDuplicateId: "Ember reused a folder identifier.",
  proposalFolderDuplicateName:
    "Ember proposed duplicate folder names in the same location.",
  proposalFolderEvidence:
    "Ember referenced missing or invalid file evidence for a folder.",
  proposalFolderDescription:
    "Ember exceeded the length limit for a folder description.",
  proposalFolderCycle:
    "Ember proposed folders that contain one another in a loop.",
  proposalFolderParent: "Ember referenced a parent folder that does not exist.",
  proposalFolderDepth:
    "Ember proposed folders nested more than three levels deep.",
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
