import { z } from "zod";
import type { OrganizationScope } from "./organization";

const count = z.number().int().nonnegative();
export const executionStatus = z.strictObject({
  taskId: z.uuid(),
  runId: z.uuid().nullable(),
  phase: z.enum([
    "checking",
    "running",
    "stopping",
    "completed",
    "partial",
    "failed",
    "cancelled",
    "interrupted",
    "blocked",
    "noChanges",
  ]),
  reason: z.string().nullable(),
  counts: z.strictObject({
    total: count,
    completed: count,
    failed: count,
    skipped: count,
    pending: count,
    needsReview: count,
    directoriesCreated: count,
  }),
  cursor: count,
  highWater: count,
  issues: z
    .array(z.strictObject({ file: z.uuid(), reason: z.string() }))
    .max(64)
    .default([]),
  rows: z
    .array(
      z.strictObject({
        stepId: count,
        from: z.string(),
        to: z.string(),
        state: z.string(),
        reason: z.string().nullable(),
      }),
    )
    .max(64),
});

export type ExecutionStatus = z.infer<typeof executionStatus>;
export type ExecutionAction =
  | { kind: "apply"; planId: string; editRevision: number }
  | { kind: "undo"; applyRunId: string };

export type Reconciliation =
  { kind: "inspect" } | { kind: "closeUnresolved"; stepId: number };

export interface ExecutionPort {
  start(
    binding: OrganizationScope,
    requestId: string,
    action: ExecutionAction,
  ): Promise<string>;
  updates(
    scopeId: string,
    taskId: string,
    after: number,
  ): Promise<ExecutionStatus>;
  reconcile(
    binding: OrganizationScope,
    runId: string,
    action: Reconciliation,
  ): Promise<void>;
  cancel(scopeId: string, taskId: string): Promise<void>;
}

export function executionActive(phase: ExecutionStatus["phase"]) {
  return ["checking", "running", "stopping"].includes(phase);
}

export const executionReasons: Readonly<Record<string, string>> = {
  alreadyApplied:
    "This approved plan already has an execution record in History.",
  busy: "Finish the current workspace operation before applying changes.",
  scopeInactive: "Choose the matching workspace again.",
  scopeRevoked: "The workspace was closed or changed before execution.",
  approvalChanged: "The approval or a source revision has changed.",
  validationFailed: "Some placements need attention. No files moved.",
  sourceChanged: "A file has moved or changed since it was approved.",
  excludedFromWorkflow: "A file or folder is excluded from this workflow.",
  targetOccupied: "A destination is occupied. Choose a vacant destination.",
  directoryChanged: "A destination folder was replaced, moved, or is occupied.",
  dependencyFailed: "A destination folder could not be created.",
  unsupportedResource:
    "This workspace, destination, or operation is unsupported.",
  permissionDenied:
    "The operating system denied access to a file or destination.",
  journalUnavailable:
    "The operation journal is unavailable. Restart Movroot before making changes.",
  needsReview:
    "Check the recorded locations in History before making more changes.",
  unexpectedMutation:
    "A file changed during the operation. Check the recorded locations in History.",
};
