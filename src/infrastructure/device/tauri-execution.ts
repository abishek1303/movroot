import { invoke } from "@tauri-apps/api/core";
import { z } from "zod";
import {
  executionStatus,
  type ExecutionPort,
} from "../../features/organization/application/execution";

const started = z.strictObject({ taskId: z.uuid() });

export const tauriExecution: ExecutionPort = {
  async start(binding, requestId, action) {
    return started.parse(
      await invoke("start_organization_execution", {
        request: { binding, requestId, action },
      }),
    ).taskId;
  },
  async updates(scopeId, taskId, after) {
    return executionStatus.parse(
      await invoke("organization_execution_updates", {
        request: { scopeId, taskId, after },
      }),
    );
  },
  async reconcile(binding, runId, action) {
    await invoke("reconcile_organization_execution", {
      request: { binding, runId, action },
    });
  },
  async cancel(scopeId, taskId) {
    await invoke("cancel_organization_execution", {
      request: { scopeId, taskId },
    });
  },
};
