import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import { fileIdSchema } from "../../features/discovery/application/contracts";
import {
  coverageSchema,
  semanticAnalysis,
} from "../../features/file-analysis/application/contracts";
import {
  usageSchema,
  type FileAnalysisRepository,
} from "../../features/file-analysis/application/persistence";

const cachePageSize = 16;

const cachedResult = z.strictObject({
  fileId: fileIdSchema,
  receipt: z.uuid(),
  published: z.boolean(),
  format: z.enum(["png", "jpeg", "text", "markdown", "json", "csv", "pdf"]),
  coverage: coverageSchema,
  result: z.unknown(),
});

export async function publish(
  scopeId: string,
  fileId: string,
  receipt: string,
  accepted: boolean,
  imageMode?: "prepared" | "original",
) {
  return z.boolean().parse(
    await invoke("validate_recovered_file_analysis", {
      request: {
        scopeId,
        fileId,
        receipt,
        accepted,
        ...(imageMode === "original" && { imageMode }),
      },
    }),
  );
}

export const tauriFileAnalysisPersistence = {
  async loadUsage() {
    return usageSchema.parse(await invoke("file_analysis_usage"));
  },
  async candidates(scopeId, fileIds, imageMode) {
    return z
      .array(fileIdSchema)
      .max(fileIds.length)
      .parse(
        await invoke("file_analysis_cache_candidates", {
          request: { scopeId, fileIds, imageMode },
        }),
      );
  },
  async cached(scopeId, files, imageMode, signal) {
    const hits = [];
    for (let start = 0; start < files.length && !signal.aborted;) {
      const page = z
        .strictObject({
          entries: z.array(z.unknown()).max(cachePageSize),
          examined: z
            .number()
            .int()
            .min(1)
            .max(Math.min(cachePageSize, files.length - start)),
        })
        .parse(
          await invoke("load_file_analysis_cache", {
            request: {
              scopeId,
              fileIds: files.slice(start, start + cachePageSize),
              imageMode,
            },
          }),
        );
      start += page.examined;
      for (const row of page.entries) {
        const entry = cachedResult.safeParse(row);
        if (!entry.success || signal.aborted) continue;
        const { receipt, published, ...data } = entry.data;
        const result = semanticAnalysis.safeParse(data.result);
        if (
          !published &&
          !(await publish(
            scopeId,
            data.fileId,
            receipt,
            result.success,
            imageMode,
          ))
        )
          continue;
        if (result.success) {
          const value = result.data;
          hits.push({
            ...data,
            receipt,
            result: published
              ? value
              : {
                  ...value,
                  summary: value.summary
                    .slice(0, 512)
                    .replace(/[\uD800-\uDBFF]$/, ""),
                  topic: null,
                  likelyPurpose: null,
                  observations: [],
                  tags: [],
                  entities: [],
                  sensitivity: [],
                  uncertainty: value.uncertainty.length
                    ? ["Uncertain classification"]
                    : [],
                },
          });
        }
      }
    }
    return hits;
  },
} satisfies FileAnalysisRepository;
