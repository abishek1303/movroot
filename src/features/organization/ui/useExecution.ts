import { useRef, useState } from "react";
import {
  executionActive,
  type ExecutionAction,
  type ExecutionPort,
  type ExecutionStatus,
  type Reconciliation,
} from "../application/execution";
import type { OrganizationScope } from "../application/organization";

export function useExecution(port: ExecutionPort) {
  const active = useRef<{ scopeId: string; id?: string } | undefined>(
    undefined,
  );
  const [scopeId, setScopeId] = useState<string>();
  const [requestedAction, setRequestedAction] = useState<ExecutionAction>();
  const [status, setStatus] = useState<ExecutionStatus>();
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);

  async function start(binding: OrganizationScope, action: ExecutionAction) {
    if (active.current) return undefined;
    const token: { scopeId: string; id?: string } = {
      scopeId: binding.scopeId,
    };
    active.current = token;
    setRequestedAction(action);
    setScopeId(binding.scopeId);
    setBusy(true);
    setStatus(undefined);
    setError(undefined);
    try {
      token.id = await port.start(binding, crypto.randomUUID(), action);
      let cursor = 0;
      const issues: ExecutionStatus["issues"] = [];
      for (;;) {
        const next = await port.updates(token.scopeId, token.id, cursor);
        issues.push(...next.issues);
        if (
          next.issues.length === 0 ||
          cursor === 0 ||
          next.cursor === next.highWater
        ) {
          setStatus({ ...next, issues: [...issues] });
        }
        cursor = next.cursor;
        if (!executionActive(next.phase) && cursor === next.highWater)
          return { ...next, issues: [...issues] };
        await new Promise((resolve) => setTimeout(resolve, 250));
      }
    } catch (error) {
      setError(String(error));
      return undefined;
    } finally {
      active.current = undefined;
      setBusy(false);
    }
  }

  async function cancel() {
    const task = active.current;
    if (!task?.id) return;
    try {
      await port.cancel(task.scopeId, task.id);
    } catch (error) {
      setError(String(error));
    }
  }

  async function reconcile(
    binding: OrganizationScope,
    runId: string,
    action: Reconciliation,
  ) {
    if (active.current) return false;
    setRequestedAction(undefined);
    active.current = { scopeId: binding.scopeId };
    setScopeId(binding.scopeId);
    setBusy(true);
    setStatus(undefined);
    setError(undefined);
    try {
      await port.reconcile(binding, runId, action);
      return true;
    } catch (error) {
      setError(String(error));
      return false;
    } finally {
      active.current = undefined;
      setBusy(false);
    }
  }

  return {
    start,
    cancel,
    reconcile,
    status,
    error,
    busy,
    scopeId,
    requestedAction,
  };
}
