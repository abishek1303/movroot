import { usageSchema as tokenUsageSchema } from "../../inference/application/contracts";
import policy from "../../../../fixtures/file-analysis-policy.json";
import type {
  Failure,
  InferenceMetrics,
} from "../../inference/application/contracts";
import {
  emptyTotals,
  usageSchema,
  type FileAnalysisRepository,
  type FileAnalysisUsage,
} from "./persistence";
import type { SemanticFileAnalysis } from "./contracts";
import { z } from "zod";
import {
  fileIdSchema,
  scopeIdSchema,
  type FileId,
  type ScopeId,
} from "../../discovery/application/contracts";
import {
  entrySchema,
  semanticAnalysis,
  type Entry,
  type ImageMode,
} from "./contracts";

export const bindingSchema = z.strictObject({
  sessionId: z.uuid(),
  scopeId: scopeIdSchema,
  listingGeneration: z.uuid(),
  runId: z.uuid(),
});

const sequence = z.number().int().nonnegative();
export const packetSchema = z.strictObject({
  binding: bindingSchema,
  phase: z.enum([
    "preflight",
    "initializing",
    "running",
    "draining",
    "terminal",
  ]),
  reason: z.string().nullable(),
  cursor: sequence,
  highWater: sequence,
  usage: usageSchema.optional(),
  counts: z.record(z.string(), sequence),
  finalSequence: sequence.nullable(),
  rows: z
    .array(
      z.strictObject({
        sequence,
        fileId: fileIdSchema,
        state: z.enum([
          "ready",
          "excluded",
          "dispatching",
          "awaitingValidation",
          "succeeded",
          "reused",
          "summarized",
          "failed",
          "cancelled",
          "skipped",
        ]),
        entry: entrySchema.nullable(),
        error: z.string().nullable(),
        receipt: z.uuid().nullable(),
        result: semanticAnalysis.nullable(),
        metrics: z
          .strictObject({
            provider: z.string(),
            model: z.string(),
            elapsedMs: sequence,
            usage: tokenUsageSchema.optional(),
            cost: z
              .strictObject({
                currency: z.literal("USD"),
                nanodollars: sequence,
                upperEstimate: z.boolean(),
              })
              .optional(),
            diagnostics: z
              .strictObject({
                httpStatus: z.number().int().min(100).max(599),
                schemaVersion: z.string(),
              })
              .optional(),
          })
          .optional(),
      }),
    )
    .max(64),
  candidates: z
    .array(z.strictObject({ receipt: z.uuid(), value: z.unknown() }))
    .max(8),
});
export type Binding = z.infer<typeof bindingSchema>;
export type RunPacket = z.infer<typeof packetSchema>;
export interface AnalysisRunPort {
  start(
    scope: ScopeId,
    generation: string,
    files: FileId[],
    mode: ImageMode,
    budget: number,
    parentRunId?: string,
    retryIds?: FileId[],
    wholeSource?: boolean,
    signal?: AbortSignal,
    freshScan?: boolean,
  ): Promise<Binding>;
  updates(binding: Binding, afterSequence: number): Promise<RunPacket>;
  validate(
    binding: Binding,
    verdicts: { receipt: string; accepted: boolean }[],
  ): Promise<void>;
  cancel(binding: Binding): Promise<void>;
  detail(
    scope: ScopeId,
    generation: string,
    file: FileId,
    mode: ImageMode,
    receipt: string,
  ): Promise<SemanticFileAnalysis>;
  continuation(
    scope: ScopeId,
    generation: string,
    parentRunId: string,
    cursor?: number,
  ): Promise<ContinuationPage>;
}

export const continuationPageSchema = z.strictObject({
  rows: z
    .array(
      z.strictObject({
        name: z.string(),
        fileId: fileIdSchema.nullable(),
        status: z.enum(["eligible", "changed", "missing"]),
      }),
    )
    .max(64),
  next: sequence.nullable(),
});
export type ContinuationPage = z.infer<typeof continuationPageSchema>;

export const fileAnalysisPolicy = policy;
export type Attempt = {
  dispatch: "local" | "dispatched" | "ambiguous";
  metrics?: InferenceMetrics;
  receipt?: string;
} & ({ result: SemanticFileAnalysis } | { error: Failure });

export type FileProgress =
  | { state: "queued" | "analyzing" | "skipped" | "cancelled" }
  | { state: "summarized"; summary: string }
  | {
      state: "excluded";
      reason: Extract<Entry, { status: "excluded" }>["error"];
      metadataOnly?: boolean;
    }
  | { state: "finished"; attempt: Attempt };

export function createFileAnalysis(
  scheduler: AnalysisRunPort,
  repository?: FileAnalysisRepository,
) {
  let totals = emptyTotals;
  return {
    scheduler,
    repository,
    usage: () => totals,
    acceptUsage: (usage: FileAnalysisUsage) => {
      totals = usage;
    },
    async refreshUsage() {
      if (repository) totals = await repository.loadUsage();
    },
  };
}
export type FileAnalysis = ReturnType<typeof createFileAnalysis>;
