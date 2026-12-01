import { historyPageSizes, type HistoryPageSize } from "../application/history";
import {
  FolderExplorer,
  folderPath,
  type ExplorerFolder,
} from "../../file-analysis/ui/FolderExplorer";

import { fileIdSchema } from "../../discovery/application/contracts";
import { gsap, useGSAP } from "../../../components/motion/engine";
import { ArrowLeft, Folder, RefreshCw } from "lucide-react";
import { PageControls } from "../../../components/Pagination";
import { FilesystemBrowser } from "../../file-analysis/ui/FilesystemBrowser";
import {
  AnalyzeStatus,
  type Status,
} from "../../file-analysis/ui/AnalyzeFileRow";
import { proposalResponseMessages } from "../../organization/application/organization";
import {
  createContext,
  useContext,
  useEffect,
  useState,
  useMemo,
  useRef,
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
  status === "noChanges"
    ? "No changes needed"
    : status === "proposed"
      ? "Proposal ready"
      : status === "awaitingValidation"
        ? "Awaiting validation"
        : (status[0]?.toUpperCase() ?? "") + status.slice(1);

function HistoryStatus({ status }: { status: string }) {
  const kind: Status = [
    "complete",
    "completed",
    "noChanges",
    "succeeded",
    "applied",
    "ready",
  ].includes(status)
    ? "successful"
    : ["failed", "needsReview", "blocked", "unavailable"].includes(status)
      ? "failed"
      : ["running", "discovering", "awaitingValidation"].includes(status)
        ? "processing"
        : status === "cancelled"
          ? "cancelled"
          : "skipped";
  return (
    <span className="history-status" data-outcome={status}>
      <AnalyzeStatus status={kind} label={label(status)} motion={false} />
      {label(status)}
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
  const [pageSize, setPageSize] = useState<HistoryPageSize>(25);
  const list = useRef<HTMLDivElement>(null);

  function goToPage(cursors: number[]) {
    if (list.current) list.current.scrollTop = 0;
    setTrail(cursors);
  }
  const isOverview = query.kind === "organizationSessions";
  const requestedPageSize = isOverview ? pageSize : undefined;
  const queryKey = JSON.stringify(query);
  const refreshKey = useContext(HistoryRefresh);
  const resultKey = JSON.stringify([
    queryKey,
    search,
    refreshKey,
    requestedPageSize,
  ]);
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
    void repository
      .read(JSON.parse(queryKey) as Q, before, search.trim(), requestedPageSize)
      .then(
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
  }, [
    before,
    queryKey,
    repository,
    resultKey,
    retry,
    search,
    requestedPageSize,
  ]);
  const current =
    result?.key === resultKey &&
    result.before === before &&
    result?.retry === retry
      ? result
      : undefined;
  return (
    <FilesystemBrowser
      title="History"
      query={search}
      onSearch={(value) => {
        setSearch(value);
        goToPage([]);
      }}
      searchLimit={128}
      scrollRef={list}
      footer={
        <PageControls
          pageSizeControl={
            isOverview ? (
              <label className="history-page-size">
                Runs per page
                <select
                  value={pageSize}
                  onChange={(event) => {
                    const size = historyPageSizes.find(
                      (value) => String(value) === event.target.value,
                    );
                    if (size !== undefined) {
                      setPageSize(size);
                      goToPage([]);
                    }
                  }}
                >
                  {historyPageSizes.map((size) => (
                    <option key={size} value={size}>
                      {size}
                    </option>
                  ))}
                </select>
              </label>
            ) : undefined
          }
          label="History pages"
          indicator={`Page ${trail.length + 1}`}
          range={
            current?.page?.rows.length
              ? `${(trail.length * pageSize + 1).toLocaleString()}–${(trail.length * pageSize + current.page.rows.length).toLocaleString()} ${isOverview ? "runs" : "steps"}`
              : undefined
          }
          onPrevious={
            trail.length ? () => goToPage(trail.slice(0, -1)) : undefined
          }
          onNext={
            current?.page?.next
              ? () => {
                  const next = current.page?.next;
                  if (next) goToPage([...trail, next]);
                }
              : undefined
          }
        />
      }
    >
      {!current ? (
        <p role="status">Loading history…</p>
      ) : !current.page ? (
        <div className="history-load-error">
          <p role="status">Could not load history.</p>
          <button
            type="button"
            aria-label="Retry loading history"
            onClick={() => setRetry((attempt) => attempt + 1)}
          >
            <RefreshCw aria-hidden="true" />
            Retry
          </button>
        </div>
      ) : current.page.rows.length ? (
        <ul className="history-list" data-collection={query.kind}>
          {current.page.rows.map((row) => (
            <li className="browser-row" key={row.id}>
              {render(row)}
            </li>
          ))}
        </ul>
      ) : (
        <p>{search ? "No matching records." : empty}</p>
      )}
    </FilesystemBrowser>
  );
}

const sessions = { kind: "organizationSessions" } as const;
type Session = HistoryRow<"organizationSessions">;
type SnapshotRow = HistoryRow<"organizationSnapshot">;

function Cost({ session }: { session: Session }) {
  if (session.cost === null) return null;
  const label = session.upperEstimate
    ? "Organization cost up to"
    : "Estimated organization cost";
  return (
    <span
      className="history-cost"
      title={label}
      aria-label={`${label} ${money(session.cost)}`}
    >
      {session.upperEstimate ? "≤ " : "~"}
      {money(session.cost)}
    </span>
  );
}

function pathsMatch(before: string[], after: string[]) {
  return (
    before.length === after.length &&
    before.every((part, index) => part === after[index])
  );
}

function RunDetails({
  session,
  repository,
  motion,
  onBack,
  reopen,
  refreshKey,
}: {
  session: Session;
  repository: HistoryRepository;
  motion: boolean;
  onBack(): void;
  reopen(intent: OrganizationIntent): void;
  refreshKey: string;
}) {
  const [side, setSide] = useState<"before" | "after">("before");
  const [search, setSearch] = useState("");
  const [snapshot, setSnapshot] = useState<{
    key: string;
    rows?: SnapshotRow[];
  }>();
  const [recovery, setRecovery] = useState<string>();
  const tree = useRef<HTMLDivElement>(null);
  const detail = useRef<HTMLElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const { id, name, workspaceId } = session;
  const key = refreshKey + "/" + id;
  useEffect(() => {
    back.current?.focus();
  }, []);
  useEffect(() => {
    let live = true;
    async function read() {
      const rows: SnapshotRow[] = [];
      let cursor: number | undefined;
      do {
        const page = await repository.read(
          { kind: "organizationSnapshot", runId: id },
          cursor,
        );
        if (!live) return;
        if (
          page.rows.length + rows.length > 10_128 ||
          (cursor !== undefined && page.next !== null && page.next >= cursor)
        )
          throw Error("Invalid history page");
        rows.push(...page.rows);
        cursor = page.next ?? undefined;
      } while (cursor !== undefined);
      setSnapshot({ key, rows });
    }
    void read().catch(() => {
      if (live) setSnapshot({ key });
    });
    return () => {
      live = false;
    };
  }, [id, key, repository]);
  const current = snapshot?.key === key ? snapshot : undefined;
  const counts = useMemo(() => {
    let moved = 0;
    let unchanged = 0;
    let created = 0;
    for (const item of current?.rows ?? []) {
      if (item.folder) {
        if (item.after?.length) created++;
      } else if (item.before?.length && item.after?.length) {
        if (pathsMatch(item.before, item.after)) unchanged++;
        else moved++;
      }
    }
    return {
      moved,
      unchanged,
      created,
      unknown: Math.max(0, session.files - moved - unchanged),
    };
  }, [current, session.files]);
  const applied = session.applyAt !== null;
  const canShowAfter =
    session.status === "noChanges" ||
    (applied &&
      (session.status === "completed" ||
        session.status === "partial" ||
        counts.moved > 0 ||
        counts.created > 0 ||
        (counts.unknown > 0 && Boolean(current?.rows))));
  const shownSide = canShowAfter ? side : "before";
  const projection = useMemo(() => {
    const root: ExplorerFolder = { id: "", name, folders: [], files: [] };
    const locations = new Map<string, ExplorerFolder>();
    const terms = search.trim().toLocaleLowerCase();
    let unknown = 0;
    let matches = 0;
    for (const item of current?.rows ?? []) {
      const path = item[shownSide];
      if (!path?.length) {
        if (!item.folder) unknown++;
        continue;
      }
      if (
        terms &&
        ![name, path.join("/")].some((text) =>
          text.toLocaleLowerCase().includes(terms),
        )
      )
        continue;
      matches++;
      if (item.folder) folderPath(root, locations, path);
      else {
        const filename = path[path.length - 1];
        const extension = filename.includes(".")
          ? filename.split(".").at(-1)
          : undefined;
        folderPath(root, locations, path.slice(0, -1)).files.push({
          name: filename,
          status:
            applied && session.status !== "completed"
              ? !item.after?.length
                ? "Needs attention"
                : item.before?.length && pathsMatch(item.before, item.after)
                  ? "Unchanged"
                  : undefined
              : undefined,
          file: {
            fileId: fileIdSchema.parse(String(item.id)),
            displayName: filename,
            extension,
          },
        });
      }
    }
    for (const folder of [root, ...locations.values()])
      folder.files.sort((a, b) => a.name.localeCompare(b.name));
    return { root, unknown, matches, searching: Boolean(terms) };
  }, [applied, current, name, search, session.status, shownSide]);

  useGSAP(
    () => {
      if (motion && detail.current)
        gsap.from(detail.current, {
          opacity: 0,
          x: 8,
          duration: 0.22,
          ease: "power2.out",
          clearProps: "opacity,transform",
        });
    },
    { dependencies: [motion], revertOnUpdate: true },
  );

  useGSAP(
    () => {
      if (motion && tree.current)
        gsap.from(tree.current, {
          opacity: 0,
          y: 5,
          duration: 0.23,
          ease: "power2.out",
          clearProps: "opacity,transform",
        });
    },
    { dependencies: [shownSide, current, motion], revertOnUpdate: true },
  );
  const recoveryRuns = [
    { run: session.needsReview ? session.applyRun : null, action: "Apply" },
    { run: session.recoveryRun, action: "Undo" },
  ].flatMap(({ run, action }) => (run ? [{ run, action }] : []));
  return (
    <section ref={detail} className="history-run" aria-label="Organization run">
      <header className="history-run-heading">
        <button
          ref={back}
          type="button"
          className="workflow-icon-button"
          aria-label="Back to history"
          title="Back to history"
          onClick={onBack}
        >
          <ArrowLeft aria-hidden="true" />
        </button>
        <div>
          <h2>{name}</h2>
          <div className="history-meta">
            <span>{when(session.at)}</span>
            <HistoryStatus status={session.status} />
            <Cost session={session} />
          </div>
        </div>
      </header>
      {["failed", "cancelled", "interrupted"].includes(session.status) && (
        <div
          className="workflow-notice history-outcome"
          data-severity={session.status === "failed" ? "error" : "warning"}
        >
          <div>
            <strong>
              {session.status === "failed"
                ? "Organization failed"
                : `Organization ${session.status}`}
            </strong>
            {session.status === "failed" && (
              <p>
                {(session.stopReason &&
                  proposalResponseMessages[session.stopReason]) ||
                  (session.applyRun
                    ? "Movroot could not finish moving files."
                    : "Movroot could not create an organization proposal.")}
              </p>
            )}
            {(!session.applyRun ||
              (applied &&
                current?.rows &&
                !counts.moved &&
                !counts.unknown)) && <p>No files were moved.</p>}
          </div>
        </div>
      )}
      {applied && session.status !== "completed" && current?.rows && (
        <p className="history-evidence-note" role="status">
          {counts.moved.toLocaleString()} organized ·{" "}
          {counts.unchanged.toLocaleString()} unchanged
          {counts.unknown > 0
            ? ` · ${counts.unknown.toLocaleString()} need attention`
            : ""}
        </p>
      )}
      {current?.rows?.some((row) => row.verification === "changed") && (
        <p className="history-evidence-note" role="status">
          Some recorded locations have changed since this run.
        </p>
      )}
      {canShowAfter && (
        <div
          className="segmented history-snapshot-tabs"
          role="group"
          aria-label="Recorded structure"
        >
          <button
            type="button"
            aria-pressed={shownSide === "before"}
            onClick={() => setSide("before")}
          >
            Before
          </button>
          <button
            type="button"
            aria-pressed={shownSide === "after"}
            onClick={() => setSide("after")}
          >
            After
          </button>
        </div>
      )}
      {!current ? (
        <p role="status">Loading recorded structure…</p>
      ) : !current.rows ? (
        <p role="alert">Could not load the recorded structure.</p>
      ) : (
        <>
          {(projection.unknown > 0 ||
            current.rows.filter((item) => !item.folder).length <
              session.files) && (
            <p className="history-evidence-note" role="status">
              Some file locations could not be verified from this run’s records.
            </p>
          )}
          <FilesystemBrowser
            title={shownSide === "before" ? "Before" : "After"}
            embedded
            query={search}
            onSearch={setSearch}
          >
            <div ref={tree}>
              {projection.matches ? (
                <FolderExplorer
                  key={shownSide}
                  label={
                    shownSide === "before"
                      ? "Recorded original folders"
                      : "Recorded resulting folders"
                  }
                  root={projection.root}
                  searching={projection.searching}
                />
              ) : (
                <p className="collection-empty">
                  {projection.searching
                    ? "No matching files or folders."
                    : "No recorded paths available."}
                </p>
              )}
            </div>
          </FilesystemBrowser>
        </>
      )}
      {recovery && (
        <Paged
          repository={repository}
          query={{ kind: "filesystemSteps", runId: recovery }}
          empty="No filesystem steps recorded."
          render={(step) => (
            <>
              <span>
                {step.from} → {step.to}
              </span>
              <HistoryStatus status={step.status} />
              {step.status === "needsReview" && (
                <button
                  type="button"
                  onClick={() =>
                    reopen({
                      workspaceId,
                      inspectRun: recovery,
                      closeStep: step.id,
                    })
                  }
                >
                  Leave as is
                </button>
              )}
            </>
          )}
        />
      )}
      <footer className="history-actions history-run-footer">
        {!!session.undoEligible && session.applyRun && (
          <button
            type="button"
            onClick={() =>
              reopen({
                workspaceId,
                plan: session.plan ?? undefined,
                undoRun: session.applyRun!,
              })
            }
          >
            Undo
          </button>
        )}
        {recoveryRuns.map(({ run, action }) => (
          <div className="history-actions" key={run}>
            <button
              type="button"
              onClick={() => reopen({ workspaceId, inspectRun: run })}
            >
              Check {action.toLowerCase()} state
            </button>
            <button
              type="button"
              aria-expanded={recovery === run}
              onClick={() => setRecovery(recovery === run ? undefined : run)}
            >
              Unresolved {action.toLowerCase()} changes
            </button>
          </div>
        ))}
        {!!session.canContinue && (
          <button
            type="button"
            onClick={() => reopen({ workspaceId, parent: id })}
          >
            Continue organization
          </button>
        )}
        {!session.applyRun && session.plan && (
          <button
            type="button"
            onClick={() => reopen({ workspaceId, plan: session.plan! })}
          >
            Open proposal
          </button>
        )}
      </footer>
    </section>
  );
}

export function HistoryScreen({
  repository,
  refreshKey,
  reopenOrganization,
  motionEnabled,
}: {
  repository: HistoryRepository;
  refreshKey: string;
  reopenOrganization(intent: OrganizationIntent): void;
  motionEnabled: boolean;
}) {
  const [selected, setSelected] = useState<Session>();
  const trigger = useRef<HTMLButtonElement | null>(null);
  const restoreFocus = useRef(false);
  useEffect(() => {
    if (!selected && restoreFocus.current) {
      restoreFocus.current = false;
      trigger.current?.focus();
    }
  }, [selected]);
  return (
    <HistoryRefresh.Provider value={refreshKey}>
      <section className="history" aria-label="History">
        <div className="history-overview" hidden={Boolean(selected)}>
          <h2>History</h2>
          <Paged
            repository={repository}
            query={sessions}
            empty="No organization activity yet."
            render={(row) => (
              <>
                <button
                  className="history-workspace-name"
                  type="button"
                  onClick={(event) => {
                    trigger.current = event.currentTarget;
                    setSelected(row);
                  }}
                >
                  <Folder aria-hidden="true" />
                  <span>{row.name}</span>
                </button>
                <span className="history-file-count">
                  {row.files.toLocaleString()} files
                </span>
                <HistoryStatus status={row.status} />
                <span>{when(row.at)}</span>
                <Cost session={row} />
              </>
            )}
          />
        </div>
        {selected && (
          <RunDetails
            key={selected.id}
            session={selected}
            repository={repository}
            refreshKey={refreshKey}
            motion={motionEnabled}
            reopen={reopenOrganization}
            onBack={() => {
              restoreFocus.current = true;
              setSelected(undefined);
            }}
          />
        )}
      </section>
    </HistoryRefresh.Provider>
  );
}
