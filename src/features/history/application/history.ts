import { z } from "zod";

const count = z.number().int().nonnegative();
const cursor = count.positive();
const scanStatus = z.enum(["complete", "partial", "truncated"]);
const runStatus = z.enum([
  "running",
  "completed",
  "cancelled",
  "stopped",
  "interrupted",
]);
const itemStatus = z.enum([
  "queued",
  "claimed",
  "awaitingValidation",
  "succeeded",
  "failed",
  "cancelled",
  "skipped",
  "interrupted",
]);
const usage = {
  cost: count.nullable(),
  reserve: count.nullable(),
  upperEstimate: z.union([z.literal(0), z.literal(1)]).nullable(),
};
const file = {
  id: cursor,
  name: z.string(),
  revision: cursor,
  summary: z.string().nullable(),
};

export const historyRows = {
  organizationSessions: z.strictObject({
    id: z.uuid(),
    workspaceId: z.uuid(),
    name: z.string(),
    at: count,
    status: z.string(),
    files: count,
    cost: count.nullable(),
    upperEstimate: z.union([z.literal(0), z.literal(1)]).nullable(),
    plan: z.uuid().nullable(),
    applyRun: z.uuid().nullable(),
    applyAt: count.nullable(),
    stopReason: z.string().nullable(),
    undoEligible: z.union([z.literal(0), z.literal(1)]),
    needsReview: z.union([z.literal(0), z.literal(1)]),
    recoveryRun: z.uuid().nullable(),
    canContinue: z.union([z.literal(0), z.literal(1)]),
  }),
  organizationSnapshot: z.strictObject({
    id: cursor,
    folder: z.boolean(),
    before: z.array(z.string()).max(33).nullable(),
    after: z.array(z.string()).max(33).nullable(),
    verification: z.string().nullable().optional(),
  }),
  filesystemRuns: z.strictObject({
    id: z.uuid(),
    plan: z.uuid(),
    at: count,
    kind: z.enum(["apply", "undo"]),
    status: z.string(),
    completed: count,
    directoriesCreated: count,
    needsReview: count,
    closedUnresolved: count,
    undoEligible: count,
    reversed: count,
  }),
  filesystemSteps: z.strictObject({
    id: cursor,
    from: z.string().nullable(),
    to: z.string(),
    status: z.string(),
    reason: z.string().nullable(),
    verification: z.string(),
    evidenceOrigin: z.enum(["live", "recovered"]).nullable(),
  }),
  workspaces: z.strictObject({
    id: z.uuid(),
    name: z.string(),
    at: count,
    status: scanStatus,
    files: count,
    analyzed: count,
  }),
  scans: z.strictObject({
    id: cursor,
    startedAt: count,
    at: count,
    status: scanStatus,
    files: count,
    analyzed: count,
    examined: count,
    unavailable: count,
  }),
  runs: z.strictObject({
    id: z.uuid(),
    startedAt: count,
    at: count.nullable(),
    status: runStatus,
    files: count,
    analyzed: count,
    model: z.string(),
    parentRunId: z.uuid().nullable().optional(),
    stopReason: z.string().nullable().optional(),
    ...usage,
  }),
  organizationRuns: z.strictObject({
    id: z.uuid(),
    status: z.enum([
      "running",
      "completed",
      "partial",
      "failed",
      "cancelled",
      "interrupted",
    ]),
    at: count,
    plan: z.uuid().nullable(),
    approved: count.nullable(),
    stopReason: z.string().nullable(),
    files: count,
    ...usage,
  }),
  organizationFiles: z.strictObject({
    id: cursor,
    name: z.string(),
    status: z.string(),
    decision: z.enum(["accepted", "rejected", "pending"]),
    destination: z.string().nullable(),
    stem: z.string().nullable(),
  }),
  scanFiles: z.strictObject({ ...file, size: count.nullable() }),
  runFiles: z.strictObject({
    ...file,
    historicalName: z.union([z.literal(0), z.literal(1)]),
    status: itemStatus,
    failure: z.string().nullable(),
    completionSource: z.enum(["provider", "cache"]).nullable().optional(),
    ...usage,
  }),
};

export type HistoryQuery =
  | { kind: "organizationSessions" }
  | { kind: "organizationSnapshot"; runId: string }
  | { kind: "workspaces" }
  | { kind: "scans" | "runs"; workspaceId: string }
  | { kind: "organizationRuns" | "filesystemRuns"; workspaceId: string }
  | { kind: "filesystemSteps"; runId: string }
  | { kind: "organizationFiles"; planId: string }
  | { kind: "scanFiles"; scanId: number }
  | { kind: "runFiles"; runId: string };

export type HistoryRow<K extends HistoryQuery["kind"]> = z.infer<
  (typeof historyRows)[K]
>;
export type HistoryPage<K extends HistoryQuery["kind"]> = {
  rows: HistoryRow<K>[];
  next: number | null;
};
export interface HistoryRepository {
  read<Q extends HistoryQuery>(
    query: Q,
    before?: number,
    search?: string,
    pageSize?: HistoryPageSize,
  ): Promise<HistoryPage<Q["kind"]>>;
}

export type OrganizationIntent = {
  workspaceId?: string;
  plan?: string;
  parent?: string;
  undoRun?: string;
  inspectRun?: string;
  closeStep?: number;
};

export const historyPageSizes = [10, 25, 50] as const;
export type HistoryPageSize = (typeof historyPageSizes)[number];
