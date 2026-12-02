import { FileDetailsContent } from "./FileDetailsContent";
import {
  FolderExplorer,
  folderPath,
  type ExplorerFolder,
} from "./FolderExplorer";
import { createPortal } from "react-dom";
import { AnalyzeSummary, rankCategories } from "./AnalyzeSummary";
import { Pagination } from "../../../components/Pagination";
import type { Plan } from "../../organization/application/organization";
import type { ExecutionStatus } from "../../organization/application/execution";
import { exclusionLabel, summarizeAnalysis } from "../application/outcomes";
import type { ExecutionAction } from "../../organization/application/execution";
import type { OrganizationIntent } from "../../history/application/history";
import type { OrganizationPort } from "../../organization/application/organization";
import { createAnalysisController, needsKey } from "../application/controller";
import { projectSemanticCategories } from "../application/semantic-category";
import { Info, Layers, ArrowRight, LoaderCircle, X } from "lucide-react";
import { AnalyzeExcerpt, AnalyzeStatus } from "./AnalyzeFileRow";
import {
  FilesystemBrowser,
  DistributionBreakdown,
  FileTypeIcon,
  rowPageSize,
} from "./FilesystemBrowser";
import type { Failure } from "../../inference/application/contracts";
import { fileVisualKind } from "../../../components/motion/Artwork";
import { Flip, gsap, useGSAP } from "../../../components/motion/engine";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type {
  Discovery,
  DiscoveryBatch,
  ExclusionChange,
  FileId,
  WorkspaceExclusions,
  ScopeId,
} from "../../discovery/application/contracts";
import type { ImageMode, SemanticFileAnalysis } from "../application/contracts";
import { ReviewPreview } from "./ReviewPreview";
import {
  fileAnalysisPolicy,
  type FileAnalysis,
  type FileProgress,
} from "../application/run";

const money = (nanodollars: number) =>
  `$${(nanodollars / 1_000_000_000).toFixed(9)}`;
const displayMoney = (nanodollars: number) => {
  const dollars = nanodollars / 1_000_000_000;
  if (dollars > 0 && dollars < 0.001) return "< $0.001";
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: "USD",
    maximumFractionDigits: 3,
  }).format(dollars);
};

function failureMessage(code: Failure["code"]) {
  switch (code) {
    case "credentialMissing":
      return "Add a Meta API key to analyze these files.";
    case "authentication":
    case "invalidCredential":
      return "Meta could not accept this API key. Check it in Settings.";
    case "credentialStore":
    case "credentialConfiguration":
      return "The API key could not be read. Check your provider settings.";
    case "accessDenied":
      return "This project does not have access to the analysis model.";
    case "rateLimited":
      return "Meta is limiting requests.";
    case "timeout":
      return "Meta did not respond in time.";
    case "persistenceUnavailable":
      return "Analysis results could not be saved.";
    case "budgetExceeded":
      return "The spending limit was reached.";
    case "busy":
      return "Another analysis is finishing. Try again in a moment.";
    case "staleSession":
      return "Folder access expired. Choose the folder again.";

    default:
      return "Analysis could not finish. Check the file statuses below.";
  }
}

function fileIconTone(extension?: string) {
  const suffix = extension?.toLowerCase() ?? "";
  if (/^(mp4|mov|mkv|webm|avi)$/.test(suffix)) return "video";
  if (/^(mp3|wav|m4a|flac|ogg)$/.test(suffix)) return "audio";
  if (/^(zip|7z|rar|tar|gz)$/.test(suffix)) return "archive";
  return fileVisualKind(extension);
}

// Group filename metadata for Discover only. Analysis has its own format checks.
const discoverTypes = [
  {
    name: "Media",
    tone: "image",
    extensions:
      /^(apng|avif|bmp|gif|heic|heif|ico|jpe?g|png|raw|svg|tiff?|webp|aac|aiff?|flac|m4a|mp3|oga|ogg|opus|wav|wma|avi|m4v|mkv|mov|mp4|mpeg|mpg|ogv|webm|wmv)$/,
  },
  {
    name: "Documents",
    tone: "text",
    extensions:
      /^(doc[mx]?|dot[xm]?|log|md|markdown|od[pt]|pages|pdf|ppt[mx]?|rtf|tex|text|txt)$/,
  },
  {
    name: "Data",
    tone: "data",
    extensions:
      /^(arrow|avro|csv|db|feather|geojson|json[cl]?|ndjson|numbers|ods|parquet|sas7bdat|sqlite3?|tsv|xls[bmx]?|xml)$/,
  },
  {
    name: "Code",
    tone: "code",
    extensions:
      /^(asm|bash|bat|c|cc|cfg|clj|cmd|conf|config|cpp|cs|css|dart|fish|go|graphql|h|hpp|hs|html?|ini|java|js|jsx|kt|kts|lua|mjs|php|pl|ps1|py|rb|rs|sass|scala|scss|sh|sql|svelte|swift|toml|ts|tsx|vue|yaml|yml|zsh)$/,
  },
] as const;
const otherType = { name: "Other", tone: "other" } as const;

function discoverType({ extension, displayName }: Discovery["files"][number]) {
  const suffix = extension?.toLowerCase() ?? "";
  if (suffix === "txt" && /^cmakelists\.txt$/i.test(displayName))
    return discoverTypes[3];
  return (
    discoverTypes.find(({ extensions }) => extensions.test(suffix)) ??
    (/^(?:dockerfile|makefile|\.env(?:\..+)?|\.editorconfig|\.gitignore|\.gitattributes|\.npmrc)$/i.test(
      displayName,
    )
      ? discoverTypes[3]
      : otherType)
  );
}

export function FileAnalysisPanel({
  analysis,
  freshScan = false,
  organization,
  organizationIntent,
  onExecute,
  footerHost,
  onRescanPlan,
  onHistoryChange,
  failedApply,
  onConfigure,
  scope,
  files,
  scanView,
  scanning,
  discoveryReady,
  exclusions,
  onExclusionChange,
  directories,
  generation,
  deviceBusy,
  review,
  onReview,
  onOrganizationDone,
  onBusy,
  resetSignal,
  motionEnabled,
  onAnalysisStarted,
  discovering,
  folder,
  configuredImageMode,
  budget,
  onBudgetChange,
  onRegisterSource,
  onPreview,
  preview,
  onPreviewError,
  onPreviewLoad,
}: {
  analysis: FileAnalysis;
  freshScan?: boolean;
  organization: OrganizationPort;
  organizationIntent?: OrganizationIntent;
  onRescanPlan?: (
    plan: string,
    revision: number,
  ) => Promise<Plan | null | undefined>;
  failedApply?: {
    action: Extract<ExecutionAction, { kind: "apply" }>;
    issues: ExecutionStatus["issues"];
  };
  onHistoryChange: () => void;
  footerHost: HTMLElement | null;
  onExecute?: (action: ExecutionAction) => Promise<void>;
  generation?: string;
  onConfigure: () => void;
  scope: ScopeId;
  files: Discovery["files"];
  scanView?: DiscoveryBatch;
  scanning: boolean;
  discoveryReady: boolean;
  exclusions?: WorkspaceExclusions;
  onExclusionChange: (change: ExclusionChange) => Promise<void>;
  directories?: Discovery["directories"];
  deviceBusy: boolean;
  review: boolean;
  onOrganizationDone: () => void;
  onReview: (review: boolean) => void;
  onBusy: (busy: boolean) => void;
  resetSignal: AbortSignal;
  motionEnabled: boolean;
  onAnalysisStarted: () => void;
  discovering: boolean;
  configuredImageMode: ImageMode;
  budget: number;
  onBudgetChange?: (budget: number) => void;
  onRegisterSource?: (scope: ScopeId) => Promise<void>;
  folder: string;
  onPreview: (id: FileId, name: string) => void;
  preview?: { url: string; fileId: FileId };
  onPreviewError: () => void;
  onPreviewLoad: () => void;
}) {
  const excludedFiles = useMemo(
    () => new Set(exclusions?.excludedFiles),
    [exclusions],
  );
  const proposalExclusions = useMemo(
    () => new Set(exclusions?.proposalFiles),
    [exclusions],
  );
  const discoverStage = useRef<HTMLDivElement>(null);
  const [savingExclusion, setSavingExclusion] = useState(false);
  const [exclusionError, setExclusionError] = useState("");
  const exclusionWrite = useRef(false);

  async function updateExclusion(change: ExclusionChange) {
    if (exclusionWrite.current) return;
    exclusionWrite.current = true;
    setSavingExclusion(true);
    setExclusionError("");
    try {
      await onExclusionChange(change);
    } catch {
      setExclusionError(
        "Could not save the exclusion. Try again after the current operation.",
      );
    } finally {
      exclusionWrite.current = false;
      setSavingExclusion(false);
    }
  }
  const [progress, setProgress] = useState<
    Partial<Record<FileId, FileProgress>>
  >({});
  const [stage, setStage] = useState<"checking" | "running">();
  const [failure, setFailure] = useState<Failure["code"]>();
  const [message, setMessage] = useState("");
  const [submittedMode, setSubmittedMode] = useState<ImageMode>();
  const imageMode = submittedMode ?? configuredImageMode;
  const controller = useMemo(
    () => createAnalysisController(analysis),
    [analysis],
  );
  const analysisVisual = useRef<HTMLDivElement>(null);
  const flipState = useRef<ReturnType<typeof Flip.getState> | undefined>(
    undefined,
  );
  const [openedReview, setOpenedReview] = useState(false);
  const [organizationRequest, requestOrganization] = useState<{
    selected: FileId[];
    excluded?: ReadonlySet<FileId>;
  }>();
  const reviewContent = useRef<HTMLDivElement>(null);
  const reviewButton = useRef<HTMLButtonElement>(null);
  const lastReview = useRef(false);
  useLayoutEffect(() => {
    if (lastReview.current === review) return;
    lastReview.current = review;
    (review ? reviewContent.current : reviewButton.current)?.focus();
  }, [review]);
  useGSAP(
    () => {
      const state = flipState.current;
      flipState.current = undefined;
      if (!review || !motionEnabled || !state || !reviewContent.current) return;
      const transition = Flip.from(state, {
        targets: reviewContent.current,
        scale: true,
        duration: 0.32,
        ease: "power2.out",
        prune: true,
      });
      return () => transition.revert();
    },
    { dependencies: [review, motionEnabled], revertOnUpdate: true },
  );
  const [, refreshUsageView] = useState(0);
  useEffect(() => {
    let active = true;
    void controller
      .refreshUsage()
      .then(() => {
        if (active) refreshUsageView((value) => value + 1);
      })
      .catch(() => {
        if (active) setMessage("Local persistence is unavailable.");
      });
    return () => {
      active = false;
      controller.cancel();
    };
  }, [controller]);

  const selection = useMemo(
    () =>
      files.map(({ fileId }) => fileId).filter((id) => !excludedFiles.has(id)),
    [excludedFiles, files],
  );
  const [interrupted, setInterrupted] = useState(false);
  const [paidRetry, setPaidRetry] = useState<FileId[]>();

  const [authorizing, setAuthorizing] = useState(false);
  const authorization = useRef(false);

  async function analyzeFolder() {
    if (
      !discoveryReady ||
      !exclusions ||
      authorization.current ||
      exclusionWrite.current
    )
      return;
    authorization.current = true;
    setAuthorizing(true);
    try {
      if (onRegisterSource) await onRegisterSource(scope);
      if (resetSignal.aborted) return;
      await startAnalysis(
        pendingSelection,
        [],
        pendingSelection.length === selection.length,
      );
    } catch {
      if (!resetSignal.aborted)
        setMessage(
          "Could not authorize this folder for Library sync. Try again.",
        );
    } finally {
      authorization.current = false;
      setAuthorizing(false);
    }
  }

  async function startAnalysis(
    ids: readonly FileId[],
    retryIds: FileId[] = [],
    wholeSource = false,
  ) {
    if (!ids.length) {
      setQuery("");
      setAnalysisFilter(undefined);
      setPage(0);
      setMessage("");
      onAnalysisStarted();
      return;
    }
    const submitted = new Set(ids);
    await controller.start(
      {
        scope,
        generation,
        retryIds,
        ids: wholeSource ? [] : [...ids],
        wholeSource,
        freshScan,
        imageMode,
        budget,
        resetSignal,
      },
      {
        started() {
          setSubmittedMode(imageMode);
          onBusy(true);
          setQuery("");
          setAnalysisFilter(undefined);
          setPage(0);
          setMessage("");
          setFailure(undefined);
          setInterrupted(false);
          setProgress((previous) =>
            Object.fromEntries(
              Object.entries(previous).filter(
                ([id]) => !submitted.has(id as FileId),
              ),
            ),
          );
          onAnalysisStarted();
        },
        stage: setStage,
        usage: () => refreshUsageView((value) => value + 1),
        running() {},
        progress(file, value) {
          if (submitted.has(file))
            setProgress((previous) => ({ ...previous, [file]: value }));
        },
        progressBatch(updates) {
          const accepted = updates.filter(([id]) => submitted.has(id));
          if (accepted.length)
            setProgress((previous) => ({
              ...previous,
              ...Object.fromEntries(accepted),
            }));
        },
        finished(outcome) {
          setInterrupted(
            Boolean(
              outcome.interrupted || outcome.failure === "budgetExceeded",
            ),
          );
          setFailure(outcome.failure);
        },
        idle() {
          setStage(undefined);
          onBusy(false);
        },
      },
    );
  }

  const usage = analysis.usage();
  const { total, unsupported, success, pendingSelection, retryRequiredIds } =
    useMemo(
      () => summarizeAnalysis(selection, progress),
      [selection, progress],
    );
  const proposalSelection = useMemo(
    () => selection.filter((id) => !proposalExclusions.has(id)),
    [selection, proposalExclusions],
  );
  const canReview =
    !!exclusions &&
    proposalSelection.some((id) => {
      const item = progress[id];
      return item?.state === "finished" && "result" in item.attempt;
    }) &&
    !stage &&
    !deviceBusy &&
    !savingExclusion;
  const running = stage === "running";
  const [query, setQuery] = useState("");
  const [discoverFilter, setDiscoverFilter] = useState<string>();
  const [analysisFilter, setAnalysisFilter] = useState<string>();
  const filter = discovering ? discoverFilter : analysisFilter;
  const setFilter = discovering ? setDiscoverFilter : setAnalysisFilter;
  const [sort, setSort] = useState<"name" | "summary" | "status">("name");
  const [descending, setDescending] = useState(false);
  const chargesDialog = useRef<HTMLDialogElement>(null);
  const chargesTrigger = useRef<HTMLButtonElement>(null);

  const [page, setPage] = useState(0);
  const pageSize = rowPageSize;
  const [inspected, setInspected] = useState<FileId>();
  const fileDialog = useRef<HTMLDialogElement>(null);
  const detailTrigger = useRef<HTMLElement | null>(null);
  const selectedFile = inspected
    ? files.find(({ fileId }) => fileId === inspected)
    : undefined;
  const selectedProgress = inspected ? progress[inspected] : undefined;
  function inspect(id: FileId) {
    detailTrigger.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    setInspected(id);
    fileDialog.current?.showModal();
    const file = files.find(({ fileId }) => fileId === id);
    if (
      file &&
      preview?.fileId !== id &&
      !deviceBusy &&
      !stage &&
      /^(png|jpe?g)$/i.test(file.extension ?? "")
    )
      onPreview(id, file.displayName);
  }
  const details = useRef(new Map<string, SemanticFileAnalysis>());
  const [detail, setDetail] = useState<{
    key: string;
    value: SemanticFileAnalysis;
  }>();
  const inspectedAttempt = inspected ? progress[inspected] : undefined;
  const inspectedReceipt =
    inspectedAttempt?.state === "finished"
      ? inspectedAttempt.attempt.receipt
      : undefined;
  const detailKey =
    generation && inspected && inspectedReceipt
      ? `${generation}/${imageMode}/${inspected}/${inspectedReceipt}`
      : undefined;
  useEffect(() => {
    if (!detailKey || !generation || !inspected || !inspectedReceipt) return;
    let attached = true;
    const map = details.current;
    function retain(value: SemanticFileAnalysis) {
      if (!attached || !detailKey) return;
      map.delete(detailKey);
      map.set(detailKey, value);
      const encoder = new TextEncoder();
      let size = [...map.values()].reduce(
        (total, item) => total + encoder.encode(JSON.stringify(item)).length,
        0,
      );
      while (map.size > 8 || size > 2 * 1024 * 1024) {
        const oldest = map.keys().next().value;
        if (!oldest) break;
        size -= encoder.encode(JSON.stringify(map.get(oldest))).length;
        map.delete(oldest);
      }
      setDetail({ key: detailKey, value });
    }
    const existing = map.get(detailKey);
    if (existing) {
      queueMicrotask(() => retain(existing));
    } else {
      void analysis.scheduler
        .detail(scope, generation, inspected, imageMode, inspectedReceipt)
        .then(retain, () => undefined);
    }
    return () => {
      attached = false;
    };
  }, [
    analysis.scheduler,
    detailKey,
    generation,
    imageMode,
    inspected,
    inspectedReceipt,
    scope,
  ]);
  const inspectedDetail = detail?.key === detailKey ? detail?.value : undefined;

  const detailResult =
    inspectedDetail ??
    (inspectedAttempt?.state === "finished" &&
    "result" in inspectedAttempt.attempt
      ? inspectedAttempt.attempt.result
      : undefined);
  const { categories, classifications } = useMemo(
    () => projectSemanticCategories(selection, progress),
    [selection, progress],
  );
  const stageFiles = useMemo(() => {
    if (discovering) return scanView?.files ?? files;
    const active = new Set(selection);
    return files.filter(({ fileId }) => active.has(fileId));
  }, [discovering, files, scanView, selection]);
  const groups = useMemo(() => {
    const counts = new Map<
      string,
      { name: string; count: number; tone?: string }
    >();
    for (const file of stageFiles) {
      const kind = discovering ? discoverType(file) : undefined;
      const name = kind?.name ?? categories.get(file.fileId);
      if (!name) continue;
      const group = counts.get(name);
      if (group) group.count++;
      else counts.set(name, { name, count: 1, tone: kind?.tone });
    }
    return counts;
  }, [categories, discovering, stageFiles]);
  const summaries = useMemo(() => {
    const result = new Map<FileId, string>();
    if (!discovering)
      for (const { fileId } of stageFiles) {
        const value = progress[fileId];
        if (value?.state === "finished" && "result" in value.attempt)
          result.set(fileId, value.attempt.result.summary);
        else if (value?.state === "summarized")
          result.set(fileId, value.summary);
      }
    return result;
  }, [discovering, stageFiles, progress]);
  const searchTerm = query.trim().toLocaleLowerCase();
  const activeSort = discovering ? "name" : sort;
  const direction = !discovering && descending ? -1 : 1;
  const visibleFiles = useMemo(() => {
    const matchesRoot =
      discovering && folder.toLocaleLowerCase().includes(searchTerm);
    const result =
      searchTerm || filter
        ? stageFiles.filter(
            (file) =>
              (!searchTerm ||
                matchesRoot ||
                file.displayName.toLocaleLowerCase().includes(searchTerm) ||
                file.parentPath?.some((part) =>
                  part.toLocaleLowerCase().includes(searchTerm),
                ) ||
                (file.parentPath &&
                  file.parentPath.length > 1 &&
                  file.parentPath
                    .join("/")
                    .toLocaleLowerCase()
                    .includes(searchTerm)) ||
                (!discovering &&
                  summaries
                    .get(file.fileId)
                    ?.toLocaleLowerCase()
                    .includes(searchTerm))) &&
              (!filter ||
                filter ===
                  (discovering
                    ? discoverType(file).name
                    : categories.get(file.fileId))),
          )
        : stageFiles;
    // Retain arrival order during discovery so visible rows settle in place.
    if (discovering && scanning) return result;
    const compare = new Intl.Collator().compare;
    return [...result].sort((a, b) => {
      let comparison = 0;
      if (activeSort === "summary")
        comparison = compare(
          summaries.get(a.fileId) ?? "",
          summaries.get(b.fileId) ?? "",
        );
      if (activeSort === "status")
        comparison = compare(
          progress[a.fileId]?.state ?? "queued",
          progress[b.fileId]?.state ?? "queued",
        );
      return (
        (comparison ||
          compare(a.displayName, b.displayName) ||
          compare(a.fileId, b.fileId)) * direction
      );
    });
  }, [
    activeSort,
    categories,
    direction,
    discovering,
    filter,
    folder,
    progress,
    scanning,
    searchTerm,
    stageFiles,
    summaries,
  ]);
  function sortHeader(key: typeof sort, label: string) {
    const selectedSort = activeSort === key;
    return (
      <button
        type="button"
        className="column-sort"
        aria-label={
          selectedSort
            ? `${label}, sorted ${direction === 1 ? "ascending" : "descending"}`
            : `Sort by ${label}`
        }
        onClick={() => {
          setDescending(selectedSort && direction === 1);
          setSort(key);
          setPage(0);
        }}
      >
        {label}
        {selectedSort && (
          <span aria-hidden="true">{direction === 1 ? " ↑" : " ↓"}</span>
        )}
      </button>
    );
  }
  const discoverDirectories = scanView?.directories ?? directories;
  const root = useMemo(() => {
    const root: ExplorerFolder = {
      id: "",
      name: folder,
      folders: [],
      files: [],
    };
    const locations = new Map<string, ExplorerFolder>();
    if (discovering) {
      if (discoverDirectories?.length) {
        const nodes = new Map(
          discoverDirectories.map((dir) => [
            dir.id,
            dir.parentId
              ? ({
                  id: dir.id,
                  name: dir.name,
                  folders: [],
                  files: [],
                  canExclude: dir.selectable,
                } satisfies ExplorerFolder)
              : root,
          ]),
        );
        for (const dir of discoverDirectories) {
          if (!dir.parentId) continue;
          const node = nodes.get(dir.id);
          if (node) nodes.get(dir.parentId)?.folders.push(node);
        }
        for (const file of visibleFiles) {
          const node = file.parentId ? nodes.get(file.parentId) : root;
          node?.files.push({ file, name: file.displayName });
        }
        if (searchTerm || filter) {
          function matches(branch: ExplorerFolder): boolean {
            branch.folders = branch.folders.filter(matches);
            return Boolean(
              branch.files.length ||
              branch.folders.length ||
              (!filter && branch.name.toLocaleLowerCase().includes(searchTerm)),
            );
          }
          root.folders = root.folders.filter(matches);
        }
      } else {
        for (const file of visibleFiles)
          folderPath(root, locations, file.parentPath ?? []).files.push({
            file,
            name: file.displayName,
          });
      }
    }
    return root;
  }, [
    discoverDirectories,
    discovering,
    filter,
    folder,
    searchTerm,
    visibleFiles,
  ]);

  const pageIndex = Math.min(
    page,
    Math.max(0, Math.ceil(visibleFiles.length / pageSize) - 1),
  );
  const currentFiles = visibleFiles.slice(
    pageIndex * pageSize,
    (pageIndex + 1) * pageSize,
  );
  function retryAnalysis() {
    if (retryRequiredIds.length) {
      setPaidRetry([...retryRequiredIds]);
      chargesDialog.current?.showModal();
    } else {
      void startAnalysis(pendingSelection);
    }
  }

  const configure = !stage && needsKey(failure);
  const budgetReached = !stage && failure === "budgetExceeded";
  const phase = stage
    ? "running"
    : interrupted
      ? "interrupted"
      : summaries.size > 0
        ? "complete"
        : "failed";
  const notice = discovering
    ? message
    : !stage &&
        failure &&
        (configure ||
          budgetReached ||
          (!success && failure !== "retryRequired" && !interrupted))
      ? failureMessage(failure)
      : "";
  const usageDetails = (
    <details className="usage-details">
      <summary>
        Session usage and estimates{" "}
        <span>
          Est. cost <b>{displayMoney(usage.estimated)}</b>
        </span>
      </summary>
      <p>
        AI session · {usage.input} input / {usage.output} output tokens ·{" "}
        {usage.cached} cached · {usage.reasoning} reasoning ·{" "}
        {usage.upperEstimate ? "includes upper estimates" : "estimated"}{" "}
        {money(usage.estimated)}.
      </p>
      <p>
        Active reserves {money(usage.inFlight)} · Unknown exposure{" "}
        {money(usage.reserved)} · {usage.unresolved} unreconciled sends ·{" "}
        {usage.ambiguous} ambiguous attempts. The threshold is a local control
        and provider charges can differ.
      </p>
    </details>
  );
  const actionGroup = useRef<HTMLDivElement>(null);
  useGSAP(
    () => {
      const action = reviewButton.current;
      if (!motionEnabled || discovering || review || !action) return;
      gsap.from(action, {
        opacity: 0,
        y: 4,
        duration: 0.2,
      });
    },
    {
      scope: actionGroup,
      dependencies: [motionEnabled, discovering, review, running, canReview],
      revertOnUpdate: true,
    },
  );
  const actions = (
    <div
      className={
        discovering ? "discover-actions" : "discover-actions analyze-actions"
      }
      ref={actionGroup}
    >
      {!stage &&
        (discovering ? discoveryReady && selection.length > 0 : canReview) && (
          <div className="charges-disclaimer">
            <button
              ref={chargesTrigger}
              type="button"
              className="workflow-icon-button"
              aria-label="AI charges information"
              title="AI charges information"
              aria-haspopup="dialog"
              onClick={() => {
                const dialog = chargesDialog.current;
                dialog?.showModal();
              }}
            >
              <Info aria-hidden="true" />
            </button>
            <span>AI charges may apply</span>
          </div>
        )}
      {stage && (
        <div className="analysis-actions">
          <button
            type="button"
            className="footer-back"
            data-severity="danger"
            onClick={() => controller.cancel()}
          >
            Cancel analysis
          </button>
        </div>
      )}
      {notice && (
        <p className="analysis-notice" role="status">
          {notice}
        </p>
      )}
      {!discovering && (configure || budgetReached) && (
        <button onClick={onConfigure}>
          {configure ? "Configure API key" : "Open Settings"}
        </button>
      )}
      {canReview && !discovering && (
        <button
          className={
            interrupted
              ? "analysis-primary-action"
              : "primary analysis-primary-action"
          }
          aria-label="Organize analyzed files"
          ref={reviewButton}
          onClick={() => {
            if (motionEnabled && analysisVisual.current) {
              try {
                flipState.current = Flip.getState(analysisVisual.current);
              } catch {
                flipState.current = undefined;
              }
            }
            requestOrganization({
              selected: proposalSelection,
              excluded: new Set([...excludedFiles, ...proposalExclusions]),
            });
            setOpenedReview(true);
            onReview(true);
          }}
        >
          <Layers aria-hidden="true" /> Organize{" "}
          <ArrowRight aria-hidden="true" />
        </button>
      )}
      {!stage && (
        <div className="analysis-preparation">
          {discovering && !configure && (
            <div className="analysis-cta">
              <button
                className="primary"
                disabled={
                  deviceBusy ||
                  !discoveryReady ||
                  savingExclusion ||
                  authorizing ||
                  !exclusions ||
                  !selection.length
                }
                onClick={() => void analyzeFolder()}
                title="Analyze this folder and sync it with Library"
                aria-busy={scanning || undefined}
              >
                {scanning && (
                  <LoaderCircle
                    className="workflow-spinner"
                    aria-hidden="true"
                  />
                )}
                Analyze {!scanning && <span aria-hidden="true">→</span>}
              </button>
            </div>
          )}
          {!discovering && pendingSelection.length > 0 && (
            <button
              className={canReview && !interrupted ? undefined : "primary"}
              disabled={deviceBusy}
              onClick={retryAnalysis}
            >
              {interrupted ? "Resume analysis" : "Retry analysis"}
            </button>
          )}
        </div>
      )}
    </div>
  );

  return (
    <section aria-label="Semantic file analysis">
      <dialog
        ref={chargesDialog}
        className="workflow-dialog"
        aria-labelledby="ai-charges-title"
        onClose={() => {
          setPaidRetry(undefined);
          chargesTrigger.current?.focus();
        }}
      >
        {paidRetry ? (
          <>
            <h2 id="ai-charges-title">Retry analysis</h2>
            <p>
              Some files may already have incurred charges. Retrying may incur
              another charge.
            </p>
            <button
              type="button"
              onClick={() => chargesDialog.current?.close()}
            >
              Cancel
            </button>
            <button
              type="button"
              className="primary"
              onClick={() => {
                chargesDialog.current?.close();
                void startAnalysis(pendingSelection, paidRetry);
              }}
            >
              Retry analysis
            </button>
          </>
        ) : (
          <>
            <h2 id="ai-charges-title">AI charges</h2>
            <p>
              {discovering
                ? "Meta Model API processes supported file content, including a single frame from eligible videos on Mac. For other eligible files, it may receive basic file details and a filename."
                : "Selected eligible summaries, permitted filename cues, and folder labels are sent to Meta Model API to generate proposals."}{" "}
              Charges may apply.
            </p>
            <p>
              Estimated session cost <b>{displayMoney(usage.estimated)}</b>
            </p>
            {onRegisterSource && (
              <p>
                Syncing a folder sends supported new and changed files from the
                entire folder to Ember while Movroot is open.
              </p>
            )}
            {pendingSelection.length > 0 && (
              <p>
                Estimated processing if all remaining files need analysis{" "}
                {displayMoney(pendingSelection.length * 350_000)}.
              </p>
            )}
            {onBudgetChange && (
              <label>
                Analysis allowance{" "}
                <select
                  value={budget}
                  disabled={Boolean(stage)}
                  onChange={(event) =>
                    onBudgetChange(Number(event.target.value))
                  }
                >
                  {fileAnalysisPolicy.budgets.map((preset) => (
                    <option key={preset} value={preset}>
                      {money(preset)}
                    </option>
                  ))}
                </select>
              </label>
            )}
            {usageDetails}
            <button
              type="button"
              autoFocus
              onClick={() => chargesDialog.current?.close()}
            >
              Close
            </button>
          </>
        )}
      </dialog>
      <dialog
        ref={fileDialog}
        className="workflow-dialog file-details-dialog"
        aria-labelledby="file-details-title"
        onClose={() => {
          setInspected(undefined);
          detailTrigger.current?.focus({ preventScroll: true });
        }}
      >
        <div className="file-details-heading">
          <FileTypeIcon tone={fileIconTone(selectedFile?.extension)} />
          <h2 id="file-details-title">{selectedFile?.displayName}</h2>
          <button
            type="button"
            className="workflow-icon-button"
            aria-label="Close file details"
            title="Close file details"
            autoFocus
            onClick={() => fileDialog.current?.close()}
          >
            <X aria-hidden="true" />
          </button>
        </div>
        {selectedFile && (
          <>
            {preview?.fileId === selectedFile.fileId ? (
              <img
                src={preview.url}
                alt={selectedFile.displayName}
                onLoad={onPreviewLoad}
                onError={onPreviewError}
              />
            ) : (
              /^(png|jpe?g)$/i.test(selectedFile.extension ?? "") && (
                <button
                  type="button"
                  disabled={deviceBusy || Boolean(stage)}
                  onClick={() =>
                    onPreview(selectedFile.fileId, selectedFile.displayName)
                  }
                >
                  Preview image
                </button>
              )
            )}
            {detailResult && (
              <FileDetailsContent
                summary={detailResult.summary}
                category={
                  categories.get(selectedFile.fileId) ??
                  detailResult.semanticType
                }
                tags={detailResult.tags}
                observations={detailResult.observations}
              />
            )}
            {selectedProgress?.state === "summarized" && (
              <p>{selectedProgress.summary}</p>
            )}
            {!discovering && detailResult && (
              <button
                type="button"
                disabled={
                  deviceBusy || !!stage || savingExclusion || !exclusions
                }
                onClick={() =>
                  void updateExclusion({
                    kind: "proposalFile",
                    id: selectedFile.fileId,
                    excluded: !proposalExclusions.has(selectedFile.fileId),
                  })
                }
              >
                {proposalExclusions.has(selectedFile.fileId)
                  ? "Include in proposal"
                  : "Exclude from proposal"}
              </button>
            )}
            {exclusionError && <p role="alert">{exclusionError}</p>}
            {inspectedAttempt?.state === "finished" &&
              "error" in inspectedAttempt.attempt && (
                <p role="status">
                  {failureMessage(inspectedAttempt.attempt.error.code)}
                </p>
              )}
          </>
        )}
      </dialog>
      {(openedReview || organizationIntent) && generation && (
        <div
          hidden={!review}
          ref={reviewContent}
          tabIndex={-1}
          data-flip-id="analysis-review"
        >
          <ReviewPreview
            files={files}
            organization={organization}
            request={organizationRequest}
            onOrganizationBusy={onBusy}
            progress={progress}
            intent={organizationIntent}
            onExecute={onExecute}
            onDone={onOrganizationDone}
            footerHost={footerHost}
            motionEnabled={motionEnabled}
            onRescanPlan={onRescanPlan}
            onHistoryChange={onHistoryChange}
            failedApply={failedApply}
            scope={{ scopeId: scope, listingGeneration: generation }}
            originalImages={imageMode === "original"}
            visible={review}
            resetSignal={resetSignal}
            folder={folder}
            busy={deviceBusy}
            onPreview={onPreview}
            preview={preview}
            onPreviewError={onPreviewError}
            onPreviewLoad={onPreviewLoad}
          />
        </div>
      )}
      <div
        hidden={review}
        className={discovering ? "discover-stage" : "analyze-stage"}
        ref={discoverStage}
      >
        <div
          ref={analysisVisual}
          data-flip-id="analysis-review"
          className="stage-overview"
        >
          {discovering ? (
            <DistributionBreakdown
              label="File types"
              groups={[...discoverTypes, otherType].map(({ name, tone }) => ({
                name,
                tone,
                count: groups.get(name)?.count ?? 0,
              }))}
              active={filter}
              motion={motionEnabled && !review}
              onFilter={(name) => {
                setFilter(name);
                setPage(0);
              }}
            />
          ) : (
            selection.length > 0 &&
            !review && (
              <AnalyzeSummary
                groups={rankCategories(classifications)}
                active={filter}
                filter={(name) => {
                  setFilter(name);
                  setPage(0);
                }}
                motion={motionEnabled}
                phase={phase}
                unsupported={
                  summaries.size === 0 && total > 0 && unsupported === total
                }
                total={total}
                success={success}
              />
            )
          )}
        </div>
        <FilesystemBrowser
          title="Files"
          query={query}
          onSearch={(value) => {
            setQuery(value);
            setPage(0);
          }}
          controls={
            !discovering && (
              <select
                aria-label="Filter by category"
                value={filter ?? ""}
                onChange={(event) => {
                  setFilter(event.target.value || undefined);
                  setPage(0);
                }}
              >
                <option value="">All categories</option>
                {[...groups.keys()].sort().map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </select>
            )
          }
          footer={
            !discovering &&
            visibleFiles.length > pageSize && (
              <Pagination
                count={visibleFiles.length}
                size={pageSize}
                page={pageIndex}
                onPage={setPage}
              />
            )
          }
          embedded={discovering}
        >
          {discovering ? (
            <>
              <FolderExplorer
                root={root}
                searching={Boolean(searchTerm || filter)}
                showSizes
                layout={scanView ?? files}
                animation={motionEnabled ? (scanView ?? files) : undefined}
                exclusions={
                  exclusions && {
                    files: excludedFiles,
                    explicitFiles: new Set(exclusions.files),
                    folders: new Set(exclusions.folders),
                    disabled:
                      Boolean(stage) ||
                      savingExclusion ||
                      authorizing ||
                      deviceBusy,
                    update: updateExclusion,
                  }
                }
                inspected={inspected}
                onInspect={scanning ? undefined : inspect}
              />
              {!scanning &&
                !visibleFiles.length &&
                !root.folders.length &&
                (searchTerm || filter) && (
                  <p className="collection-empty">No matching files</p>
                )}
            </>
          ) : (
            <div>
              {!discovering && (
                <div className="collection-header analysis-column-header">
                  {sortHeader("status", "Status")}
                  {sortHeader("name", "Name")}
                  {sortHeader("summary", "Summary")}
                </div>
              )}
              <ul className="browser-files">
                {currentFiles.map((file) => {
                  const id = file.fileId;
                  const outcome = progress[id];
                  const exclusion = exclusionLabel(outcome, file.extension);
                  const metadataSummary =
                    outcome?.state === "summarized"
                      ? outcome.summary
                      : undefined;
                  const result =
                    outcome?.state === "finished" && "result" in outcome.attempt
                      ? outcome.attempt.result
                      : undefined;
                  const error =
                    outcome?.state === "finished" && "error" in outcome.attempt
                      ? outcome.attempt.error
                      : undefined;
                  return (
                    <li key={id} className="browser-row">
                      {
                        <>
                          <AnalyzeStatus
                            status={
                              result || metadataSummary
                                ? "successful"
                                : error?.code === "cancelled" ||
                                    outcome?.state === "cancelled"
                                  ? "cancelled"
                                  : error
                                    ? "failed"
                                    : outcome?.state === "skipped" ||
                                        outcome?.state === "excluded"
                                      ? "skipped"
                                      : !stage
                                        ? interrupted
                                          ? "cancelled"
                                          : "skipped"
                                        : outcome?.state === "analyzing"
                                          ? "processing"
                                          : "queued"
                            }
                            label={
                              metadataSummary ? "Summary ready" : exclusion
                            }
                            motion={motionEnabled && !review}
                          />
                          <div className="analysis-file-identity">
                            <span
                              className="analysis-format"
                              data-tone={fileIconTone(file.extension)}
                            >
                              {preview?.fileId === id ? (
                                <img
                                  src={preview.url}
                                  alt=""
                                  onLoad={onPreviewLoad}
                                  onError={onPreviewError}
                                />
                              ) : (
                                <FileTypeIcon
                                  tone={fileIconTone(file.extension)}
                                />
                              )}
                            </span>
                            <div className="analysis-file-copy">
                              <button
                                className="analysis-filename"
                                aria-haspopup="dialog"
                                onClick={() => inspect(id)}
                              >
                                {file.displayName}
                              </button>
                            </div>
                          </div>
                          <div className="analysis-file-summary">
                            {(result || metadataSummary) && (
                              <AnalyzeExcerpt
                                summary={
                                  result?.summary ?? metadataSummary ?? ""
                                }
                                onInspect={() => inspect(id)}
                              />
                            )}
                            {exclusion && <small>{exclusion}</small>}
                          </div>
                        </>
                      }
                    </li>
                  );
                })}
              </ul>
              {!visibleFiles.length && <p>No matching files.</p>}
            </div>
          )}
        </FilesystemBrowser>
        <div className="collection-auxiliary">
          {discovering && !scanning && generation && !exclusions && (
            <p role="status">
              Could not load folder exclusions. Refresh the folder to try again.
            </p>
          )}
          {discovering && exclusionError && (
            <p role="alert">{exclusionError}</p>
          )}
        </div>
        {!review && footerHost && createPortal(actions, footerHost)}
      </div>
    </section>
  );
}
