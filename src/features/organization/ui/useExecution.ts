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
  const [status, setStatus] = useState<ExecutionStatus>();
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);

  async function start(binding: OrganizationScope, action: ExecutionAction) {
    if (active.current) return false;
    const token: { scopeId: string; id?: string } = {
      scopeId: binding.scopeId,
    };
    active.current = token;
    setBusy(true);
    setStatus(undefined);
    setError(undefined);
    try {
      token.id = await port.start(binding, crypto.randomUUID(), action);
      let cursor = 0;
      for (;;) {
        const next = await port.updates(token.scopeId, token.id, cursor);
        setStatus(next);
        cursor = next.cursor;
        if (!executionActive(next.phase) && cursor === next.highWater)
          return !!next.runId;
        await new Promise((resolve) => setTimeout(resolve, 250));
      }
    } catch (error) {
      setError(String(error));
      return false;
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
    active.current = { scopeId: binding.scopeId };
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

  return { start, cancel, reconcile, status, error, busy };
}
