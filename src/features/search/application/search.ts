import { z } from "zod";
import type { Failure } from "../../inference/application/contracts";
import type { Result } from "../../inference/application/provider";
import type { Result as DeviceResult } from "../../discovery/application/contracts";

const id = z.uuid();
export const workspacesSchema = z.array(
  z.strictObject({ id, label: z.string().min(1).max(255) }),
);

const hitSchema = z.strictObject({
  id,
  version: id,
  result: id,
  workspace: id,
  workspaceLabel: z.string().max(255),
  name: z.string().min(1).max(255),
  extension: z.string().max(32).nullable(),
  parents: z.array(z.string().max(255)).max(128),
  reason: z.string().min(1).max(360),
  access: z.enum(["verified", "indexed"]),
  summary: z.string().max(2048),
  category: z.string().max(2048),
  tags: z.array(z.string().max(2048)).max(32),
  observations: z.array(z.string().max(2048)).max(32),
});

export const answerSchema = z
  .strictObject({
    outcome: z.enum(["answered", "insufficientEvidence", "noMatches"]),
    answer: z.string().min(1).max(1800),
    files: z.array(hitSchema).max(12),
    estimatedNanos: z.number().int().nonnegative().nullable(),
    viaEmber: z.boolean(),
  })
  .refine(
    ({ outcome, files }) =>
      new Set(files.map((file) => file.id)).size === files.length &&
      (outcome !== "answered" || files.length > 0) &&
      (outcome !== "noMatches" || files.length === 0),
  );

export type Workspace = z.infer<typeof workspacesSchema>[number];
export type SearchHit = z.infer<typeof hitSchema>;
export type SearchAnswer = z.infer<typeof answerSchema>;
export type FileAction = "open" | "reveal" | "preview";

export interface SearchPort {
  workspaces(): Promise<Result<Workspace[]>>;
  ask(
    question: string,
    workspace: string | null,
    signal: AbortSignal,
    allowance?: number,
  ): Promise<Result<SearchAnswer>>;
  file(hit: SearchHit, action: FileAction): Promise<DeviceResult<Uint8Array>>;
}

export function createSearch(port: SearchPort): SearchPort {
  return {
    workspaces: () => port.workspaces(),
    async ask(question, workspace, signal, allowance) {
      const text = question.trim();
      if (!text || new TextEncoder().encode(text).length > 1200)
        return { ok: false, error: { code: "invalidRequest" } };
      if (signal.aborted) return { ok: false, error: { code: "cancelled" } };
      const response = await port.ask(text, workspace, signal, allowance);
      if (signal.aborted) return { ok: false, error: { code: "cancelled" } };
      if (
        response.ok &&
        workspace &&
        response.value.files.some((file) => file.workspace !== workspace)
      )
        return { ok: false, error: { code: "invalidResponse" } };
      return response;
    },
    file: (hit, action) => port.file(hit, action),
  };
}

export function searchFailure(code: Failure["code"]) {
  switch (code) {
    case "searchContextRequired":
      return "Scan files in Library to start asking questions about them.";
    case "credentialMissing":
    case "invalidCredential":
    case "authentication":
    case "credentialStore":
      return "Configure a valid Ember API key in Settings to ask about these files.";
    case "budgetExceeded":
      return "The current AI allowance has been reached.";
    case "cancelled":
      return "Search cancelled. An already submitted question may still incur a charge.";
    case "resourceChanged":
      return "A supporting file changed during search. Ask again to check the current catalog.";
    case "busy":
      return "Finish or cancel the current AI operation and try again.";
    case "rateLimited":
      return "Ember is temporarily rate limited. Try again shortly.";
    case "invalidRequest":
      return "Enter a shorter question and try again.";
    case "persistenceUnavailable":
      return "The local file catalog is temporarily unavailable.";
    default:
      return "Ember couldn’t complete this search. Try again in a moment.";
  }
}
