import { z } from "zod";
import type { FileId, ScopeId } from "../../discovery/application/contracts";
import type { ImageMode, Ready, SemanticFileAnalysis } from "./contracts";

const count = z.number().int().nonnegative();
export const usageSchema = z.strictObject({
  input: count,
  output: count,
  cached: count,
  reasoning: count,
  estimated: count,
  reserved: count,
  inFlight: count,
  unresolved: count,
  ambiguous: count,
  upperEstimate: z.boolean(),
});

export const emptyTotals = {
  input: 0,
  output: 0,
  cached: 0,
  reasoning: 0,
  estimated: 0,
  reserved: 0,
  inFlight: 0,
  unresolved: 0,
  ambiguous: 0,
  upperEstimate: false,
};
export type FileAnalysisUsage = typeof emptyTotals;

export interface FileAnalysisRepository {
  candidates?(
    scope: ScopeId,
    files: FileId[],
    mode: ImageMode,
  ): Promise<FileId[]>;
  loadUsage(): Promise<FileAnalysisUsage>;
  cached?(
    scope: ScopeId,
    files: FileId[],
    imageMode: ImageMode,
    signal: AbortSignal,
  ): Promise<
    {
      fileId: FileId;
      format: Ready["format"];
      coverage: Ready["coverage"];
      receipt?: string;
      result: SemanticFileAnalysis;
    }[]
  >;
}
