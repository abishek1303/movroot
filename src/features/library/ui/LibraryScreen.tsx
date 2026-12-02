import {
  ChevronDown,
  FilePlus,
  FolderPlus,
  Plus,
  RefreshCw,
  X,
} from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { PageControls } from "../../../components/Pagination";
import { SearchField } from "../../../components/SearchField";
import { fileVisualKind } from "../../../components/motion/Artwork";
import type { DeviceScope } from "../../discovery/application/contracts";
import type { IngestionOutcome } from "../application/ingestion";
import { IngestionDialog, type IngestionView } from "./IngestionDialog";
import { AnalyzeExcerpt } from "../../file-analysis/ui/AnalyzeFileRow";
import { FileTypeIcon } from "../../file-analysis/ui/FilesystemBrowser";
import { FileDetailsContent } from "../../file-analysis/ui/FileDetailsContent";
import {
  libraryPageSizes,
  type FileDetails,
  type FileRow,
  type LibraryPort,
  type Page,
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
  automaticSync,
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
  automaticSync: boolean;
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
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  const [files, setFiles] = useState<Page<FileRow>>(empty);
  const [size, setSize] = useState<number>(libraryPageSizes[0]);
  const [rowScan, setRowScan] = useState<{ id: string; status: string }>();
  const [notice, setNotice] = useState("");
  const [progress, setProgress] = useState<IngestionView>();
  const [background, setBackground] = useState(false);
  const [busy, setBusy] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [reconnect, setReconnect] = useState<string>();
  const [inspected, setInspected] = useState<FileRow>();
  const [details, setDetails] = useState<FileDetails>();
  const operation = useRef<AbortController>(null);
  const automaticScan = useRef<Promise<void> | null>(null);
  const adding = useRef(false);
  const [canCancel, setCanCancel] = useState(false);
  const inspector = useRef<HTMLDialogElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);

  const table = useRef<HTMLDivElement>(null);
  const addMenu = useRef<HTMLDetailsElement>(null);

  useEffect(() => {
    if (!active) return;
    let current = true;
    const timer = window.setTimeout(async () => {
      try {
        const result = await port.files(query, page * size, size);
        if (!current) return;
        const lastPage = Math.max(0, Math.ceil(result.count / size) - 1);
        if (page > lastPage) setPage(lastPage);
        else setFiles(result);
      } catch {
        if (current) setNotice("Could not load the Library catalog.");
      }
    }, 150);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [active, port, query, page, size, revision]);

  useEffect(() => {
    if (table.current) table.current.scrollTop = 0;
  }, [query, page, size]);

  useEffect(() => {
    if (!active) {
      if (addMenu.current) addMenu.current.open = false;
      return;
    }
    function dismiss(event: PointerEvent) {
      if (
        addMenu.current?.open &&
        !event.composedPath().includes(addMenu.current)
      )
        addMenu.current.open = false;
    }
    document.addEventListener("pointerdown", dismiss);
    return () => document.removeEventListener("pointerdown", dismiss);
  }, [active]);

  async function rescan(automaticSignal?: AbortSignal) {
    if (adding.current || operation.current || automaticSignal?.aborted) return;
    const automatic = automaticSignal !== undefined;
    const release = beginOperation();
    if (!release) {
      if (!automatic)
        setNotice("Finish the current source operation and try again.");
      return false;
    }
    const controller = new AbortController();
    let finishAutomaticScan: (() => void) | undefined;
    if (automatic) {
      automaticScan.current = new Promise<void>((resolve) => {
        finishAutomaticScan = resolve;
      });
      setSyncing(true);
    }
    const pause = () => controller.abort();
    automaticSignal?.addEventListener("abort", pause, { once: true });
    operation.current = controller;
    setCanCancel(true);
    setBusy(true);
    if (!automatic) {
      setNotice("Rescanning…");
    }
    let problem = false;
    try {
      let offset = 0;
      for (;;) {
        const batch = await port.sources("", offset);
        for (const row of batch.rows) {
          if (controller.signal.aborted) break;
          if (["Reconnect to sync", "Sync disabled"].includes(row.status))
            continue;
          try {
            const scope = await port.reopen(row.id);
            if (controller.signal.aborted) break;
            const outcome = await ingest(
              scope,
              row.kind === "File",
              controller.signal,
              (counts) => {
                if (!automatic && !controller.signal.aborted)
                  setNotice(
                    `Rescanning ${row.label} · ${counts.completed} / ${counts.total}`,
                  );
              },
              false,
            );
            if (controller.signal.aborted || outcome.issue === "cancelled")
              break;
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
            if (controller.signal.aborted) break;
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
              ? "Some files could not be rescanned. Check their status in Library."
              : "Rescan complete.",
        );
    } catch {
      if (!automatic) setNotice("Could not rescan the Library.");
    } finally {
      automaticSignal?.removeEventListener("abort", pause);
      release();
      operation.current = null;
      setCanCancel(false);
      setBusy(false);
      if (automatic) {
        automaticScan.current = null;
        setSyncing(false);
        finishAutomaticScan?.();
      }
      onChange();
    }
    return true;
  }

  const queued = useRef(false);
  const poll = useEffectEvent(
    async (periodic: boolean, signal: AbortSignal) => {
      if (periodic) {
        void port.refreshWatch().catch(() => {});
        queued.current = true;
      }
      try {
        if (!periodic && (await port.changed())) queued.current = true;
        if (
          signal.aborted ||
          !queued.current ||
          operation.current ||
          adding.current ||
          progress?.phase === "consent" ||
          addMenu.current?.open
        )
          return;
        queued.current = false;
        if (!(await rescan(signal))) queued.current = true;
      } catch {
        // Periodic reconciliation also runs on hosts that cannot watch the source.
      }
    },
  );
  useEffect(() => {
    if (!automaticSync) return;
    const controller = new AbortController();
    const { signal } = controller;
    const startup = window.setTimeout(() => void poll(true, signal), 5000);
    const interval = window.setInterval(
      () => void poll(true, signal),
      5 * 60 * 1000,
    );
    const notifications = window.setInterval(
      () => void poll(false, signal),
      2500,
    );
    return () => {
      window.clearTimeout(startup);
      window.clearInterval(interval);
      window.clearInterval(notifications);
      controller.abort();
    };
  }, [automaticSync]);
  useEffect(() => {
    void port.refreshWatch().catch(() => {});
  }, [port, revision]);

  async function add(asFiles: boolean) {
    const sync = automaticScan.current;
    if (adding.current || (operation.current && !sync)) return;
    adding.current = true;
    setProgress(undefined);
    if (sync) {
      queued.current = true;
      operation.current?.abort();
      await sync;
    }
    const release = beginOperation();
    if (!release) {
      adding.current = false;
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
      setCanCancel(true);
      setProgress({ phase: "progress", name: scope.label, completed: 0 });
      const outcome = await ingest(
        scope,
        asFiles,
        controller.signal,
        (counts) => {
          if (!controller.signal.aborted)
            setProgress((current) =>
              current?.phase === "progress"
                ? { ...current, ...counts }
                : current,
            );
        },
        true,
      );
      if (controller.signal.aborted) return;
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
      if (!controller.signal.aborted)
        setNotice("Could not authorize or analyze this selection.");
    } finally {
      adding.current = false;
      release();
      operation.current = null;
      setCanCancel(false);
      setProgress(undefined);
      setBusy(false);
      onChange();
    }
  }

  function requestAdd(asFiles: boolean, workspace?: string) {
    if (addMenu.current) addMenu.current.open = false;
    setReconnect(workspace);
    setBackground(false);
    setProgress({ phase: "consent", files: asFiles });
  }

  async function rescanFile(file: FileRow) {
    if (operation.current) return;
    const release = beginOperation();
    if (!release) {
      setNotice("Finish the current source operation and try again.");
      return;
    }
    const controller = new AbortController();
    operation.current = controller;
    setBusy(true);
    setNotice("");
    setCanCancel(true);
    setRowScan({ id: file.id, status: "Rescanning…" });
    try {
      const scope = await port.reopenFile(file.id);
      const outcome = await ingest(
        scope,
        true,
        controller.signal,
        () => {},
        false,
      );
      if (controller.signal.aborted) return;
      if (outcome.issue || outcome.ready === 0)
        setRowScan({ id: file.id, status: "Rescan incomplete" });
      else setRowScan(undefined);
    } catch (error) {
      if (controller.signal.aborted) return;
      if (error === "sourceAccessRequired") {
        setRowScan(undefined);
        requestAdd(false, file.workspace);
      } else if (error === "excludedResource") {
        setRowScan(undefined);
      } else {
        setRowScan({ id: file.id, status: "Rescan failed" });
      }
    } finally {
      if (controller.signal.aborted) setRowScan(undefined);
      release();
      operation.current = null;
      setCanCancel(false);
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

  async function removeSource(source: FileRow["sources"][number]) {
    try {
      await port.remove(source.id);
      inspector.current?.close();
      setNotice(
        source.folder ? "Folder tracking stopped." : "File tracking removed.",
      );
      onChange();
    } catch {
      setNotice(
        "Could not stop tracking. Finish the current operation and try again.",
      );
      inspector.current?.close();
    }
  }

  function cancelOperation() {
    operation.current?.abort();
    setCanCancel(false);
    setProgress(undefined);
    setRowScan(undefined);
    setNotice("Cancelled.");
  }

  const count = files.count;
  const pages = Math.max(1, Math.ceil(count / size));
  const addDisabled = busy && !syncing;
  return (
    <section className="library-screen" aria-label="Library">
      <div className="library-controls">
        <SearchField
          label="Search files"
          placeholder="Search files…"
          value={query}
          onValueChange={(value) => {
            setQuery(value);
            setPage(0);
          }}
        />
        <details
          className="library-add"
          ref={addMenu}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || !addMenu.current?.open) return;
            addMenu.current.open = false;
            addMenu.current.querySelector("summary")?.focus();
          }}
        >
          <summary
            aria-disabled={addDisabled}
            onClick={(event) => {
              if (addDisabled) event.preventDefault();
            }}
          >
            <Plus size={16} aria-hidden="true" /> Add
            <ChevronDown size={14} aria-hidden="true" />
          </summary>
          <div className="library-add-options">
            <button
              type="button"
              disabled={addDisabled}
              onClick={() => requestAdd(true)}
            >
              <FilePlus size={16} aria-hidden="true" /> Add files
            </button>
            <button
              type="button"
              disabled={addDisabled}
              onClick={() => requestAdd(false)}
            >
              <FolderPlus size={16} aria-hidden="true" /> Add folder
            </button>
          </div>
        </details>
        <button type="button" disabled={busy} onClick={() => void rescan()}>
          <RefreshCw size={16} aria-hidden="true" /> Rescan all
        </button>
      </div>
      <div className="library-feedback" aria-live="polite">
        {(notice || syncing) && (
          <span>{syncing ? "Syncing Library…" : notice}</span>
        )}
        {canCancel && (!progress || background) && (
          <button
            className="workflow-icon-button"
            type="button"
            onClick={cancelOperation}
            aria-label="Cancel Library processing"
            title="Cancel Library processing"
          >
            <X aria-hidden="true" />
          </button>
        )}
        {progress?.phase === "progress" && background && (
          <button type="button" onClick={() => setBackground(false)}>
            Show progress
          </button>
        )}
      </div>
      <div className="library-table" ref={table}>
        <table>
          <colgroup>
            <col className="library-file-column" />
            <col />
            <col className="library-scan-column" />
            <col className="library-action-column" />
          </colgroup>
          <thead>
            <tr>
              <th scope="col">File / Location</th>
              <th scope="col">Analysis</th>
              <th scope="col">Last scan</th>
              <th scope="col">
                <span className="library-visually-hidden">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {files.rows.map((file) => {
              const location = file.parents.join(" / ");
              const status =
                (rowScan?.id === file.id
                  ? rowScan.status
                  : file.sourceStatus) ??
                (file.status === "Indexed" ? undefined : file.status);
              return (
                <tr key={file.id}>
                  <td>
                    <div className="library-file-identity">
                      <FileTypeIcon
                        tone={fileVisualKind(file.extension ?? "")}
                      />
                      <div>
                        <button
                          className="library-file-name"
                          type="button"
                          aria-haspopup="dialog"
                          title={file.name}
                          onClick={(event) =>
                            void inspect(file, event.currentTarget)
                          }
                        >
                          {file.name}
                        </button>
                        <span className="library-location" title={location}>
                          {location}
                        </span>
                      </div>
                    </div>
                  </td>
                  <td>
                    {file.summary ? (
                      <AnalyzeExcerpt
                        summary={file.summary}
                        onInspect={(button) => void inspect(file, button)}
                      />
                    ) : (
                      <span className="library-location">—</span>
                    )}
                  </td>
                  <td>
                    {file.lastScan === null ? (
                      "—"
                    ) : (
                      <time dateTime={new Date(file.lastScan).toISOString()}>
                        {displayDate(file.lastScan)}
                      </time>
                    )}
                    {status && (
                      <span className="library-scan-status">{status}</span>
                    )}
                  </td>
                  <td>
                    <button
                      className="workflow-icon-button"
                      type="button"
                      title={
                        file.sources.length
                          ? "Rescan file"
                          : "Reconnect to rescan"
                      }
                      aria-label={`Rescan ${file.name}`}
                      disabled={busy}
                      aria-busy={status === "Rescanning…"}
                      onClick={() => void rescanFile(file)}
                    >
                      <RefreshCw
                        className={
                          status === "Rescanning…"
                            ? "workflow-spinner"
                            : undefined
                        }
                        size={16}
                        aria-hidden="true"
                      />
                    </button>
                  </td>
                </tr>
              );
            })}
            {count === 0 && (
              <tr>
                <td colSpan={4}>
                  {query.trim()
                    ? "No matching files."
                    : "No analyzed files yet."}
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <PageControls
        label="Library pages"
        range={
          count
            ? `Showing ${(page * size + 1).toLocaleString()}–${Math.min(count, (page + 1) * size).toLocaleString()} of ${count.toLocaleString()} files`
            : "0 files"
        }
        pageSizeControl={
          <label className="library-page-size">
            Files per page
            <select
              value={size}
              onChange={(event) => {
                setSize(Number(event.target.value));
                setPage(0);
              }}
            >
              {libraryPageSizes.map((option) => (
                <option key={option} value={option}>
                  {option}
                </option>
              ))}
            </select>
          </label>
        }
        indicator={`${page + 1} / ${pages}`}
        onPrevious={page > 0 ? () => setPage(page - 1) : undefined}
        onNext={page + 1 < pages ? () => setPage(page + 1) : undefined}
      />
      {active && progress && !background && (
        <IngestionDialog
          view={progress}
          allowance={allowance}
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
            if (progress.phase === "progress") cancelOperation();
            else setProgress(undefined);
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
            <p>{inspected.parents.join(" / ")}</p>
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
            {inspected.sources.length > 0 && (
              <details className="library-tracking">
                <summary>Manage tracking</summary>
                <p>Tracking changes leave physical files in place.</p>
                {inspected.sources.map((source) => (
                  <button
                    key={source.id}
                    type="button"
                    disabled={busy}
                    onClick={() => void removeSource(source)}
                  >
                    {source.folder
                      ? `Stop tracking folder: ${source.label}`
                      : inspected.sources.some((candidate) => candidate.folder)
                        ? "Remove individual tracking"
                        : "Remove file from Library"}
                  </button>
                ))}
              </details>
            )}
          </>
        )}
      </dialog>
    </section>
  );
}
