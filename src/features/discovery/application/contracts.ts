import { z } from "zod";

export const scopeIdSchema = z.string().min(1).max(128).brand<"ScopeId">();
export const scopeSchema = z.strictObject({
  scopeId: scopeIdSchema,
  label: z.string().min(1).max(510),
  capabilities: z.array(z.enum(["discover", "read"])).max(2),
});
export const selectionSchema = z.discriminatedUnion("status", [
  z.strictObject({ status: z.literal("selected"), scope: scopeSchema }),
  z.strictObject({ status: z.literal("cancelled") }),
]);
export const deviceErrorSchema = z.enum([
  "invalidRequest",
  "scopeInactive",
  "unsupportedResource",
  "permissionDenied",
  "busy",
  "cancelled",
  "unavailable",
  "transportError",
  "unknownFile",
  "limitExceeded",
  "resourceChanged",
  "excludedResource",
  "decodeFailed",
  "pdfEncrypted",
]);

export type ScopeId = z.infer<typeof scopeIdSchema>;
export type DeviceScope = z.infer<typeof scopeSchema>;
export type ScopeSelection = z.infer<typeof selectionSchema>;
export type DeviceError = z.infer<typeof deviceErrorSchema>;
export type Result<T> =
  { ok: true; value: T } | { ok: false; error: DeviceError };

export const fileIdSchema = z.string().min(1).max(128).brand<"FileId">();
export const workspaceExclusionState = z.strictObject({
  files: z.array(fileIdSchema),
  folders: z.array(z.uuid()),
  proposalFiles: z.array(fileIdSchema),
  excludedFiles: z.array(fileIdSchema),
});
export type WorkspaceExclusions = z.infer<typeof workspaceExclusionState>;
export type ExclusionChange = {
  kind: "file" | "folder" | "proposalFile";
  id: string;
  excluded: boolean;
};
const directories = z.array(
  z.strictObject({
    id: z.uuid(),
    parentId: z.uuid().nullable(),
    name: z.string().min(1).max(510),
    selectable: z.boolean(),
  }),
);
export const discoverySchema = z.strictObject({
  status: z.enum(["complete", "partial", "truncated", "cancelled"]),
  files: z.array(
    z.strictObject({
      fileId: fileIdSchema,
      displayName: z.string().min(1).max(510),
      parentPath: z.array(z.string().min(1).max(96)).max(32).optional(),
      parentId: z.uuid().optional(),
      extension: z.string().min(1).max(32).optional(),
      sizeBytes: z.number().int().nonnegative().optional(),
    }),
  ),
  directories: directories.optional(),
  generation: z.uuid().optional(),
  workspaceId: z.uuid().optional(),
  persistence: z.literal("unavailable").optional(),
  fileCount: z.number().int().nonnegative().optional(),
  eligibleFileCount: z.number().int().nonnegative().optional(),
  examined: z.number().int().min(0),
  unavailable: z.number().int().min(0),
});

export const listingPageSchema = z.strictObject({
  files: discoverySchema.shape.files.max(256),
  directories: directories.max(256).optional(),
  nextOffset: z.number().int().min(256).optional(),
});
export const discoveryBatchSchema = z
  .strictObject({
    files: listingPageSchema.shape.files,
    directories: directories.max(256),
  })
  .refine(({ files, directories }) => files.length + directories.length <= 256);

export type DiscoveryBatch = z.infer<typeof discoveryBatchSchema>;

export const discoveryStartSchema = discoverySchema.extend({
  ...listingPageSchema.shape,
  streamedDirectoryCount: z.number().int().positive().optional(),
  generation: z.uuid().optional(),
});

export type Discovery = z.infer<typeof discoverySchema>;

export type FileId = z.infer<typeof fileIdSchema>;
