import { FilePlus, FolderPlus, RefreshCw, Search, X } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Pagination } from "../../../components/Pagination";
import type { DeviceScope } from "../../discovery/application/contracts";
import type { IngestionOutcome } from "../../search/application/ingestion";
import {
  IngestionDialog,
  type IngestionView,
} from "../../search/ui/IngestionDialog";
import { FileDetailsContent } from "../../file-analysis/ui/FileDetailsContent";
import {
  libraryPageSize,
  type FileDetails,
  type FileRow,
  type LibraryPort,
  type Page,
  type SourceRow,
} from "../application/library";

const empty = { rows: [], count: 0 };
const displayDate = (stamp: number | null) =>
  stamp === null
    ? "—"
    : new Date(stamp).toLocaleString(undefined, {
        dateStyle: "short",
        timeStyle: "short",
      });

export function LibraryScreen({
  active,
  beginOperation,
  port,
  revision,
  onChange,
  pick,
  ingest,
  allowance,
  motion,
}: {
  active: boolean;
  beginOperation(): (() => void) | undefined;
  port: LibraryPort;
  revision: number;
  onChange(): void;
  pick(files: boolean, workspace?: string): Promise<DeviceScope | undefined>;
  ingest(
    scope: DeviceScope,
    files: boolean,
    signal: AbortSignal,
    progress: (counts: { completed: number; total: number }) => void,
    register: boolean,
  ): Promise<IngestionOutcome>;
  allowance: number;
  motion: boolean;
}) {
  const [view, setView] = useState<"files" | "sources">("files");
  const [query, setQuery] = useState("");
  const [workspace, setWorkspace] = useState<string>();
  const [page, setPage] = useState(0);
  const [files, setFiles] = useState<Page<FileRow>>(empty);
  const [filterSources, setFilterSources] = useState<SourceRow[]>([]);
  const [sources, setSources] = useState<Page<SourceRow>>(empty);
  const [notice, setNotice] = useState("");
  const [progress, setProgress] = useState<IngestionView>();
  const [background, setBackground] = useState(false);
  const [busy, setBusy] = useState(false);
  const [reconnect, setReconnect] = useState<string>();
  const [inspected, setInspected] = useState<FileRow>();
  const [details, setDetails] = useState<FileDetails>();
  const operation = useRef<AbortController>(null);
  const inspector = useRef<HTMLDialogElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!active) return;
    let current = true;
    const timer = window.setTimeout(async () => {
      try {
        const offset = page * libraryPageSize;
        if (view === "files") {
          const result = await port.files(query, offset, workspace);
          if (current) setFiles(result);
        } else {
          const result = await port.sources(query, offset);
          if (current) setSources(result);
        }
      } catch {
        if (current) setNotice("Could not load the Library catalog.");
      }
    }, 150);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [active, port, view, query, workspace, page, revision]);

  useEffect(() => {
    if (!active || view !== "files") return;
    let current = true;
    void port
      .sources("", 0)
      .then((result) => {
        if (current) setFilterSources(result.rows);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [active, view, revision, port]);

  async function rescan(source?: SourceRow, automatic = false) {
    if (operation.current) return;
    const release = beginOperation();
    if (!release) {
      if (!automatic)
        setNotice("Finish the current source operation and try again.");
      return false;
    }
    const controller = new AbortController();
    operation.current = controller;
    setBusy(true);
    if (!automatic) {
      setNotice("Rescanning…");
    }
    let problem = false;
    try {
      let offset = 0;
      for (;;) {
        const batch = source
          ? { rows: [source], count: 1 }
          : await port.sources("", offset);
        for (const row of batch.rows) {
          if (controller.signal.aborted) break;
          if (["Reconnect to sync", "Sync disabled"].includes(row.status))
            continue;
          try {
            const scope = await port.reopen(row.id);
            const outcome = await ingest(
              scope,
              row.kind === "File",
              controller.signal,
              (counts) => {
                if (!automatic)
                  setNotice(
                    `Rescanning ${row.label} · ${counts.completed} / ${counts.total}`,
                  );
              },
              false,
            );
            if (outcome.issue === "cancelled") break;
            if (outcome.issue && outcome.issue !== "empty") problem = true;
            await port.recordSync(
              row.id,
              outcome.issue === "partial"
                ? "partial"
                : outcome.issue === "unavailable"
                  ? "unavailable"
                  : !outcome.issue || outcome.issue === "empty"
                    ? "synced"
                    : "needsAttention",
            );
          } catch (error) {
            problem = true;
            if (error !== "busy" && error !== "scopeInactive") {
              await port.recordSync(row.id, "unavailable").catch(() => {});
            }
          }
        }
        offset += batch.rows.length;
        if (
          controller.signal.aborted ||
          batch.rows.length === 0 ||
          offset >= batch.count
        )
          break;
      }
      if (!automatic)
        setNotice(
          controller.signal.aborted
            ? "Rescan cancelled."
            : problem
              ? "Some sources could not finish. Check access or review individual sources."
              : "Rescan complete.",
        );
    } catch {
      if (!automatic) setNotice("Could not rescan the Library.");
    } finally {
      release();
      operation.current = null;
      setBusy(false);
      onChange();
    }
    return true;
  }

  const queued = useRef(false);
  const poll = useEffectEvent(async (periodic: boolean) => {
    if (periodic) {
      void port.refreshWatch().catch(() => {});
      queued.current = true;
    }
    try {
      if (!periodic && (await port.changed())) queued.current = true;
      if (!queued.current || operation.current) return;
      queued.current = false;
      if (!(await rescan(undefined, true))) queued.current = true;
    } catch {
      // Periodic reconciliation also runs on hosts that cannot watch the source.
    }
  });
  useEffect(() => {
    const startup = window.setTimeout(() => void poll(true), 5000);
    const interval = window.setInterval(() => void poll(true), 5 * 60 * 1000);
    const notifications = window.setInterval(() => void poll(false), 2500);
    return () => {
      window.clearTimeout(startup);
      window.clearInterval(interval);
      window.clearInterval(notifications);
      operation.current?.abort();
    };
  }, []);
  useEffect(() => {
    void port.refreshWatch().catch(() => {});
  }, [port, revision]);

  async function add(asFiles: boolean) {
    if (operation.current) return;
    const release = beginOperation();
    if (!release) {
      setProgress(undefined);
      setNotice("Finish the current source operation and try again.");
      return;
    }
    const controller = new AbortController();
    operation.current = controller;
    setProgress(undefined);
    setBackground(false);
    setBusy(true);
    setNotice("");
    try {
      const scope = await pick(asFiles, reconnect);
      if (!scope || controller.signal.aborted) return;
      setProgress({ phase: "progress", name: scope.label, completed: 0 });
      const outcome = await ingest(
        scope,
        asFiles,
        controller.signal,
        (counts) =>
          setProgress((current) =>
            current?.phase === "progress" ? { ...current, ...counts } : current,
          ),
        true,
      );
      setNotice(
        outcome.issue === "cancelled"
          ? "Analysis cancelled."
          : outcome.issue === "credentials"
            ? "Configure an Ember API key in Settings to finish analysis."
            : outcome.issue && outcome.issue !== "empty"
              ? "Some files could not be analyzed. Review their status before retrying."
              : `${outcome.ready} files ready.`,
      );
    } catch {
      setNotice("Could not authorize or analyze this selection.");
    } finally {
      release();
      operation.current = null;
      setProgress(undefined);
      setBusy(false);
      onChange();
    }
  }

  async function inspect(file: FileRow, button: HTMLButtonElement) {
    trigger.current = button;
    setInspected(file);
    setDetails(undefined);
    inspector.current?.showModal();
    if (!file.result) return;
    try {
      const result = await port.details(file);
      if (inspector.current?.open && trigger.current === button)
        setDetails(result);
    } catch {
      setNotice("This analysis changed. Refresh the Library and try again.");
    }
  }

  const count = view === "files" ? files.count : sources.count;
  return (
    <section className="library-screen" aria-labelledby="library-title">
      <div className="library-heading">
        <h2 id="library-title">Library</h2>
        <div className="folder-toolbar">
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => {
              setReconnect(undefined);
              setProgress({ phase: "consent", files: true });
            }}
          >
            <FilePlus aria-hidden="true" /> Add files
          </button>
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => {
              setReconnect(undefined);
              setProgress({ phase: "consent", files: false });
            }}
          >
            <FolderPlus aria-hidden="true" /> Add folder
          </button>
          <button type="button" disabled={busy} onClick={() => void rescan()}>
            <RefreshCw aria-hidden="true" /> Rescan all
          </button>
        </div>
      </div>
      <div className="library-controls">
        <div className="segmented" aria-label="Library view">
          {(["Files", "Sources"] as const).map((label) => (
            <button
              type="button"
              key={label}
              aria-pressed={view === label.toLowerCase()}
              onClick={() => {
                setView(label === "Files" ? "files" : "sources");
                setQuery("");
                setPage(0);
              }}
            >
              {label}
            </button>
          ))}
        </div>
      </div>
      <div className="library-controls">
        <label className="library-search">
          <Search aria-hidden="true" />
          <input
            type="search"
            maxLength={240}
            aria-label={`Search ${view}`}
            placeholder={`Search ${view}…`}
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setPage(0);
            }}
          />
        </label>
        {view === "files" && (
          <select
            aria-label="Library source"
            value={workspace ?? ""}
            onChange={(event) => {
              setWorkspace(event.target.value || undefined);
              setPage(0);
            }}
          >
            <option value="">All sources</option>
            {workspace &&
              !filterSources.some((source) => source.id === workspace) && (
                <option value={workspace}>Selected source</option>
              )}
            {filterSources.map((source) => (
              <option value={source.id} key={source.id}>
                {source.label}
              </option>
            ))}
          </select>
        )}
      </div>
      {notice && <p role="status">{notice}</p>}
      {busy && !progress && (
        <button type="button" onClick={() => operation.current?.abort()}>
          Cancel sync
        </button>
      )}
      <div className="library-table">
        {view === "files" ? (
          <table>
            <thead>
              <tr>
                <th>Name</th>
                <th>Source</th>
                <th>Status</th>
                <th>Updated</th>
              </tr>
            </thead>
            <tbody>
              {files.rows.map((file) => (
                <tr key={file.id}>
                  <td>
                    <button
                      type="button"
                      onClick={(event) =>
                        void inspect(file, event.currentTarget)
                      }
                    >
                      {file.name}
                    </button>
                  </td>
                  <td>
                    <button
                      type="button"
                      onClick={() => {
                        setWorkspace(file.workspace);
                        setPage(0);
                      }}
                    >
                      {file.source}
                    </button>
                  </td>
                  <td>{file.status}</td>
                  <td>{displayDate(file.updated)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <table>
            <thead>
              <tr>
                <th>Source</th>
                <th>Type</th>
                <th>Status</th>
                <th>Last sync</th>
                <th>Actions</th>
              </tr>
            </thead>
            <tbody>
              {sources.rows.map((source) => (
                <tr key={source.id}>
                  <td>
                    <button
                      type="button"
                      onClick={() => {
                        setWorkspace(source.id);
                        setView("files");
                        setQuery("");
                        setPage(0);
                      }}
                    >
                      {source.label}
                    </button>
                  </td>
                  <td>{source.kind}</td>
                  <td>{source.status}</td>
                  <td>{displayDate(source.updated)}</td>
                  <td>
                    <div className="folder-toolbar">
                      {["Reconnect to sync", "Sync disabled"].includes(
                        source.status,
                      ) ? (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => {
                            setReconnect(source.workspace);
                            setProgress({ phase: "consent", files: false });
                          }}
                        >
                          {source.status === "Sync disabled"
                            ? "Enable sync"
                            : "Reconnect"}
                        </button>
                      ) : (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void rescan(source)}
                        >
                          Rescan
                        </button>
                      )}
                      {source.status !== "Reconnect to sync" && (
                        <button
                          type="button"
                          disabled={busy}
                          onClick={async () => {
                            try {
                              await port.remove(source.id);
                              setWorkspace(undefined);
                              setPage(0);
                              onChange();
                            } catch {
                              setNotice(
                                "Could not remove the source. Finish the current operation and try again.",
                              );
                            }
                          }}
                        >
                          Remove from Library
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {count === 0 && (
          <p>
            {query
              ? "No matching results."
              : view === "files"
                ? "No files in the Library yet."
                : "No sources in the Library yet."}
          </p>
        )}
        <Pagination
          count={count}
          size={libraryPageSize}
          page={page}
          onPage={setPage}
        />
      </div>
      {active && progress && !background && (
        <IngestionDialog
          view={progress}
          allowance={allowance}
          hasQuestion={false}
          motion={motion}
          onProceed={() =>
            void add(progress.phase === "consent" && progress.files)
          }
          onBackground={
            progress.phase === "progress"
              ? () => setBackground(true)
              : undefined
          }
          onCancel={() => {
            if (progress.phase === "progress") {
              operation.current?.abort();
              setProgress({ ...progress, cancelling: true });
            } else setProgress(undefined);
          }}
        />
      )}
      <dialog
        className="workflow-dialog file-details-dialog"
        ref={inspector}
        aria-labelledby="library-file-title"
        onClose={() => {
          setInspected(undefined);
          trigger.current?.focus();
        }}
      >
        <div className="file-details-heading">
          <h2 id="library-file-title">{inspected?.name}</h2>
          <button
            type="button"
            className="workflow-icon-button"
            aria-label="Close file details"
            onClick={() => inspector.current?.close()}
          >
            <X aria-hidden="true" />
          </button>
        </div>
        {inspected && (
          <>
            <p>
              {details?.parents.length
                ? `${inspected.source} / ${details.parents.join(" / ")}`
                : inspected.source}
            </p>
            {details ? (
              <FileDetailsContent {...details} />
            ) : (
              <p>{inspected.status}</p>
            )}
            {details && (
              <div className="folder-toolbar">
                {(["open", "reveal"] as const).map((action) => (
                  <button
                    key={action}
                    type="button"
                    onClick={async () => {
                      try {
                        await port.fileAction(inspected, action);
                      } catch {
                        setNotice(
                          "The file could not be verified. Reconnect or rescan its source.",
                        );
                        inspector.current?.close();
                      }
                    }}
                  >
                    {action === "open" ? "Open" : "Show in folder"}
                  </button>
                ))}
              </div>
            )}
          </>
        )}
      </dialog>
    </section>
  );
}
