import { ProposalLoading } from "./ProposalLoading";
import { Check, FolderInput, Pencil, RefreshCw } from "lucide-react";
import { gsap, useGSAP } from "../../../components/motion/engine";
import { useRef } from "react";
import { createPortal } from "react-dom";
import { Pagination } from "../../../components/Pagination";
import type { ExecutionStatus } from "../../organization/application/execution";
import type { ExecutionAction } from "../../organization/application/execution";
import type { FileProgress } from "../application/run";
import type { OrganizationIntent } from "../../history/application/history";
import { useEffect, useEffectEvent, useMemo, useState } from "react";
import type { Discovery, FileId } from "../../discovery/application/contracts";
import type {
  Decision,
  OrganizationPort,
  OrganizationScope,
  Plan,
} from "../../organization/application/organization";
import {
  FolderExplorer,
  folderPath,
  type ExplorerFolder,
} from "./FolderExplorer";
import { FilesystemBrowser, rowPageSize } from "./FilesystemBrowser";

import { proposalResponseMessages } from "../../organization/application/organization";

type File = Discovery["files"][number];

const messages: Record<string, string> = {
  ...proposalResponseMessages,
  analysisUnavailable:
    "No compatible analysis is eligible. Refresh or analyze current files. Sensitive results are excluded.",
  credentialMissing: "Add a Meta API key in Settings.",
  resourceChanged:
    "Some source files changed. Refresh the listing and analyze them again.",
  caseOnlyRename:
    "Choose a name that differs by more than letter case or Unicode spelling.",
  destinationConflict:
    "A proposed destination is already occupied. Edit or reject the affected placement.",
  destinationUnverified: "Movroot could not verify a destination.",
  invalidName: "Enter a filename that is valid on both platforms.",
  stale: "The proposal is stale. Generate a fresh proposal.",
  consentRequired:
    "Saved stage inputs no longer match. Generate a fresh proposal.",
  validationChanged:
    "The checked destinations changed. Check the plan again before approving.",
  budgetExceeded:
    "The proposal reached its budget. Go back to Analyze and review the available results before trying again.",
  retryDisclosureRequired:
    "Some requests may already have been sent. Continuing can incur another charge.",
  continuationChanged:
    "The workspace or analyzed evidence changed. Generate a fresh proposal.",
  cancelled: "Organization generation stopped.",
  revisionConflict: "The proposal changed. Reload it before editing.",
  persistenceUnavailable: "The local proposal store is unavailable.",
};

export function ReviewPreview({
  organization,
  request,
  onOrganizationBusy,
  intent,
  scope,
  files,
  progress,
  originalImages,
  folder,
  busy: externalBusy,
  onExecute,
  onDone,
  footerHost,
  motionEnabled,
  onRescanPlan,
  onHistoryChange,
  failedApply,
  onPreview,
  preview,
  onPreviewError,
  onPreviewLoad,
  visible,
}: {
  organization: OrganizationPort;
  request?: { selected: FileId[] };
  onOrganizationBusy: (busy: boolean) => void;
  intent?: OrganizationIntent;
  scope: OrganizationScope;
  files: File[];
  progress: Partial<Record<FileId, FileProgress>>;
  originalImages: boolean;
  folder: string;
  busy: boolean;
  onRescanPlan?: (
    plan: string,
    revision: number,
  ) => Promise<Plan | null | undefined>;
  failedApply?: {
    action: Extract<ExecutionAction, { kind: "apply" }>;
    issues: ExecutionStatus["issues"];
  };
  onHistoryChange: () => void;
  motionEnabled: boolean;
  footerHost: HTMLElement | null;
  onDone: () => void;
  onExecute?: (action: ExecutionAction) => Promise<void>;
  onPreview: (id: FileId, name: string) => void;
  preview?: { url: string; fileId: FileId };
  onPreviewError: () => void;
  onPreviewLoad: () => void;
  visible: boolean;
}) {
  const [hasContinued, setHasContinued] = useState(false);
  const continuation = hasContinued ? undefined : intent?.parent;
  const [plan, setPlan] = useState<Plan | null>(null);
  const [processing, setProcessing] = useState(false);
  const busy =
    externalBusy || (intent?.plan !== undefined && plan?.current === false);
  const [generating, setGenerating] = useState(false);
  const [message, setMessage] = useState("");
  const [noNewChanges, setNoNewChanges] = useState(false);
  const [retryPossible, allowRetry] = useState(false);
  const [query, setQuery] = useState("");
  const [issueQuery, setIssueQuery] = useState("");
  const [issuePage, setIssuePage] = useState(0);
  const [inspected, setInspected] = useState<FileId>();
  const [form, setForm] = useState<{ folder: string; name: string }>();
  const [newFolder, setNewFolder] = useState("");
  const [existing, setExisting] = useState(false);
  const { scopeId, listingGeneration } = scope;

  const inspector = useRef<HTMLDialogElement>(null);
  const [editMessage, setEditMessage] = useState("");
  const previewRoot = useRef<HTMLElement>(null);
  const planId = plan?.id;
  useGSAP(
    () => {
      if (!visible || !motionEnabled || !planId) return;
      gsap.from(".folder-explorer", {
        opacity: 0,
        y: 5,
        duration: 0.25,
        ease: "power2.out",
        clearProps: "transform,opacity",
      });
    },
    {
      scope: previewRoot,
      dependencies: [visible, motionEnabled, planId],
      revertOnUpdate: true,
    },
  );

  function isNoChange(saved: Plan) {
    return (
      !saved.partial &&
      saved.rows.some(
        (row) =>
          !row.stale && (row.kind === "keep" || row.kind === "inherited"),
      ) &&
      saved.rows.every((row) =>
        ["keep", "held", "inherited"].includes(row.kind),
      )
    );
  }

  const consumed = useRef<typeof request>(undefined);
  const initial = useEffectEvent((saved: Plan | null) => {
    if (request && consumed.current !== request && !intent) {
      consumed.current = request;
      if (!saved) void generate();
      else if (saved.applyRun || isNoChange(saved))
        void generate(false, false, saved.id);
    }
  });

  useEffect(() => {
    if (!visible) return;
    let live = true;
    void organization.read({ scopeId, listingGeneration }, intent?.plan).then(
      (saved) => {
        if (!live) return;
        setPlan((current) =>
          current &&
          saved &&
          current.id === saved.id &&
          current.revision > saved.revision
            ? current
            : saved,
        );
        initial(saved);
      },
      () => {
        if (live) setMessage("Could not open saved proposals.");
      },
    );
    return () => {
      live = false;
    };
  }, [
    visible,
    organization,
    scopeId,
    listingGeneration,
    intent?.plan,
    request,
  ]);

  function failure(error: unknown) {
    setMessage(
      messages[error instanceof Error ? error.message : String(error)] ??
        "Movroot could not complete this organization action.",
    );
  }

  async function generate(retryPossible = false, fresh = false, base?: string) {
    const parent = fresh ? undefined : continuation;
    if (!parent && !request?.selected.length) return;
    onOrganizationBusy(true);
    setNoNewChanges(false);
    setMessage("");
    setProcessing(true);
    setGenerating(true);
    try {
      const id = await organization.generate(
        scope,
        originalImages,
        parent,
        base,
        parent ? undefined : request?.selected,
        retryPossible,
      );
      setPlan(await organization.read(scope, id));
      if (base && id === base) setNoNewChanges(true);
      if (parent) setHasContinued(true);
      setForm(undefined);
    } catch (error) {
      allowRetry(String(error) === "retryDisclosureRequired");
      failure(error);
    } finally {
      setGenerating(false);
      setProcessing(false);
      onOrganizationBusy(false);
      onHistoryChange();
    }
  }

  const rows = useMemo(
    () =>
      new Map(
        plan?.rows.flatMap((row) =>
          row.listingFile ? [[row.listingFile, row] as const] : [],
        ) ?? [],
      ),
    [plan],
  );
  const issues = useMemo(() => {
    if (!plan) return [];
    const members = new Map(plan.rows.map((row) => [row.file, row]));
    const reported =
      failedApply?.action.planId === plan.id &&
      failedApply.action.editRevision === plan.revision
        ? failedApply.issues
        : [];
    const combined = new Map(reported.map((issue) => [issue.file, issue]));
    if (noNewChanges) return [];
    const visibleFiles = new Set<string>(files.map(({ fileId }) => fileId));
    for (const row of plan.rows)
      if (
        row.included &&
        !plan.applyRun &&
        (row.stale ||
          !row.listingFile ||
          !visibleFiles.has(row.listingFile) ||
          !row.sourceName ||
          !row.effectiveName) &&
        !combined.has(row.file)
      )
        combined.set(row.file, {
          file: row.file,
          reason: row.listingFile ? "sourceChanged" : "sourceMissing",
        });
    return [...combined.values()].flatMap((issue) => {
      const row = members.get(issue.file);
      return row ? [{ ...issue, row }] : [];
    });
  }, [plan, failedApply, files, noNewChanges]);
  const matchingIssues = issues.filter(({ row, reason }) =>
    `${row.name} ${reason}`
      .toLocaleLowerCase()
      .includes(issueQuery.trim().toLocaleLowerCase()),
  );
  const issueOffset =
    Math.min(
      issuePage,
      Math.max(0, Math.ceil(matchingIssues.length / rowPageSize) - 1),
    ) * rowPageSize;

  async function repair(rescan: boolean) {
    if (!plan || busy || processing) return;
    setProcessing(true);
    setMessage("");
    try {
      if (rescan) {
        const refreshed = await onRescanPlan?.(plan.id, plan.revision);
        if (refreshed) setPlan(refreshed);
      } else {
        await organization.repair(scope, plan.id, plan.revision, [
          ...new Set(issues.map(({ file }) => file)),
        ]);
        setPlan(await organization.read(scope, plan.id));
      }
    } catch (error) {
      failure(error);
    } finally {
      setProcessing(false);
    }
  }

  const selected = inspected ? rows.get(inspected) : undefined;
  const file = files.find((item) => item.fileId === inspected);
  const analysis = inspected ? progress[inspected] : undefined;
  const insight =
    analysis?.state === "finished" && "result" in analysis.attempt
      ? analysis.attempt.result
      : undefined;
  const blockedFiles = new Set(
    issues
      .filter(
        ({ row }) =>
          row.stale ||
          !row.sourceName ||
          !row.effectiveName ||
          !row.listingFile,
      )
      .map(({ file }) => file),
  );
  const pending = plan?.rows.some(
    (row) => row.included && row.decision === "pending",
  );
  const folderNames = new Map<string, string>();
  const root: ExplorerFolder = { id: "", name: folder, folders: [], files: [] };
  const branches = new Map(
    plan?.folders.map((node) => [
      node.id,
      {
        id: node.id,
        name: node.name,
        folders: [],
        files: [],
      } satisfies ExplorerFolder,
    ]) ?? [],
  );
  for (const node of plan?.folders ?? []) {
    const branch = branches.get(node.id);
    if (branch)
      ((node.parent && branches.get(node.parent)) || root).folders.push(branch);
  }
  const locations = new Map<string, ExplorerFolder>();
  const existingIds = new Set(
    plan?.folders.filter(({ kind }) => kind === "existing").map(({ id }) => id),
  );
  function indexFolders(branch: ExplorerFolder, parent: string) {
    for (const child of branch.folders) {
      const path = parent ? parent + "/" + child.name : child.name;
      folderNames.set(child.id, path);
      if (plan?.applyRun || existingIds.has(child.id))
        locations.set(path, child);
      indexFolders(child, path);
    }
  }
  indexFolders(root, "");
  const terms = query.trim().toLocaleLowerCase();
  let moves = 0;
  let renames = 0;
  let unchanged = 0;
  let invalidDestination = false;
  for (const file of plan ? files : []) {
    const row = rows.get(file.fileId);
    const proposed =
      row?.included &&
      !noNewChanges &&
      !plan?.applyRun &&
      !blockedFiles.has(row.file);
    const original = row?.sourceName ?? file.displayName;
    const parents = row?.sourceParents ?? file.parentPath ?? [];
    const name = proposed ? (row.effectiveName ?? original) : original;
    const target = proposed
      ? row.folder
        ? branches.get(row.folder)
        : root
      : undefined;
    if (proposed && !target) invalidDestination = true;
    const destination = target
      ? (folderNames.get(target.id) ?? "")
      : parents.join("/");
    const moved = Boolean(target && destination !== parents.join("/"));
    const renamed = name !== original;
    if (moved) moves++;
    if (renamed) renames++;
    if (!moved && !renamed) unchanged++;
    if (
      terms &&
      ![name, original, destination, folder].some((text) =>
        text.toLocaleLowerCase().includes(terms),
      )
    )
      continue;
    const branch = target ?? folderPath(root, locations, parents);
    const status = row?.applied
      ? "Applied"
      : row?.stale
        ? "Unavailable"
        : moved && renamed
          ? "Move + rename"
          : moved
            ? "Move"
            : renamed
              ? "Rename"
              : row?.kind === "held" ||
                  row?.kind === "review" ||
                  row?.kind === "reasoningIncomplete"
                ? "Left unchanged"
                : row?.decision === "rejected"
                  ? "Excluded"
                  : undefined;
    branch.files.push({ file, name, status });
  }
  function prune(branch: ExplorerFolder) {
    branch.folders = branch.folders.filter(prune);
    return Boolean(branch.files.length || branch.folders.length);
  }
  const hasMatches = prune(root);
  const sortFiles = (branch: ExplorerFolder) => {
    branch.files.sort((a, b) => a.name.localeCompare(b.name));
    branch.folders.forEach(sortFiles);
  };
  sortFiles(root);
  const editable =
    selected &&
    !selected.stale &&
    selected.sourceName &&
    !noNewChanges &&
    !busy &&
    plan &&
    !plan.approved &&
    !plan.applyRun &&
    (selected.included ||
      (selected.kind === "place" && selected.decision === "rejected"));

  async function edit(decision: Decision) {
    if (!plan || !selected?.sourceName || !form || processing || busy) return;
    setEditMessage("");
    const original = selected.sourceName;
    const name = form.name === original ? original : form.name.trim();
    const suffix = selected.sourceExtension
      ? "." + selected.sourceExtension
      : "";
    if (
      decision === "accepted" &&
      name !== original &&
      (!name.endsWith(suffix) || name.length <= suffix.length)
    ) {
      setEditMessage(
        suffix
          ? `Enter a file name ending in ${suffix}.`
          : "Enter a file name.",
      );
      return;
    }
    setMessage("");
    setProcessing(true);
    try {
      if (decision === "rejected") {
        await organization.repair(scope, plan.id, plan.revision, [
          selected.file,
        ]);
      } else {
        await organization.edit(scope, {
          plan: plan.id,
          revision: plan.revision,
          file: selected.file,
          folder: form.folder || null,
          stem:
            name === original
              ? null
              : name.slice(0, name.length - suffix.length),
          decision,
        });
      }
      setPlan(await organization.read(scope, plan.id));
      inspector.current?.close();
    } catch (error) {
      setEditMessage(
        messages[String(error instanceof Error ? error.message : error)] ??
          "Movroot could not save this change.",
      );
    } finally {
      setProcessing(false);
    }
  }

  function inspect(id: FileId) {
    setInspected(id);
    setEditMessage("");
    setNewFolder("");
    setExisting(false);
    const row = rows.get(id);
    setForm({
      folder: row?.folder ?? "",
      name: row?.effectiveName ?? row?.sourceName ?? "",
    });
    inspector.current?.showModal();
  }

  async function addFolder() {
    if (!plan || !form || !newFolder.trim()) return;
    setMessage("");
    setProcessing(true);
    try {
      await organization.addFolder(scope, {
        plan: plan.id,
        revision: plan.revision,
        parent: form.folder || null,
        name: newFolder.trim(),
        existing,
      });
      setPlan(await organization.read(scope, plan.id));
      setNewFolder("");
    } catch (error) {
      failure(error);
    } finally {
      setProcessing(false);
    }
  }

  const hasChanges = moves > 0 || renames > 0;
  const noChangesNeeded =
    noNewChanges ||
    (plan &&
      !hasChanges &&
      !issues.length &&
      !invalidDestination &&
      !plan.partial &&
      !plan.applyRun &&
      (isNoChange(plan) ||
        (plan.rows.some((row) => row.included) &&
          plan.rows.every(
            (row) =>
              row.included || ["keep", "held", "inherited"].includes(row.kind),
          ))));
  const nothingSelected =
    plan &&
    !hasChanges &&
    !issues.length &&
    !invalidDestination &&
    !plan.applyRun &&
    plan.rows.some((row) => row.decision === "rejected");

  async function complete() {
    if (
      !plan ||
      !onExecute ||
      busy ||
      processing ||
      !hasChanges ||
      issues.length ||
      invalidDestination
    )
      return;
    setProcessing(true);
    setMessage("");
    try {
      let revision = plan.revision;
      if (pending) {
        await organization.acceptMoves(scope, plan.id, revision);
        revision++;
        const saved = await organization.read(scope, plan.id);
        if (!saved || saved.revision !== revision)
          throw new Error("revisionConflict");
        setPlan(saved);
        const accepted = saved.rows.filter((row) => row.included);
        const displayed = plan.rows.filter((row) => row.included);
        if (
          accepted.length !== displayed.length ||
          accepted.some((row, index) => {
            const previous = displayed[index];
            return (
              row.file !== previous.file ||
              row.stale ||
              row.listingFile !== previous.listingFile ||
              row.folder !== previous.folder ||
              row.effectiveName !== previous.effectiveName
            );
          })
        )
          throw new Error("revisionConflict");
      }
      await onExecute({
        kind: "apply",
        planId: plan.id,
        editRevision: revision,
      });
    } catch (error) {
      failure(error);
    } finally {
      setProcessing(false);
    }
  }

  async function selectCurrentFolder() {
    if (!plan || !file || !form || !organization.bindCurrentFolder) return;
    setProcessing(true);
    try {
      const { folderId } = await organization.bindCurrentFolder(
        scope,
        plan.id,
        plan.revision,
        file.fileId,
      );
      setPlan(await organization.read(scope, plan.id));
      setForm({ ...form, folder: folderId });
    } catch (error) {
      failure(error);
    } finally {
      setProcessing(false);
    }
  }

  return (
    <section
      aria-label="Review changes"
      className="review-preview"
      ref={previewRoot}
    >
      {generating && <ProposalLoading motion={motionEnabled && visible} />}
      {message && (
        <div
          className={plan ? "workflow-notice" : "proposal-error"}
          data-severity="error"
          role="alert"
        >
          <p>{message}</p>
          {!plan && (
            <button
              type="button"
              className="workflow-icon-button"
              aria-label="Retry proposal"
              title="Retry proposal"
              disabled={busy || processing}
              onClick={() => void generate()}
            >
              <RefreshCw aria-hidden="true" />
            </button>
          )}
        </div>
      )}
      {continuation && !generating && (
        <button
          type="button"
          disabled={processing || externalBusy}
          onClick={() => void generate(retryPossible)}
        >
          {retryPossible
            ? "Continue with possible additional charges"
            : "Continue"}
        </button>
      )}
      {noChangesNeeded && <p role="status">No changes needed</p>}
      {nothingSelected && !noChangesNeeded && (
        <p role="status">No changes selected</p>
      )}
      {plan &&
        !plan.applyRun &&
        !hasChanges &&
        !noChangesNeeded &&
        !nothingSelected &&
        !issues.length &&
        !invalidDestination &&
        !generating && (
          <p role="status">No changes could be proposed for these files.</p>
        )}
      {invalidDestination && (
        <p className="workflow-notice" data-severity="error" role="alert">
          A proposed destination is unavailable. Choose another destination or
          exclude the change.
        </p>
      )}
      {plan && !plan.applyRun && (
        <div className="proposal-summary" aria-label="Proposed changes">
          <div>
            <FolderInput aria-hidden="true" />
            <strong>{moves.toLocaleString()}</strong>Files to move
          </div>
          <div>
            <Pencil aria-hidden="true" />
            <strong>{renames.toLocaleString()}</strong>Files to rename
          </div>
          <div>
            <Check aria-hidden="true" />
            <strong>{unchanged.toLocaleString()}</strong>Unchanged
          </div>
        </div>
      )}
      {plan?.partial && (
        <p className="workflow-notice" data-severity="warning" role="status">
          Some files could not be assigned and will stay in their original
          locations.
        </p>
      )}
      {plan && (
        <div className="review-layout">
          <FilesystemBrowser
            title="Proposed organization"
            query={query}
            onSearch={setQuery}
            controls={
              request?.selected.length && !intent?.plan && !generating ? (
                <button
                  type="button"
                  className="workflow-icon-button"
                  aria-label="Regenerate proposal"
                  title="Regenerate proposal"
                  disabled={busy || processing}
                  onClick={() => void generate(false, true)}
                >
                  <RefreshCw aria-hidden="true" />
                </button>
              ) : undefined
            }
            embedded
          >
            {hasMatches ? (
              <FolderExplorer
                root={root}
                searching={Boolean(terms)}
                inspected={inspected}
                onInspect={inspect}
              />
            ) : (
              <p className="collection-empty">No matching files</p>
            )}
          </FilesystemBrowser>
        </div>
      )}
      <dialog
        ref={inspector}
        className="workflow-dialog review-inspector"
        aria-labelledby="proposal-file-title"
        onClose={() => setInspected(undefined)}
      >
        <h2 id="proposal-file-title">File details</h2>
        {file && (
          <>
            {editMessage && <p role="alert">{editMessage}</p>}
            <dl>
              <dt>Original name</dt>
              <dd>{selected?.sourceName ?? file.displayName}</dd>
              <dt>Original location</dt>
              <dd>{[folder, ...(file.parentPath ?? [])].join(" / ")}</dd>
            </dl>
            {selected?.folder &&
              plan?.folders.find((node) => node.id === selected.folder)
                ?.why && (
                <p>
                  {
                    plan.folders.find((node) => node.id === selected.folder)
                      ?.why
                  }
                </p>
              )}
            {editable && form && (
              <form
                onSubmit={(event) => {
                  event.preventDefault();
                  void edit("accepted");
                }}
              >
                <label>
                  File name
                  <input
                    value={form.name}
                    onChange={(event) =>
                      setForm({ ...form, name: event.target.value })
                    }
                  />
                </label>
                <label>
                  Destination
                  <select
                    value={form.folder}
                    onChange={(event) =>
                      setForm({ ...form, folder: event.target.value })
                    }
                  >
                    <option value="">{folder}</option>
                    {plan.folders.map((node) => (
                      <option key={node.id} value={node.id}>
                        {folderNames.get(node.id) ?? node.name}
                      </option>
                    ))}
                  </select>
                </label>
                {!!file.parentPath?.length &&
                  organization.bindCurrentFolder && (
                    <button
                      type="button"
                      disabled={processing}
                      onClick={() => void selectCurrentFolder()}
                    >
                      Use current folder
                    </button>
                  )}
                <button type="submit" disabled={processing}>
                  Save changes
                </button>
                {selected.included && (
                  <button
                    type="button"
                    disabled={processing}
                    onClick={() => void edit("rejected")}
                  >
                    Exclude change
                  </button>
                )}
              </form>
            )}
            {editable && form && (
              <details>
                <summary>Add destination</summary>
                <form
                  onSubmit={(event) => {
                    event.preventDefault();
                    void addFolder();
                  }}
                >
                  <label>
                    Folder name
                    <input
                      value={newFolder}
                      onChange={(event) => setNewFolder(event.target.value)}
                    />
                  </label>
                  <label>
                    <input
                      type="checkbox"
                      checked={existing}
                      onChange={(event) => setExisting(event.target.checked)}
                    />
                    Use an existing folder
                  </label>
                  <button
                    type="submit"
                    disabled={processing || !newFolder.trim()}
                  >
                    Add under selected destination
                  </button>
                </form>
              </details>
            )}
            {insight && (
              <details>
                <summary>Analysis</summary>
                <p>{insight.summary}</p>
                {insight.likelyPurpose && <p>{insight.likelyPurpose}</p>}
                {insight.uncertainty.map((note, index) => (
                  <p key={index}>{note}</p>
                ))}
              </details>
            )}
            {/^(png|jpe?g)$/i.test(file.extension ?? "") && (
              <button
                type="button"
                disabled={busy}
                onClick={() => onPreview(file.fileId, file.displayName)}
              >
                Preview image
              </button>
            )}
            {preview?.fileId === file.fileId && (
              <img
                src={preview.url}
                alt={`Thumbnail of ${file.displayName}`}
                onError={onPreviewError}
                onLoad={onPreviewLoad}
              />
            )}
          </>
        )}
        <button type="button" onClick={() => inspector.current?.close()}>
          Close
        </button>
      </dialog>
      {!!issues.length && (
        <details
          className="validation-issues workflow-notice"
          data-severity="error"
          open
        >
          <summary>
            {issues.length.toLocaleString()} changes need attention
          </summary>
          <FilesystemBrowser
            title="Affected files"
            query={issueQuery}
            onSearch={(query) => {
              setIssueQuery(query);
              setIssuePage(0);
            }}
            footer={
              <Pagination
                count={matchingIssues.length}
                size={rowPageSize}
                page={issueOffset / rowPageSize}
                onPage={setIssuePage}
              />
            }
          >
            <ul>
              {matchingIssues
                .slice(issueOffset, issueOffset + rowPageSize)
                .map(({ file, reason, row }) => (
                  <li key={file}>
                    {row.name}
                    {row.folder &&
                      ` → ${folderNames.get(row.folder) ?? ""}`} ·{" "}
                    {{
                      caseOnlyRename:
                        "Name differs only by letter case or Unicode spelling",
                      invalidName: "File name or destination path is invalid",
                      destinationUnverified:
                        "Destination could not be verified",
                      sourceMissing: "Missing or moved",
                      sourceChanged: "Changed since analysis",
                      destinationConflict:
                        "Destination occupied or conflicting",
                      targetOccupied: "Destination occupied",
                    }[reason] ?? "Placement could not be validated"}
                    {row.listingFile && !reason.startsWith("source") && (
                      <button
                        onClick={() => inspect(row.listingFile as FileId)}
                      >
                        Edit change
                      </button>
                    )}
                  </li>
                ))}
            </ul>
          </FilesystemBrowser>
          <button
            disabled={busy || processing || plan?.approved}
            onClick={() => void repair(false)}
          >
            Exclude affected changes
          </button>
          <button
            disabled={busy || processing || plan?.approved}
            onClick={() => void repair(true)}
          >
            Rescan folder
          </button>
        </details>
      )}
      {visible &&
        footerHost &&
        createPortal(
          <div className="proposal-actions">
            {generating && (
              <button
                type="button"
                onClick={() => void organization.cancel(scope).catch(failure)}
              >
                Cancel
              </button>
            )}
            {!generating &&
              !intent?.undoRun &&
              (!plan?.applyRun || noNewChanges) &&
              (noChangesNeeded || nothingSelected ? (
                <button
                  className="primary"
                  type="button"
                  disabled={busy || processing}
                  onClick={onDone}
                >
                  Done
                </button>
              ) : plan &&
                (hasChanges || issues.length > 0 || invalidDestination) ? (
                <button
                  className="primary"
                  type="button"
                  disabled={
                    !onExecute ||
                    busy ||
                    processing ||
                    !hasChanges ||
                    Boolean(issues.length) ||
                    invalidDestination
                  }
                  onClick={() => void complete()}
                >
                  Accept changes
                </button>
              ) : null)}
          </div>,
          footerHost,
        )}
    </section>
  );
}
