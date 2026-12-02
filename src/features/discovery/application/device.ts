import type {
  Discovery,
  DiscoveryBatch,
  FileId,
  Result,
  ScopeId,
  ScopeSelection,
} from "./contracts";

export interface DeviceAdapter {
  selectScope(
    workspaceId?: string,
    files?: boolean,
    library?: boolean,
  ): Promise<Result<ScopeSelection>>;
  discover(
    scopeId: ScopeId,
    signal: AbortSignal,
    overviewOnly?: boolean,
    onProgress?: (batch: DiscoveryBatch) => void,
  ): Promise<Result<Discovery>>;
  readFile(
    scopeId: ScopeId,
    fileId: FileId,
    maxBytes: number,
    signal: AbortSignal,
  ): Promise<Result<Uint8Array>>;
  clearScope(scopeId: ScopeId): Promise<Result<void>>;
}
