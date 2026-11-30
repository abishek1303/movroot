import type { ExecutionAction } from "../../organization/application/execution";
import type { FileProgress } from "../application/run";
import type { OrganizationIntent } from "../../history/application/history";
import { useEffect, useMemo, useState } from "react";
import type { Discovery, FileId } from "../../discovery/application/contracts";
import type {
  Decision,
  OrganizationPort,
  OrganizationScope,
  Plan,
  PlanRow,
} from "../../organization/application/organization";
import { fileVisualKind } from "../../../components/motion/Artwork";
import {
  FilesystemBrowser,
  FileTypeIcon,
  rowPageSize,
} from "./FilesystemBrowser";

import { proposalResponseMessages } from "../../organization/application/organization";

type File = Discovery["files"][number];
type Leaf = { file: File; row?: PlanRow; name: string };
type Branch = { id: string; name: string; folders: Branch[]; files: Leaf[] };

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
  budgetExceeded: "The organization run reached its admission limit.",
  continuationChanged:
    "The workspace or analyzed evidence changed. Generate a fresh proposal.",
  cancelled: "Organization generation stopped.",
  revisionConflict: "The proposal changed. Reload it before editing.",
  persistenceUnavailable: "The local proposal store is unavailable.",
};

export function ReviewPreview({
  organization,
  intent,
  scope,
  files,
  progress,
  originalImages,
  folder,
  busy,
  onBack,
  onExecute,
  onPreview,
  preview,
  onPreviewError,
  onPreviewLoad,
  visible,
}: {
  organization: OrganizationPort;
  intent?: OrganizationIntent;
  scope: OrganizationScope;
  files: File[];
  progress: Partial<Record<FileId, FileProgress>>;
  originalImages: boolean;
  folder: string;
  busy: boolean;
  onBack: () => void;
  onExecute?: (action: ExecutionAction) => Promise<void>;
  onPreview: (id: FileId, name: string) => void;
  preview?: { url: string; fileId: FileId };
  onPreviewError: () => void;
  onPreviewLoad: () => void;
  visible: boolean;
}) {
  const [hasContinued, setHasContinued] = useState(false);
  const continuation = hasContinued ? undefined : intent?.parent;
  const [check, setCheck] = useState<{ revision: number; id: string }>();
  const [plan, setPlan] = useState<Plan | null>(null);
  const [excluded, setExcluded] = useState<Set<FileId>>(() => new Set());
  const [processing, setProcessing] = useState(false);
  const [generating, setGenerating] = useState(false);
  const [message, setMessage] = useState("");
  const [view, setView] = useState<"current" | "proposed">("current");
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  const [inspected, setInspected] = useState<FileId>();
  const [form, setForm] = useState<{ folder: string; stem: string }>();
  const [newFolder, setNewFolder] = useState("");
  const [existing, setExisting] = useState(false);
  const { scopeId, listingGeneration } = scope;

  useEffect(() => {
    if (!visible) return;
    let live = true;
    void organization.read({ scopeId, listingGeneration }, intent?.plan).then(
      (saved) => {
        if (live) setPlan(saved);
      },
      () => {
        if (live) setMessage("Could not open saved proposals.");
      },
    );
    return () => {
      live = false;
    };
  }, [visible, organization, scopeId, listingGeneration, intent?.plan]);

  function failure(error: unknown) {
    setMessage(
      messages[String(error)] ??
        "Movroot could not complete this organization action.",
    );
  }

  async function generate(extend = false, fresh = false) {
    setMessage("");
    setProcessing(true);
    setGenerating(true);
    setCheck(undefined);
    try {
      const id = await organization.generate(
        scope,
        originalImages,
        fresh ? undefined : continuation,
        extend ? plan?.id : undefined,
        extend || (!fresh && continuation) ? undefined : [...excluded],
      );
      setPlan(await organization.read(scope, id));
      if (continuation) setHasContinued(true);
      setView("proposed");
      setPage(0);
      setForm(undefined);
    } catch (error) {
      failure(error);
    } finally {
      setGenerating(false);
      setProcessing(false);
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
  const selected = inspected ? rows.get(inspected) : undefined;
  const file = files.find((item) => item.fileId === inspected);
  const analysis = inspected ? progress[inspected] : undefined;
  const insight =
    analysis?.state === "finished" && "result" in analysis.attempt
      ? analysis.attempt.result
      : undefined;
  const folderNames = new Map<string, string>();
  for (const node of plan?.folders ?? []) {
    const parent = node.parent ? folderNames.get(node.parent) : undefined;
    folderNames.set(node.id, parent ? `${parent} / ${node.name}` : node.name);
  }
  const root: Branch = { id: "", name: folder, folders: [], files: [] };
  const branches = new Map(
    plan?.folders.map((node) => [
      node.id,
      { id: node.id, name: node.name, folders: [], files: [] } satisfies Branch,
    ]) ?? [],
  );
  for (const node of plan?.folders ?? []) {
    const branch = branches.get(node.id);
    if (branch)
      ((node.parent && branches.get(node.parent)) || root).folders.push(branch);
  }
  const current = view === "current" || !plan;
  const terms = query.trim().toLocaleLowerCase();
  const leaves = files
    .map((file): Leaf => {
      const row = rows.get(file.fileId);
      const use =
        !current &&
        row &&
        !row.stale &&
        !row.applied &&
        row.decision !== "rejected" &&
        (!plan?.approved || row.decision === "accepted");
      const name =
        use && row.useStem && row.stem
          ? row.stem + (file.extension ? "." + file.extension : "")
          : file.displayName;
      return { file, row, name };
    })
    .filter((leaf) =>
      [leaf.name, leaf.file.displayName].some((text) =>
        text.toLocaleLowerCase().includes(terms),
      ),
    );
  if (current) root.folders = [];
  const locations = new Map<string, Branch>();
  if (!current) {
    for (const node of plan?.folders ?? []) {
      if (node.kind !== "existing" && !plan?.applyRun) continue;
      const parts = [node.name];
      let cursor = node.parent;
      while (cursor && parts.length < 3) {
        const ancestor = plan?.folders.find((folder) => folder.id === cursor);
        if (!ancestor) break;
        parts.unshift(ancestor.name);
        cursor = ancestor.parent;
      }
      const branch = branches.get(node.id);
      if (!cursor && branch) locations.set(parts.join("/"), branch);
    }
  }

  const currentFolder = (parts: string[]) => {
    let parent = root;
    parts.forEach((name, index) => {
      const id = parts.slice(0, index + 1).join("/");
      let branch = locations.get(id);
      if (!branch) {
        branch = { id: `current:${id}`, name, folders: [], files: [] };
        parent.folders.push(branch);
        locations.set(id, branch);
      }
      parent = branch;
    });
    return parent;
  };
  for (const leaf of leaves.slice(
    page * rowPageSize,
    (page + 1) * rowPageSize,
  )) {
    const row = leaf.row;
    const proposed =
      !current &&
      row &&
      !row.stale &&
      row.decision !== "rejected" &&
      !row.applied &&
      row.kind === "place" &&
      (!plan?.approved || row.decision === "accepted");
    const branch = proposed
      ? row.folder
        ? (branches.get(row.folder) ?? root)
        : root
      : currentFolder(leaf.file.parentPath ?? []);
    branch.files.push(leaf);
  }
  const active =
    plan?.rows.filter((row) => row.decision === "accepted").length ?? 0;
  const pending = plan?.rows.some(
    (row) => row.decision === "pending" && row.kind === "place",
  );
  const editable =
    selected &&
    !selected.stale &&
    selected.kind !== "held" &&
    selected.kind !== "inherited" &&
    plan &&
    !plan.approved;

  async function edit(decision: Decision) {
    if (!plan || !selected || !form) return;
    setMessage("");
    setProcessing(true);
    try {
      await organization.edit(scope, {
        plan: plan.id,
        revision: plan.revision,
        file: selected.file,
        folder: form.folder || null,
        stem: form.stem.trim() || null,
        decision,
      });
      setPlan(await organization.read(scope, plan.id));
    } catch (error) {
      failure(error);
    } finally {
      setProcessing(false);
    }
  }

  function inspect(id: FileId) {
    setInspected(id);
    const row = rows.get(id);
    setForm({
      folder: row?.folder ?? "",
      stem: row?.useStem ? (row.stem ?? "") : "",
    });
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

  async function acceptMoves() {
    if (!plan) return;
    setProcessing(true);
    setMessage("");
    try {
      await organization.acceptMoves(scope, plan.id, plan.revision);
      setPlan(await organization.read(scope, plan.id));
    } catch (error) {
      failure(error);
    } finally {
      setProcessing(false);
    }
  }

  async function approve(acknowledged: boolean) {
    if (!plan) return;
    setMessage("");
    setProcessing(true);
    try {
      if (check?.revision === plan.revision) {
        await organization.approve(
          scope,
          plan.id,
          plan.revision,
          acknowledged,
          check.id,
        );
      } else {
        const id = await organization.check(
          scope,
          plan.id,
          plan.revision,
          acknowledged,
        );
        setCheck({ revision: plan.revision, id });
        setMessage("Destinations checked.");
        return;
      }
      setPlan(await organization.read(scope, plan.id));
      setMessage("Organization plan approved.");
    } catch (error) {
      setCheck(undefined);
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

  function renderBranch(branch: Branch) {
    return (
      <li className="tree-folder" key={branch.id}>
        <details open>
          <summary>
            <span className="folder-icon" aria-hidden="true" />
            {branch.name}
          </summary>
          <ul>
            {branch.folders.map(renderBranch)}
            {branch.files.map(({ file, row, name }) => (
              <li className="tree-file" key={file.fileId}>
                <button
                  type="button"
                  aria-pressed={inspected === file.fileId}
                  onClick={() => inspect(file.fileId)}
                >
                  <FileTypeIcon tone={fileVisualKind(file.extension)} />
                  {name}
                </button>
                {row?.applied && <small>Applied</small>}
                {row?.stale && !row.applied && (
                  <small data-status="error">Stale</small>
                )}
                {row?.kind === "review" && <small>Needs review</small>}
                {row?.kind === "reasoningIncomplete" && (
                  <small>Incomplete</small>
                )}
                {row?.decision === "rejected" && <small>Unchanged</small>}
              </li>
            ))}
          </ul>
        </details>
      </li>
    );
  }

  return (
    <section aria-label="Review changes" className="review-preview">
      <div className="workflow-dock">
        <button
          type="button"
          aria-pressed={current}
          onClick={() => {
            setView("current");
            setPage(0);
          }}
        >
          Current
        </button>
        <button
          type="button"
          aria-pressed={!current}
          disabled={!plan}
          onClick={() => {
            setView("proposed");
            setPage(0);
          }}
        >
          Proposed
        </button>
        <button
          type="button"
          disabled={busy || processing}
          onClick={() => void generate()}
        >
          {continuation
            ? "Continue organization"
            : plan
              ? "Generate fresh proposal"
              : "Generate proposal"}
        </button>
        {plan?.approved && !intent?.parent && (
          <button
            type="button"
            disabled={busy || processing}
            onClick={() => void generate(true)}
          >
            Add to approved plan
          </button>
        )}
        {continuation && (
          <button
            type="button"
            disabled={busy || processing}
            onClick={() => void generate(false, true)}
          >
            Generate fresh proposal
          </button>
        )}
        {generating && (
          <button
            type="button"
            onClick={() => void organization.cancel(scope).catch(failure)}
          >
            Cancel
          </button>
        )}
      </div>
      {generating && (
        <p role="status">Checking analyses and generating a proposal…</p>
      )}
      {message && <p role="status">{message}</p>}
      {plan?.partial && (
        <p>
          Some files could not be assigned. They remain at their original
          location.
        </p>
      )}
      <div className="review-layout">
        <FilesystemBrowser
          title={current ? "Current structure" : "Proposed structure"}
          query={query}
          onSearch={(value) => {
            setQuery(value);
            setPage(0);
          }}
          footer={
            <>
              <span>{leaves.length} files</span>
              {leaves.length > rowPageSize && (
                <div>
                  <button
                    disabled={page === 0}
                    onClick={() => setPage(page - 1)}
                  >
                    Previous
                  </button>
                  <button
                    disabled={(page + 1) * rowPageSize >= leaves.length}
                    onClick={() => setPage(page + 1)}
                  >
                    Next
                  </button>
                </div>
              )}
            </>
          }
        >
          <ul className="file-tree">{renderBranch(root)}</ul>
        </FilesystemBrowser>
        {file && (
          <aside className="review-inspector" aria-label="File details">
            <dl>
              <dt>Original name</dt>
              <dd>{file.displayName}</dd>
              <dt>Original location</dt>
              <dd>{folder}</dd>
              {selected && (
                <>
                  <dt>Decision</dt>
                  <dd>{selected.decision}</dd>
                </>
              )}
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
            {current && !intent?.parent && !plan?.approved && (
              <label>
                <input
                  type="checkbox"
                  checked={excluded.has(file.fileId)}
                  disabled={processing}
                  onChange={(event) => {
                    const choice = event.target.checked;
                    setExcluded((previous) => {
                      const next = new Set(previous);
                      if (choice) next.add(file.fileId);
                      else next.delete(file.fileId);
                      return next;
                    });
                  }}
                />
                Exclude from next generation
              </label>
            )}
            {editable && form && (
              <form
                onSubmit={(event) => {
                  event.preventDefault();
                  void edit("accepted");
                }}
              >
                <label>
                  Filename stem
                  <input
                    value={form.stem}
                    placeholder="Keep original filename"
                    onChange={(event) =>
                      setForm({ ...form, stem: event.target.value })
                    }
                  />
                </label>
                {selected.stem && (
                  <button
                    type="button"
                    onClick={() =>
                      setForm({ ...form, stem: selected.stem ?? "" })
                    }
                  >
                    Use suggested name
                  </button>
                )}
                <label>
                  Destination
                  <select
                    value={form.folder}
                    onChange={(event) =>
                      setForm({ ...form, folder: event.target.value })
                    }
                  >
                    <option value="">{folder} (workspace root)</option>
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
                  Accept and save
                </button>
                <button
                  type="button"
                  disabled={processing}
                  onClick={() => void edit("rejected")}
                >
                  Leave unchanged
                </button>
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
          </aside>
        )}
      </div>
      <div className="workflow-dock">
        <strong>{active} accepted</strong>
        <span>{plan?.approved ? "Approved plan" : "Read-only proposal"}</span>
        {plan &&
          !plan.approved &&
          plan.rows.some(
            (r) =>
              r.kind === "place" &&
              r.decision === "pending" &&
              r.folder &&
              !r.stale,
          ) && (
            <button
              type="button"
              disabled={busy || processing}
              onClick={() => void acceptMoves()}
            >
              Accept suggested folders
            </button>
          )}
        {plan && !plan.approved && (
          <button
            type="button"
            disabled={busy || processing}
            onClick={() => void approve(Boolean(pending || plan.partial))}
          >
            {check?.revision !== plan.revision
              ? "Check destinations"
              : pending || plan.partial
                ? "Approve accepted changes only"
                : "Approve plan"}
          </button>
        )}
        {plan?.approved &&
          onExecute &&
          !intent?.undoRun &&
          !plan.applyRun &&
          plan.approvedActionCount !== 0 && (
            <button
              type="button"
              disabled={busy || processing}
              onClick={() =>
                void onExecute({
                  kind: "apply",
                  planId: plan.id,
                  editRevision: plan.revision,
                })
              }
            >
              Apply approved changes
            </button>
          )}
        {plan?.applyRun &&
          (!intent?.undoRun || intent.undoRun === plan.applyRun) &&
          onExecute && (
            <button
              type="button"
              disabled={busy || processing}
              onClick={() => {
                const run = intent?.undoRun ?? plan?.applyRun;
                if (run) void onExecute({ kind: "undo", applyRunId: run });
              }}
            >
              Undo changes
            </button>
          )}
        <button onClick={onBack}>Back to Analyze</button>
      </div>
    </section>
  );
}
