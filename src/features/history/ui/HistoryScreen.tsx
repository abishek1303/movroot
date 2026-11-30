import { ChevronLeft, ChevronRight } from "lucide-react";
import { proposalResponseMessages } from "../../organization/application/organization";
import {
  createContext,
  useContext,
  useEffect,
  useState,
  type ReactNode,
} from "react";
import type {
  HistoryPage,
  HistoryQuery,
  HistoryRepository,
  HistoryRow,
  OrganizationIntent,
} from "../application/history";

const when = (time: number) => new Date(time).toLocaleString();
const money = (cost: number) => `$${(cost / 1_000_000_000).toFixed(6)}`;
const label = (status: string) =>
  status === "awaitingValidation"
    ? "Awaiting validation"
    : status[0].toUpperCase() + status.slice(1);

function Usage({
  value,
}: {
  value: Pick<HistoryRow<"runs">, "cost" | "reserve" | "upperEstimate">;
}) {
  return (
    <span className="history-meta">
      {value.cost !== null && (
        <span>
          {value.upperEstimate ? "Upper estimate" : "Estimated usage"}{" "}
          {money(value.cost)}
        </span>
      )}
      {value.reserve !== null && (
        <span>Outstanding reserve {money(value.reserve)}</span>
      )}
      {value.cost === null && value.reserve === null && (
        <span>No usage recorded</span>
      )}
    </span>
  );
}

const HistoryRefresh = createContext("");

function Paged<Q extends HistoryQuery>({
  repository,
  query,
  empty,
  render,
}: {
  repository: HistoryRepository;
  query: Q;
  empty: string;
  render: (row: HistoryRow<Q["kind"]>) => ReactNode;
}) {
  const [search, setSearch] = useState("");
  const queryKey = JSON.stringify(query);
  const refreshKey = useContext(HistoryRefresh);
  const resultKey = JSON.stringify([queryKey, search, refreshKey]);
  const [trail, setTrail] = useState<number[]>([]);
  const [retry, setRetry] = useState(0);
  const before = trail.at(-1);
  const [result, setResult] = useState<{
    before?: number;
    key: string;
    retry: number;
    page?: HistoryPage<Q["kind"]>;
  }>();
  useEffect(() => {
    let active = true;
    void repository.read(JSON.parse(queryKey) as Q, before, search.trim()).then(
      (page) => {
        if (active) setResult({ before, retry, key: resultKey, page });
      },
      () => {
        if (active) setResult({ before, retry, key: resultKey });
      },
    );
    return () => {
      active = false;
    };
  }, [before, queryKey, repository, resultKey, retry, search]);
  const current =
    result?.key === resultKey &&
    result.before === before &&
    result?.retry === retry
      ? result
      : undefined;
  return (
    <>
      <input
        type="search"
        aria-label="Search history"
        placeholder="Search history…"
        maxLength={128}
        value={search}
        onChange={(event) => {
          setSearch(event.target.value);
          setTrail([]);
        }}
      />
      {!current ? (
        <p role="status">Loading history…</p>
      ) : !current.page ? (
        <p role="status">
          Could not load history.{" "}
          <button type="button" onClick={() => setRetry(retry + 1)}>
            Retry
          </button>
        </p>
      ) : current.page.rows.length ? (
        <ul className="history-list">
          {current.page.rows.map((row) => (
            <li key={row.id}>{render(row)}</li>
          ))}
        </ul>
      ) : (
        <p>{search ? "No matching records." : empty}</p>
      )}
      {(trail.length > 0 || current?.page?.next) && (
        <nav
          className="history-actions collection-pages"
          aria-label="History pages"
        >
          <button
            type="button"
            aria-label="Previous page"
            disabled={!trail.length}
            onClick={() => setTrail(trail.slice(0, -1))}
          >
            <ChevronLeft aria-hidden="true" size={16} />
          </button>
          <span className="page-indicator">Page {trail.length + 1}</span>
          <button
            type="button"
            aria-label="Next page"
            disabled={!current?.page?.next}
            onClick={() => {
              const next = current?.page?.next;
              if (next) setTrail([...trail, next]);
            }}
          >
            <ChevronRight aria-hidden="true" size={16} />
          </button>
        </nav>
      )}
    </>
  );
}

const workspaces = { kind: "workspaces" } as const;

export function HistoryScreen({
  repository,
  refreshKey,
  reopen,
  reopenOrganization,
}: {
  repository: HistoryRepository;
  refreshKey: string;
  reopen(parentRunId?: string): void;
  reopenOrganization(intent: OrganizationIntent): void;
}) {
  const [workspace, setWorkspace] = useState<HistoryRow<"workspaces">>();
  const [detail, setDetail] = useState<
    { kind: "scanFiles"; scanId: number } | { kind: "runFiles"; runId: string }
  >();
  const [proposal, setProposal] = useState<string>();
  const [mode, setMode] = useState<
    "scans" | "runs" | "organization" | "filesystem"
  >("filesystem");
  const [execution, setExecution] = useState<string>();

  return (
    <HistoryRefresh.Provider value={refreshKey}>
      <section className="history" aria-labelledby="history-title">
        <h2 id="history-title">History</h2>
        {workspace ? (
          <>
            <div className="history-actions">
              <button
                type="button"
                onClick={() => {
                  if (detail) setDetail(undefined);
                  else setWorkspace(undefined);
                }}
              >
                {detail ? "Back to runs" : "All workspaces"}
              </button>
              <button type="button" onClick={() => reopen()}>
                Reopen with picker
              </button>
            </div>
            <h3>{workspace.name}</h3>
            {detail?.kind === "scanFiles" ? (
              <Paged
                key={`scan-${detail.scanId}`}
                repository={repository}
                query={detail}
                empty="No files recorded in this scan."
                render={(row) => (
                  <>
                    <strong>{row.name}</strong>
                    <span className="history-meta">
                      Revision {row.revision}
                      {row.size === null
                        ? ""
                        : ` · ${row.size.toLocaleString()} bytes`}
                    </span>
                    {row.summary && <p>{row.summary}</p>}
                  </>
                )}
              />
            ) : detail?.kind === "runFiles" ? (
              <Paged
                key={detail.runId}
                repository={repository}
                query={detail}
                empty="No files recorded in this run."
                render={(row) => (
                  <>
                    <strong>{row.name}</strong>
                    <span className="history-meta">
                      {label(row.status)} · Revision {row.revision}
                      {row.historicalName ? "" : " · Catalog filename"}
                    </span>
                    {row.failure && <p>{row.failure}</p>}
                    {row.completionSource === "cache" && (
                      <p>Reused saved analysis</p>
                    )}
                    {row.summary && <p>{row.summary}</p>}
                    <Usage value={row} />
                  </>
                )}
              />
            ) : (
              <>
                <div className="history-actions">
                  <button
                    type="button"
                    aria-pressed={mode === "scans"}
                    onClick={() => setMode("scans")}
                  >
                    Discovery scans
                  </button>
                  <button
                    type="button"
                    aria-pressed={mode === "runs"}
                    onClick={() => setMode("runs")}
                  >
                    Analysis runs
                  </button>
                  <button
                    type="button"
                    aria-pressed={mode === "organization"}
                    onClick={() => {
                      setMode("organization");
                      setProposal(undefined);
                    }}
                  >
                    Organization
                  </button>
                  <button
                    type="button"
                    aria-pressed={mode === "filesystem"}
                    onClick={() => {
                      setExecution(undefined);
                      setMode("filesystem");
                    }}
                  >
                    Filesystem changes
                  </button>
                </div>
                {mode === "filesystem" ? (
                  execution ? (
                    <>
                      <button
                        type="button"
                        onClick={() => setExecution(undefined)}
                      >
                        Back to filesystem changes
                      </button>
                      <Paged
                        repository={repository}
                        query={{ kind: "filesystemSteps", runId: execution }}
                        empty="No filesystem steps recorded."
                        render={(row) => (
                          <>
                            <span>
                              {row.from} → {row.to}
                            </span>
                            <span>
                              {row.status} · {row.verification}
                              {row.evidenceOrigin === "recovered" &&
                                " · Reconciled from disk"}
                            </span>
                            {row.reason && <p>{row.reason}</p>}
                            {row.status === "needsReview" && (
                              <button
                                type="button"
                                onClick={() =>
                                  reopenOrganization({
                                    workspaceId: workspace.id,
                                    inspectRun: execution,
                                    closeStep: row.id,
                                  })
                                }
                              >
                                Leave as is with picker
                              </button>
                            )}
                          </>
                        )}
                      />
                    </>
                  ) : (
                    <Paged
                      repository={repository}
                      query={{
                        kind: "filesystemRuns",
                        workspaceId: workspace.id,
                      }}
                      empty="No filesystem changes recorded."
                      render={(row) => (
                        <>
                          <button
                            type="button"
                            onClick={() => setExecution(row.id)}
                          >
                            {when(row.at)}
                          </button>
                          <span>
                            {row.kind === "apply" ? "Apply" : "Undo"} ·{" "}
                            {row.status} · {row.completed} completed
                          </span>
                          <button
                            type="button"
                            onClick={() =>
                              reopenOrganization({
                                plan: row.plan,
                                workspaceId: workspace.id,
                                inspectRun: row.id,
                              })
                            }
                          >
                            Check current state with picker
                          </button>
                          {!!row.directoriesCreated && (
                            <span>
                              {row.directoriesCreated} directories created
                            </span>
                          )}
                          {!!row.needsReview && (
                            <span>{row.needsReview} need review</span>
                          )}
                          {!!row.reversed && (
                            <span>
                              {row.reversed === row.completed &&
                              !row.needsReview &&
                              !row.closedUnresolved
                                ? "Undone"
                                : "Partially undone"}{" "}
                              · {row.reversed} reversed
                            </span>
                          )}
                          {row.kind === "apply" && !!row.undoEligible && (
                            <button
                              type="button"
                              onClick={() =>
                                reopenOrganization({
                                  plan: row.plan,
                                  workspaceId: workspace.id,
                                  undoRun: row.id,
                                })
                              }
                            >
                              Undo with picker
                            </button>
                          )}
                        </>
                      )}
                    />
                  )
                ) : mode === "scans" ? (
                  <Paged
                    key={`scans-${workspace.id}`}
                    repository={repository}
                    query={{ kind: "scans", workspaceId: workspace.id }}
                    empty="No historical scans recorded for this workspace."
                    render={(row) => (
                      <>
                        <button
                          type="button"
                          onClick={() =>
                            setDetail({ kind: "scanFiles", scanId: row.id })
                          }
                        >
                          {when(row.at)}
                        </button>
                        <span className="history-meta">
                          {label(row.status)} · {row.files} files ·{" "}
                          {row.analyzed} analyzed · {row.examined} examined
                          {row.unavailable
                            ? ` · ${row.unavailable} unavailable`
                            : ""}
                        </span>
                        <span className="history-meta">
                          Started {when(row.startedAt)}
                        </span>
                      </>
                    )}
                  />
                ) : mode === "organization" ? (
                  proposal ? (
                    <>
                      <button onClick={() => setProposal(undefined)}>
                        Back to organization runs
                      </button>
                      <Paged
                        repository={repository}
                        query={{ kind: "organizationFiles", planId: proposal }}
                        empty="No proposal members."
                        render={(row) => (
                          <>
                            <span>{row.name}</span>
                            <span className="history-meta">
                              {row.status} · {row.decision}
                              {row.decision !== "rejected" && row.destination
                                ? ` · ${row.destination}`
                                : ""}
                            </span>
                          </>
                        )}
                      />
                    </>
                  ) : (
                    <Paged
                      repository={repository}
                      query={{
                        kind: "organizationRuns",
                        workspaceId: workspace.id,
                      }}
                      empty="No organization runs recorded for this workspace."
                      render={(row) => (
                        <>
                          <span>{when(row.at)}</span>
                          <span className="history-meta">
                            {label(row.status)} · {row.files} files
                            {row.approved ? " · Approved" : ""}
                          </span>
                          {row.stopReason && (
                            <p>
                              {proposalResponseMessages[row.stopReason] ??
                                row.stopReason}
                            </p>
                          )}
                          <Usage value={row} />
                          {row.plan && (
                            <button
                              onClick={() => setProposal(row.plan ?? undefined)}
                            >
                              View proposal
                            </button>
                          )}
                          {row.plan && (
                            <button
                              onClick={() =>
                                reopenOrganization({
                                  plan: row.plan ?? undefined,
                                })
                              }
                            >
                              Reopen with picker
                            </button>
                          )}
                          {[
                            "interrupted",
                            "failed",
                            "cancelled",
                            "partial",
                          ].includes(row.status) && (
                            <button
                              onClick={() =>
                                reopenOrganization({ parent: row.id })
                              }
                            >
                              Continue with picker
                            </button>
                          )}
                        </>
                      )}
                    />
                  )
                ) : (
                  <Paged
                    key={`runs-${workspace.id}`}
                    repository={repository}
                    query={{ kind: "runs", workspaceId: workspace.id }}
                    empty="No analysis runs recorded for this workspace."
                    render={(row) => (
                      <>
                        <button
                          type="button"
                          onClick={() =>
                            setDetail({ kind: "runFiles", runId: row.id })
                          }
                        >
                          {when(row.startedAt)}
                        </button>
                        <span className="history-meta">
                          {label(row.status)} · {row.model} · {row.analyzed}/
                          {row.files} successful
                        </span>
                        {row.at !== null && (
                          <span className="history-meta">
                            Ended {when(row.at)}
                          </span>
                        )}
                        {row.stopReason && row.stopReason !== "finished" && (
                          <p>{row.stopReason}</p>
                        )}
                        {row.parentRunId && (
                          <p>Continued from a previous run</p>
                        )}
                        <Usage value={row} />
                        {row.status !== "running" && (
                          <button type="button" onClick={() => reopen(row.id)}>
                            Continue with picker
                          </button>
                        )}
                      </>
                    )}
                  />
                )}
              </>
            )}
          </>
        ) : (
          <Paged
            repository={repository}
            query={workspaces}
            empty="No workspaces scanned yet."
            render={(row) => (
              <>
                <button
                  type="button"
                  onClick={() => {
                    setMode("filesystem");
                    setWorkspace(row);
                  }}
                >
                  {row.name}
                </button>
                <span className="history-meta">
                  Last scan {when(row.at)} · {label(row.status)} · {row.files}{" "}
                  known files · {row.analyzed} analyzed
                </span>
              </>
            )}
          />
        )}
      </section>
    </HistoryRefresh.Provider>
  );
}
