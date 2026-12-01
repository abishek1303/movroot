import { ArrowLeft, Folder, Pencil, RefreshCw } from "lucide-react";
import type { ImageMode } from "../../file-analysis/application/contracts";
import type { useExecution } from "../../organization/ui/useExecution";
import type { ExecutionAction } from "../../organization/application/execution";
import { fileSize } from "../../file-analysis/ui/FilesystemBrowser";
import { ExecutionStatus } from "../../organization/ui/ExecutionStatus";
import type { OrganizationIntent } from "../../history/application/history";
import type { OrganizationPort } from "../../organization/application/organization";
import { gsap, useGSAP } from "../../../components/motion/engine";
import type { FileAnalysis } from "../../file-analysis/application/run";
import { FileAnalysisPanel } from "../../file-analysis/ui/FileAnalysisPanel";
import {
  useEffect,
  useEffectEvent,
  useImperativeHandle,
  useRef,
  useState,
  type Ref,
} from "react";
import type { DeviceScope, Discovery, FileId } from "../application/contracts";
import type { DeviceAdapter } from "../application/device";

export function DiscoveryScreen({
  device,
  analysis,
  configuredImageMode,
  budget,
  onBudgetChange,
  onRegisterSource,
  restoreWorkspace,
  workflowSelection,
  organization,
  motionEnabled,
  onConfigure,
  onBackToHistory,
  onHistoryChange,
  pickerRef,
  filesystem,
}: {
  device: DeviceAdapter;
  analysis: FileAnalysis;
  configuredImageMode: ImageMode;
  budget: number;
  onBudgetChange?: (budget: number) => void;
  workflowSelection?: (
    scope: DeviceScope["scopeId"],
    generation: string,
    selected?: FileId[],
  ) => Promise<FileId[] | null>;
  restoreWorkspace?: () => Promise<
    | {
        workspace: string;
        analysis: string | null;
        plan: string | null;
        proposal: string | null;
        resumeAnalysis: boolean;
        scope?: DeviceScope;
      }
    | undefined
  >;
  onRegisterSource?: (scope: DeviceScope["scopeId"]) => Promise<void>;
  organization: OrganizationPort;
  motionEnabled: boolean;
  onConfigure: () => void;
  onBackToHistory: () => void;
  onHistoryChange: () => void;
  filesystem?: ReturnType<typeof useExecution>;
  pickerRef?: Ref<{
    open(parentRunId?: string, organization?: OrganizationIntent): void;
    openSearch(
      workspace?: string,
    ): Promise<"selected" | "cancelled" | "unavailable">;
    ingestSearch(
      files: boolean,
      run: (scope: DeviceScope) => Promise<void>,
    ): Promise<"selected" | "cancelled" | "unavailable">;
  }>;
}) {
  const [footerHost, setFooterHost] = useState<HTMLElement | null>(null);
  const [scope, setScope] = useState<DeviceScope>();
  const [outcome, setOutcome] = useState(false);
  const [review, setReview] = useState(false);
  const [analysisBusy, setAnalysisBusy] = useState(false);
  const [selecting, setSelecting] = useState(false);
  const [status, setStatus] = useState("");
  const [reset, setReset] = useState(false);
  const [resetController, setResetController] = useState(
    () => new AbortController(),
  );
  const resetButton = useRef<HTMLButtonElement>(null);
  const chooseButton = useRef<HTMLButtonElement>(null);
  const restoreChooseFocus = useRef(false);
  const organize = useRef<HTMLElement>(null);
  const revision = useRef(0);
  const [pendingHistory, setPendingHistory] = useState<OrganizationIntent>();
  const [listingVersion, setListingVersion] = useState(0);
  const [organizationIntent, setOrganizationIntent] =
    useState<OrganizationIntent>();
  const [resumeAnalysis, setResumeAnalysis] = useState(false);
  const [parentRunId, setParentRunId] = useState<string>();
  const [initialSelection, setInitialSelection] = useState<FileId[]>();
  const selectionWrite = useRef(Promise.resolve());
  const [listing, setListing] = useState<Discovery>();
  const [discoveredCount, setDiscoveredCount] = useState<number>();

  const [scanning, setScanning] = useState(false);
  const scan = useRef<AbortController | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [preview, setPreview] = useState<{
    url: string;
    name: string;
    fileId: FileId;
  }>();
  const previewUrl = useRef<string | undefined>(undefined);

  function discardPreview() {
    if (previewUrl.current) URL.revokeObjectURL(previewUrl.current);
    previewUrl.current = undefined;
    setPreview(undefined);
  }

  useEffect(
    () => () => {
      revision.current += 1;
      scan.current?.abort();
      if (previewUrl.current) URL.revokeObjectURL(previewUrl.current);
    },
    [],
  );

  async function requestPreview(fileId: FileId, name: string) {
    if (!scope || scan.current) return;
    const request = ++revision.current;
    const controller = new AbortController();
    scan.current = controller;
    setPreviewing(true);
    discardPreview();
    setStatus("Generating preview…");
    const result = await device.readFile(
      scope.scopeId,
      fileId,
      8 * 1024 * 1024,
      controller.signal,
    );
    scan.current = null;
    setPreviewing(false);
    if (request !== revision.current) return;
    if (controller.signal.aborted) {
      setStatus("Preview cancelled.");
    } else if (!result.ok) {
      setStatus(
        result.error === "resourceChanged" || result.error === "unknownFile"
          ? "The file changed. Refresh discovery and try again."
          : `Preview unavailable (${result.error}).`,
      );
    } else {
      const url = URL.createObjectURL(
        new Blob([new Uint8Array(result.value)], { type: "image/png" }),
      );
      previewUrl.current = url;
      setPreview({ url, name, fileId });
      setStatus("Loading generated preview…");
    }
  }

  async function discover(target = scope, preserveReview = false) {
    if (!target || scan.current || analysisBusy) return;
    const request = ++revision.current;
    const controller = new AbortController();
    scan.current = controller;
    discardPreview();
    setScanning(true);
    setStatus("Discovering files…");
    const result = await device.discover(target.scopeId, controller.signal);
    scan.current = null;
    setScanning(false);
    if (request !== revision.current) return;
    if (
      controller.signal.aborted ||
      (result.ok && result.value.status === "cancelled")
    ) {
      if (result.ok && result.value.status !== "cancelled") {
        setListing(undefined);
        setReview(false);
      }
      setStatus(
        "Discovery cancelled. Any displayed files are from the previous scan.",
      );
    } else if (!result.ok) {
      setStatus(
        "Discovery failed. Any displayed files are from the previous scan.",
      );
    } else {
      if (!preserveReview) {
        const saved =
          result.value.generation && workflowSelection
            ? await workflowSelection(
                target.scopeId,
                result.value.generation,
              ).catch(() => null)
            : null;
        if (request !== revision.current) return;
        setInitialSelection(saved ?? undefined);
        setReview(false);
      }
      setListing(result.value);
      if (!preserveReview) {
        setListingVersion((value) => value + 1);
        setDiscoveredCount(result.value.files.length);
      }
      setStatus(
        result.value.persistence === "unavailable"
          ? "Local persistence is unavailable."
          : result.value.status === "complete"
            ? ""
            : result.value.status === "partial"
              ? "Some items could not be listed."
              : "Only part of this folder could be scanned.",
      );
      if (result.value.workspaceId) onHistoryChange();
      return result.value;
    }
  }

  const restoreOnStartup = useEffectEvent(async (cancelled: () => boolean) => {
    if (!restoreWorkspace) return;
    try {
      const saved = await restoreWorkspace();
      if (!saved || cancelled()) return;
      const intent =
        saved.plan || saved.proposal
          ? {
              workspaceId: saved.workspace,
              plan: saved.plan ?? undefined,
              parent: saved.proposal ?? undefined,
            }
          : undefined;
      setResumeAnalysis(saved.resumeAnalysis && !intent);
      if (!saved.scope) {
        setPendingHistory(intent ?? { workspaceId: saved.workspace });
        setParentRunId(saved.analysis ?? undefined);
        setStatus("Reconnect the last workspace to resume.");
        return;
      }
      setScope(saved.scope);
      const opened = await discover(saved.scope);
      if (cancelled() || opened?.workspaceId !== saved.workspace) return;
      setParentRunId(saved.analysis ?? undefined);
      if (intent) {
        setOrganizationIntent(intent);
        setReview(true);
      } else if (saved.analysis) {
        setDiscoveredCount(undefined);
        setStatus(
          "Analysis restored. Review saved results or resume the remaining files.",
        );
      }
    } catch {
      // Initial page load may race native session readiness. The regular picker stays available.
    }
  });
  useEffect(() => {
    let cancelled = false;
    const timer = window.setTimeout(
      () => void restoreOnStartup(() => cancelled),
      400,
    );
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, []);

  useImperativeHandle(pickerRef, () => ({
    open(parentRunId, intent) {
      void selectFolder(parentRunId, intent);
    },
    async openSearch(workspace) {
      return (
        (await selectFolder(undefined, undefined, workspace)) ?? "unavailable"
      );
    },
    async ingestSearch(files, run) {
      return (
        (await selectFolder(undefined, undefined, undefined, { files, run })) ??
        "unavailable"
      );
    },
  }));

  async function execute(action: ExecutionAction) {
    if (!scope || !listing?.generation || !filesystem || filesystem.busy)
      return;
    const selectionRevision = revision.current;
    discardPreview();
    const changed = await filesystem.start(
      { scopeId: scope.scopeId, listingGeneration: listing.generation },
      action,
    );
    if (changed && selectionRevision === revision.current) {
      onHistoryChange();
      setOutcome(changed.phase === "completed");
      if (changed.phase === "noChanges") setStatus("No changes needed.");
      if (changed.phase === "partial") {
        setStatus(
          `${changed.counts.completed} applied · ${changed.counts.pending} pending · ${changed.counts.needsReview} need review`,
        );
      }
    }
  }

  async function rescanPlan(plan: string, editRevision: number) {
    if (!scope || !organization || filesystem?.busy) return;
    const next = await discover(scope, true);
    if (!next?.generation) throw new Error("scopeInactive");
    await organization.repair(
      { scopeId: scope.scopeId, listingGeneration: next.generation },
      plan,
      editRevision,
      [],
    );
    return organization.read(
      { scopeId: scope.scopeId, listingGeneration: next.generation },
      plan,
    );
  }

  async function reconcile() {
    const runId = organizationIntent?.inspectRun;
    if (!runId || !scope || !listing?.generation || !filesystem) return;
    const action =
      organizationIntent?.closeStep === undefined
        ? { kind: "inspect" as const }
        : {
            kind: "closeUnresolved" as const,
            stepId: organizationIntent.closeStep,
          };
    if (
      await filesystem.reconcile(
        { scopeId: scope.scopeId, listingGeneration: listing.generation },
        runId,
        action,
      )
    ) {
      setOrganizationIntent(undefined);
      await discover(scope);
    }
  }

  async function selectFolder(
    parentRunId?: string,
    intent?: OrganizationIntent,
    searchWorkspace?: string,
    ingestion?: { files: boolean; run: (scope: DeviceScope) => Promise<void> },
  ): Promise<"selected" | "cancelled" | "unavailable" | undefined> {
    if (
      selecting ||
      scan.current ||
      analysisBusy ||
      reset ||
      filesystem?.busy
    ) {
      setStatus(
        "Finish or cancel the current operation before choosing another folder.",
      );
      return;
    }
    if (
      intent?.undoRun &&
      intent.workspaceId &&
      scope &&
      listing?.workspaceId === intent.workspaceId &&
      filesystem
    ) {
      const current = outcome ? await discover(scope, true) : listing;
      if (!current?.generation) return;
      const reversed = await filesystem.start(
        { scopeId: scope.scopeId, listingGeneration: current.generation },
        {
          kind: "undo",
          applyRunId: intent.undoRun,
        },
      );
      setOutcome(reversed?.phase === "completed");
      if (reversed) onHistoryChange();
      return;
    }
    const request = ++revision.current;
    setSelecting(true);
    setStatus("");
    const result = await device.selectScope(
      searchWorkspace,
      ingestion?.files,
      Boolean(ingestion),
    );
    setSelecting(false);
    if (request !== revision.current) return;
    if (!result.ok) {
      setStatus("Could not authorize the selected folder.");
      return "unavailable";
    } else if (result.value.status === "selected") {
      if (ingestion) {
        setAnalysisBusy(true);
        try {
          await ingestion.run(result.value.scope);
        } finally {
          setAnalysisBusy(false);
          onHistoryChange();
        }
        return "selected";
      }
      setOutcome(false);
      discardPreview();
      setListing(undefined);
      setReview(false);
      setScope(result.value.scope);
      setParentRunId(parentRunId);
      if (!parentRunId) setResumeAnalysis(false);
      setOrganizationIntent(undefined);
      setPendingHistory(intent?.workspaceId ? intent : undefined);
      const opened = await discover(result.value.scope);
      if (!opened) return "selected";
      if (intent?.workspaceId && opened.workspaceId !== intent.workspaceId) {
        setStatus(
          opened.workspaceId
            ? "Choose the original workspace used for this History run."
            : "Could not verify this workspace. Refresh or choose the original workspace again.",
        );
        return;
      }
      setPendingHistory(undefined);
      if (intent?.undoRun && filesystem && opened.generation) {
        const reversed = await filesystem.start(
          {
            scopeId: result.value.scope.scopeId,
            listingGeneration: opened.generation,
          },
          { kind: "undo", applyRunId: intent.undoRun },
        );
        setOutcome(reversed?.phase === "completed");
        if (reversed) onHistoryChange();
        return;
      }
      const reviewIntent =
        intent?.plan ||
        intent?.parent ||
        intent?.inspectRun ||
        intent?.closeStep
          ? intent
          : undefined;
      setOrganizationIntent(reviewIntent);
      if (reviewIntent) setReview(true);
      return "selected";
    } else {
      setStatus("Folder selection cancelled.");
      return "cancelled";
    }
  }

  function beginReset() {
    resetController.abort();
    if (scan.current) {
      scan.current.abort();
    }
    setReset(true);
    setStatus("Starting over…");
  }

  useEffect(() => {
    if (!reset || !scope || scanning || previewing || analysisBusy) return;
    let current = true;
    void device.clearScope(scope.scopeId).then((result) => {
      if (!current) return;
      setResetController(new AbortController());
      setReset(false);
      if (result.ok || result.error === "scopeInactive") {
        revision.current++;
        if (previewUrl.current) URL.revokeObjectURL(previewUrl.current);
        previewUrl.current = undefined;
        setPreview(undefined);
        setListing(undefined);
        setOutcome(false);
        setScope(undefined);
        setDiscoveredCount(undefined);
        setReview(false);
        setStatus("");
        restoreChooseFocus.current = true;
      } else {
        setStatus("Could not clear the folder. Try again.");
        resetButton.current?.focus();
      }
    });
    return () => {
      current = false;
    };
  }, [reset, scope, scanning, previewing, analysisBusy, device]);

  const step = review
    ? 2
    : listing?.files.length && discoveredCount === undefined
      ? 1
      : 0;
  const busy = selecting || reset || scanning || previewing || analysisBusy;
  useGSAP(
    () => {
      if (motionEnabled && organize.current) {
        gsap.from(".stepper [aria-current] > span", {
          scale: 0.84,
          duration: 0.18,
          ease: "power2.out",
        });
        gsap.from(".folder-start, .organize-body", {
          opacity: 0.72,
          y: 4,
          duration: 0.2,
          ease: "power2.out",
        });
      }
    },
    {
      scope: organize,
      dependencies: [step, scope, motionEnabled],
      revertOnUpdate: true,
    },
  );
  useEffect(() => {
    if (!scope && restoreChooseFocus.current) {
      chooseButton.current?.focus();
      restoreChooseFocus.current = false;
    }
  }, [scope]);
  return (
    <section className="organize" aria-label="Organize" ref={organize}>
      <div className="workflow-content" data-folder-selected={Boolean(scope)}>
        <ol className="stepper" aria-label="Organize progress">
          {["Discover", "Analyze", "Organize"].map((label, index) => (
            <li
              key={label}
              aria-current={index === step ? "step" : undefined}
              data-complete={index < step}
            >
              <span aria-hidden="true">{index < step ? "✓" : index + 1}</span>
              {label}
            </li>
          ))}
        </ol>
        {!scope ? (
          <div className="folder-start">
            <button
              ref={chooseButton}
              className="choose-folder primary"
              type="button"
              disabled={selecting}
              onClick={() => void selectFolder()}
            >
              <svg aria-hidden="true" viewBox="0 0 24 24">
                <path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />
              </svg>
              {selecting ? "Choosing folder…" : "Choose folder"}
            </button>
            {status && <p role="status">{status}</p>}
          </div>
        ) : (
          <div className="organize-body">
            {(scanning || previewing) && !reset && (
              <button
                className="subtle"
                onClick={() => {
                  scan.current?.abort();
                }}
              >
                Cancel {previewing ? "preview" : "scan"}
              </button>
            )}
            {(status || reset) && (
              <p className="folder-status" role="status">
                {reset ? "Starting over…" : status}
              </p>
            )}
            {!scanning && listing?.files.length === 0 && (
              <p>No files discovered.</p>
            )}
            {filesystem &&
              organizationIntent?.inspectRun &&
              listing?.generation && (
                <button
                  type="button"
                  disabled={filesystem.busy || scanning}
                  onClick={() => void reconcile()}
                >
                  {organizationIntent.closeStep === undefined
                    ? "Check current state"
                    : "Leave unresolved change as is"}
                </button>
              )}
            {pendingHistory && (
              <div>
                <button
                  type="button"
                  disabled={selecting || scanning}
                  onClick={() =>
                    void selectFolder(
                      parentRunId,
                      pendingHistory,
                      pendingHistory.workspaceId,
                    )
                  }
                >
                  Choose original workspace
                </button>
                <button type="button" onClick={onBackToHistory}>
                  Back to History
                </button>
              </div>
            )}
            {outcome && (
              <div className="folder-toolbar">
                <button className="primary" onClick={() => void selectFolder()}>
                  Choose another folder
                </button>
                <button onClick={onBackToHistory}>View in History</button>
              </div>
            )}
            {filesystem && (
              <ExecutionStatus
                status={
                  filesystem.scopeId === scope.scopeId
                    ? filesystem.status
                    : undefined
                }
                error={
                  filesystem.scopeId === scope.scopeId
                    ? filesystem.error
                    : undefined
                }
                cancel={() => void filesystem.cancel()}
              />
            )}
            {scope &&
              listing &&
              !outcome &&
              (review ||
                listing.files.length > 0 ||
                (listing.directories?.length ?? 0) > 1 ||
                organizationIntent?.undoRun) && (
                <FileAnalysisPanel
                  key={listingVersion}
                  analysis={analysis}
                  configuredImageMode={configuredImageMode}
                  budget={budget}
                  onBudgetChange={onBudgetChange}
                  organization={organization}
                  organizationIntent={organizationIntent}
                  onExecute={filesystem ? execute : undefined}
                  footerHost={footerHost}
                  onRescanPlan={rescanPlan}
                  failedApply={
                    filesystem?.scopeId === scope.scopeId &&
                    filesystem.requestedAction?.kind === "apply" &&
                    filesystem.status?.phase === "blocked"
                      ? {
                          action: filesystem.requestedAction,
                          issues: filesystem.status.issues,
                        }
                      : undefined
                  }
                  onConfigure={onConfigure}
                  scope={scope.scopeId}
                  files={listing.files}
                  initialSelection={initialSelection}
                  onSelectionChange={(selected) => {
                    const generation = listing.generation;
                    if (!workflowSelection || !generation) return;
                    selectionWrite.current = selectionWrite.current
                      .then(async () => {
                        await workflowSelection(
                          scope.scopeId,
                          generation,
                          selected,
                        );
                      })
                      .catch(() => {});
                  }}
                  directories={listing.directories}
                  generation={listing.generation}
                  parentRunId={parentRunId}
                  autoResume={resumeAnalysis}
                  deviceBusy={
                    selecting ||
                    reset ||
                    scanning ||
                    previewing ||
                    !!filesystem?.busy
                  }
                  review={review}
                  onReview={setReview}
                  onOrganizationDone={() => setOutcome(true)}
                  onBusy={(busy) => {
                    setAnalysisBusy(busy);
                    if (!busy) onHistoryChange();
                  }}
                  onHistoryChange={onHistoryChange}
                  onRegisterSource={onRegisterSource}
                  resetSignal={resetController.signal}
                  motionEnabled={motionEnabled}
                  onAnalysisStarted={() => setDiscoveredCount(undefined)}
                  discovering={discoveredCount !== undefined}
                  folder={scope.label}
                  onPreview={requestPreview}
                  preview={preview}
                  onPreviewLoad={() =>
                    setStatus((current) =>
                      current === "Loading generated preview…" ? "" : current,
                    )
                  }
                  onPreviewError={() => {
                    discardPreview();
                    setStatus("Could not display the generated preview.");
                  }}
                />
              )}
          </div>
        )}
      </div>
      {scope && (
        <footer className="workflow-footer" aria-label="Workflow actions">
          <div className="workflow-navigation">
            <button
              type="button"
              className="workflow-icon-button"
              aria-label={
                outcome
                  ? "Back to History"
                  : review
                    ? "Back to Analyze"
                    : step === 1
                      ? "Back to Discover"
                      : "Back to Choose folder"
              }
              title={
                outcome
                  ? "Back to History"
                  : review
                    ? "Back to Analyze"
                    : step === 1
                      ? "Back to Discover"
                      : "Back to Choose folder"
              }
              ref={resetButton}
              disabled={busy || filesystem?.busy}
              onClick={() => {
                if (outcome) onBackToHistory();
                else if (review) setReview(false);
                else if (step === 1)
                  setDiscoveredCount(listing?.files.length ?? 0);
                else beginReset();
              }}
            >
              <ArrowLeft aria-hidden="true" />
            </button>
            <div className="workflow-folder" title={scope.label}>
              <Folder aria-hidden="true" />
              <div className="workflow-folder-copy">
                <span>{scope.label}</span>
                {listing && (
                  <small className="workflow-folder-size">
                    {listing.files.length.toLocaleString()} files
                    {listing.files.length > 0 &&
                    listing.files.every((file) => file.sizeBytes !== undefined)
                      ? ` · ${fileSize(listing.files.reduce((size, file) => size + (file.sizeBytes ?? 0), 0))}`
                      : ""}
                  </small>
                )}
              </div>
            </div>
            <button
              type="button"
              className="workflow-icon-button"
              aria-label={`Change folder, currently ${scope.label}`}
              title="Change folder"
              disabled={busy || filesystem?.busy}
              onClick={() => void selectFolder()}
            >
              <Pencil aria-hidden="true" />
            </button>
            {step === 0 && !outcome && (
              <button
                type="button"
                className="workflow-icon-button"
                aria-label="Refresh folder"
                title="Refresh folder"
                disabled={busy || filesystem?.busy}
                onClick={() => void discover()}
              >
                <RefreshCw aria-hidden="true" />
              </button>
            )}
          </div>
          <div className="workflow-action-host" ref={setFooterHost} />
        </footer>
      )}
    </section>
  );
}
