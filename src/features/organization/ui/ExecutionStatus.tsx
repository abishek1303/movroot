import {
  executionActive,
  executionReasons,
  type ExecutionStatus as Status,
} from "../application/execution";

export function ExecutionStatus({
  status,
  error,
  cancel,
}: {
  status?: Status;
  error?: string;
  cancel: () => void;
}) {
  if (!status && !error) return null;
  const counts = status?.counts;
  const reason = error ?? status?.reason;
  const state =
    status &&
    {
      checking: "Checking files…",
      running: "Applying filesystem changes…",
      stopping: "Finishing the current change…",
      completed: "Filesystem changes completed",
      partial: "Some filesystem changes completed",
      failed: "Filesystem changes failed",
      cancelled: "Remaining changes cancelled",
      interrupted: "Filesystem changes interrupted",
      blocked: "Filesystem changes blocked",
      noChanges: "No eligible filesystem changes",
    }[status.phase];
  const severity =
    error ||
    status?.phase === "failed" ||
    status?.phase === "blocked" ||
    status?.phase === "interrupted"
      ? "error"
      : status?.phase === "partial"
        ? "warning"
        : "info";
  return (
    <section
      aria-label="Filesystem changes"
      className="workflow-notice"
      data-severity={severity}
    >
      <div role={severity === "error" ? "alert" : "status"}>
        {state && <p>{state}</p>}
        {counts && !!counts.total && (
          <p>
            {counts.completed} completed · {counts.failed} failed ·{" "}
            {counts.skipped} skipped · {counts.needsReview} need review
          </p>
        )}
        {!!counts?.directoriesCreated && (
          <p>{counts.directoriesCreated} directories created</p>
        )}
        {reason && !status?.issues.length && (
          <p>
            {executionReasons[reason] ??
              "Movroot could not complete this filesystem action."}
          </p>
        )}
      </div>
      {!!status?.rows.length && (
        <details>
          <summary>Recent changes</summary>
          <ul>
            {status.rows.slice(-12).map((row) => (
              <li key={row.stepId}>
                {row.from} → {row.to} · {row.state}
              </li>
            ))}
          </ul>
        </details>
      )}
      {status && executionActive(status.phase) && (
        <button type="button" onClick={cancel}>
          Cancel remaining changes
        </button>
      )}
    </section>
  );
}
