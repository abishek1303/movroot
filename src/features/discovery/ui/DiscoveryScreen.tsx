import { ArrowLeft, Folder, Pencil, RefreshCw, X } from "lucide-react";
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
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  startTransition,
  type Ref,
} from "react";
import type {
  DeviceScope,
  Discovery,
  DiscoveryBatch,
  ExclusionChange,
  FileId,
  WorkspaceExclusions,
} from "../application/contracts";
import type { DeviceAdapter } from "../application/device";

const emptyFiles: Discovery["files"] = [];
const emptyScan: DiscoveryBatch & {
  knownBytes: number;
  allSizesKnown: boolean;
} = {
  files: emptyFiles,
  directories: [],
  knownBytes: 0,
  allSizesKnown: true,
};

export function DiscoveryScreen({
  device,
  analysis,
  configuredImageMode,
  budget,
  onBudgetChange,
  onRegisterSource,
  workflowExclusions,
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
  workflowExclusions: (
    scope: DeviceScope["scopeId"],
    generation: string,
    change?: ExclusionChange,
  ) => Promise<WorkspaceExclusions>;
  onRegisterSource?: (scope: DeviceScope["scopeId"]) => Promise<void>;
  organization: OrganizationPort;
  motionEnabled: boolean;
  onConfigure: () => void;
  onBackToHistory: () => void;
  onHistoryChange: () => void;
  filesystem?: ReturnType<typeof useExecution>;
  pickerRef?: Ref<{
    open(organization: OrganizationIntent): void;
  }>;
}) {
  const [footerHost, setFooterHost] = useState<HTMLElement | null>(null);
  const [scope, setScope] = useState<DeviceScope>();
  const [outcome, setOutcome] = useState(false);
  const [review, setReview] = useState(false);
  const [analysisBusy, setAnalysisBusy] = useState(false);
  const [selecting, setSelecting] = useState(false);
  const [freshScan, setFreshScan] = useState(false);
  const [status, setStatus] = useState("");
  const [resetController, setResetController] = useState(
    () => new AbortController(),
  );
  const stopDialog = useRef<HTMLDialogElement>(null);
  const chooseButton = useRef<HTMLButtonElement>(null);
  const restoreChooseFocus = useRef(false);
  const organize = useRef<HTMLElement>(null);
  const revision = useRef(0);
  const [pendingHistory, setPendingHistory] = useState<OrganizationIntent>();
  const [listingVersion, setListingVersion] = useState(0);
  const [organizationIntent, setOrganizationIntent] =
    useState<OrganizationIntent>();
  const [exclusions, setExclusions] = useState<WorkspaceExclusions>();
  const [listing, setListing] = useState<Discovery>();
  const [discoveredCount, setDiscoveredCount] = useState<number>();

  const [scanning, setScanning] = useState(false);
  const [scanView, setScanView] = useState<typeof emptyScan>();
  const [discoveryReady, setDiscoveryReady] = useState(false);
  const savedTotals = useMemo(() => {
    if (!listing) return undefined;
    let knownBytes = 0;
    let allSizesKnown = true;
    for (const file of listing.files) {
      if (file.sizeBytes === undefined) allSizesKnown = false;
      else knownBytes += file.sizeBytes;
    }
    return { count: listing.files.length, knownBytes, allSizesKnown };
  }, [listing]);
  const footerTotals = scanView
    ? {
        count: scanView.files.length,
        knownBytes: scanView.knownBytes,
        allSizesKnown: scanView.allSizesKnown,
      }
    : savedTotals;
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
    if (request !== revision.current) return;
    scan.current = null;
    setPreviewing(false);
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
    setStatus("");
    if (!preserveReview) {
      setReview(false);
      setDiscoveryReady(false);
      setDiscoveredCount(0);
      setListingVersion((value) => value + 1);
      setScanView(emptyScan);
    }
    const collected: typeof emptyScan = {
      ...emptyScan,
      files: [],
      directories: [],
    };
    let timer: number | undefined;
    const onProgress = preserveReview
      ? undefined
      : (batch: DiscoveryBatch) => {
          if (controller.signal.aborted || request !== revision.current) return;
          collected.directories.push(...batch.directories);
          collected.files.push(...batch.files);
          for (const file of batch.files) {
            if (file.sizeBytes === undefined) collected.allSizesKnown = false;
            else collected.knownBytes += file.sizeBytes;
          }
          if (timer === undefined) {
            timer = window.setTimeout(
              () => {
                timer = undefined;
                if (
                  !controller.signal.aborted &&
                  request === revision.current
                ) {
                  const snapshot = {
                    ...collected,
                    files: collected.files.slice(),
                    directories: collected.directories.slice(),
                  };
                  startTransition(() => setScanView(snapshot));
                }
              },
              collected.files.length >= 25_000 ? 240 : 120,
            );
          }
        };
    const result = await device.discover(
      target.scopeId,
      controller.signal,
      false,
      onProgress,
    );
    window.clearTimeout(timer);
    const saved =
      result.ok && result.value.generation && !controller.signal.aborted
        ? await workflowExclusions(
            target.scopeId,
            result.value.generation,
          ).catch(() => undefined)
        : undefined;
    if (request !== revision.current) return;
    scan.current = null;
    setScanning(false);
    setScanView(undefined);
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
      setExclusions(saved);
      if (!preserveReview) setReview(false);
      setListing(result.value);
      setDiscoveryReady(
        result.value.generation !== undefined &&
          result.value.persistence !== "unavailable" &&
          saved !== undefined,
      );
      if (!preserveReview) setDiscoveredCount(result.value.files.length);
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

  useImperativeHandle(pickerRef, () => ({
    open(intent) {
      void selectFolder(intent);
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
    intent?: OrganizationIntent,
    workspace?: string,
  ): Promise<"selected" | "cancelled" | "unavailable" | undefined> {
    if (selecting || scan.current || analysisBusy || filesystem?.busy) {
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
    const result = await device.selectScope(workspace);
    setSelecting(false);
    if (request !== revision.current) return;
    if (!result.ok) {
      setStatus("Could not authorize the selected folder.");
      return "unavailable";
    } else if (result.value.status === "selected") {
      setOutcome(false);
      discardPreview();
      setListing(undefined);
      setReview(false);
      setScope(result.value.scope);
      if (intent) setFreshScan(false);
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
      return "cancelled";
    }
  }

  function cancelScan() {
    const active = scan.current;
    if (!active) return;
    revision.current++;
    scan.current = null;
    active.abort();
    setScanning(false);
    setScanView(undefined);
    setStatus("Scan cancelled.");
  }

  function leaveStep() {
    if (outcome) {
      onBackToHistory();
      return;
    }
    if (scanning) cancelScan();
    if (previewing) {
      revision.current++;
      scan.current?.abort();
      scan.current = null;
      setPreviewing(false);
    }
    if (analysisBusy || (!review && step === 0)) {
      resetController.abort();
      setResetController(new AbortController());
      setAnalysisBusy(false);
    }
    if (review) {
      setReview(false);
    } else if (step === 1) {
      setDiscoveredCount(listing?.files.length ?? 0);
    } else if (scope) {
      const request = ++revision.current;
      discardPreview();
      setListing(undefined);
      setDiscoveryReady(false);
      setOutcome(false);
      setScope(undefined);
      setFreshScan(false);
      setDiscoveredCount(undefined);
      setPendingHistory(undefined);
      setOrganizationIntent(undefined);
      setStatus("");
      restoreChooseFocus.current = true;
      void device.clearScope(scope.scopeId).then((result) => {
        if (
          revision.current === request &&
          !result.ok &&
          result.error !== "scopeInactive"
        )
          setStatus("Could not clear the previous folder.");
      });
    }
  }

  const step = review
    ? 2
    : listing?.files.length && discoveredCount === undefined
      ? 1
      : 0;
  const busy = selecting || scanning || previewing || analysisBusy;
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
            <label className="fresh-scan-option">
              <input
                type="checkbox"
                checked={freshScan}
                disabled={selecting}
                onChange={(event) => setFreshScan(event.target.checked)}
              />
              <span>Fresh scan</span>
            </label>
            {freshScan && (
              <small>Reanalyzes supported files. API charges may apply.</small>
            )}
            {status && <p role="status">{status}</p>}
          </div>
        ) : (
          <div className="organize-body">
            {previewing && (
              <button
                className="subtle"
                onClick={() => {
                  scan.current?.abort();
                }}
              >
                Cancel preview
              </button>
            )}
            {status && (
              <p className="folder-status" role="status">
                {status}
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
            {(scanView || listing || discoveredCount !== undefined) &&
              !outcome && (
                <FileAnalysisPanel
                  key={`${scope.scopeId}:${listingVersion}`}
                  analysis={analysis}
                  freshScan={freshScan}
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
                  files={scanView ? emptyFiles : (listing?.files ?? emptyFiles)}
                  scanView={scanView}
                  scanning={scanning}
                  discoveryReady={discoveryReady}
                  exclusions={scanView ? undefined : exclusions}
                  onExclusionChange={async (change) => {
                    const generation = listing?.generation;
                    if (!generation) throw new Error("scopeInactive");
                    const current = revision.current;
                    const saved = await workflowExclusions(
                      scope.scopeId,
                      generation,
                      change,
                    );
                    if (current === revision.current) setExclusions(saved);
                  }}
                  directories={listing?.directories}
                  generation={scanView ? undefined : listing?.generation}
                  deviceBusy={
                    selecting || scanning || previewing || !!filesystem?.busy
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
              disabled={selecting || filesystem?.busy}
              onClick={() => {
                if (scanning || previewing || analysisBusy)
                  stopDialog.current?.showModal();
                else leaveStep();
              }}
            >
              <ArrowLeft aria-hidden="true" />
            </button>
            <div className="workflow-folder" title={scope.label}>
              <Folder aria-hidden="true" />
              <div className="workflow-folder-copy">
                <span>{scope.label}</span>
                {footerTotals && (
                  <small className="workflow-folder-size">
                    {footerTotals.count.toLocaleString()} files
                    {footerTotals.count > 0 && footerTotals.allSizesKnown
                      ? ` · ${fileSize(footerTotals.knownBytes)}`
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
          <div className="workflow-action-host" ref={setFooterHost}>
            {scanning && (
              <button
                className="workflow-icon-button"
                type="button"
                aria-label="Cancel scan"
                title="Cancel scan"
                onClick={cancelScan}
              >
                <X aria-hidden="true" />
              </button>
            )}
          </div>
        </footer>
      )}
      <dialog
        className="workflow-dialog"
        ref={stopDialog}
        aria-labelledby="stop-workflow-title"
      >
        <h2 id="stop-workflow-title">Stop and go back?</h2>
        <form method="dialog" className="ingestion-consent-actions">
          <button type="submit" autoFocus>
            Keep working
          </button>
          <button type="submit" className="primary" onClick={leaveStep}>
            Stop and go back
          </button>
        </form>
      </dialog>
    </section>
  );
}
