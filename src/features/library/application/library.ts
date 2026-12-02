import { z } from "zod";
import type { DeviceScope } from "../../discovery/application/contracts";
import type { FileAction } from "../../search/application/search";

const id = z.uuid();

export const fileRow = z.strictObject({
  id,
  name: z.string(),
  parents: z.array(z.string()),
  extension: z.string().nullable(),
  summary: z.string().nullable(),
  sources: z.array(
    z.strictObject({ id, label: z.string(), folder: z.boolean() }),
  ),
  workspace: id,
  version: id.nullable(),
  result: id.nullable(),
  lastScan: z.number().int().nonnegative().nullable(),
  sourceStatus: z.string().nullable(),
  status: z.string(),
});
export const sourceRow = z.strictObject({
  id,
  label: z.string(),
  workspace: id,
  kind: z.enum(["File", "Folder"]),
  status: z.string(),
  updated: z.number().int().nonnegative().nullable(),
});
export const fileDetails = z.strictObject({
  summary: z.string(),
  category: z.string(),
  observations: z.array(z.string()),
  tags: z.array(z.string()),
  parents: z.array(z.string()),
  workspace: id,
});

export type FileRow = z.infer<typeof fileRow>;
export type SourceRow = z.infer<typeof sourceRow>;
export type FileDetails = z.infer<typeof fileDetails>;
export type Page<T> = { rows: T[]; count: number };
export const libraryPageSizes = [10, 25, 50] as const;
export const libraryPageSize = libraryPageSizes[2];

export interface LibraryPort {
  files(query: string, offset: number, size: number): Promise<Page<FileRow>>;
  sources(query: string, offset: number): Promise<Page<SourceRow>>;
  details(file: FileRow): Promise<FileDetails>;
  fileAction(file: FileRow, action: FileAction): Promise<void>;
  recordSync(
    sourceId: string,
    outcome: "synced" | "partial" | "unavailable" | "needsAttention",
  ): Promise<void>;
  reopenFile(fileId: string): Promise<DeviceScope>;
  reopen(sourceId: string): Promise<DeviceScope>;
  remove(sourceId: string): Promise<void>;
  refreshWatch(): Promise<void>;
  changed(): Promise<boolean>;
  register(scope: DeviceScope["scopeId"]): Promise<void>;
}
