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
import { summarizeAnalysis, unsupportedOutcome } from "../application/outcomes";
import type { ExecutionAction } from "../../organization/application/execution";
import type { OrganizationIntent } from "../../history/application/history";
import type { OrganizationPort } from "../../organization/application/organization";
import { createAnalysisController, needsKey } from "../application/controller";
import { projectSemanticCategories } from "../application/semantic-category";
import { Info, Layers, ArrowRight, X } from "lucide-react";
import { AnalyzeExcerpt, AnalyzeStatus } from "./AnalyzeFileRow";
import {
  FilesystemBrowser,
  DistributionBreakdown,
  FileTypeIcon,
  rowPageSize,
} from "./FilesystemBrowser";
import { fileVisualKind } from "../../../components/motion/Artwork";
import type { Failure } from "../../inference/application/contracts";
import { Flip, gsap, useGSAP } from "../../../components/motion/engine";
import {
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type {
  Discovery,
  FileId,
  ScopeId,
} from "../../discovery/application/contracts";
import type {
  Entry,
  ImageMode,
  SemanticFileAnalysis,
} from "../application/contracts";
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
      return "Meta is limiting requests. Try again shortly.";
    case "timeout":
      return "Meta did not respond in time.";
    case "persistenceUnavailable":
      return "Local persistence is unavailable. File analysis has stopped.";
    case "budgetExceeded":
      return "The session budget was reached. Go back and analyze fewer files at a time, or organize the available results.";
    case "staleSession":
    case "busy":
      return "Analysis is temporarily unavailable. Try again.";
    case "cancelled":
      return "Analysis was cancelled.";
    default:
      return "A file could not be analyzed. See file details.";
  }
}

export function FileAnalysisPanel({
  analysis,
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
  initialSelection,
  onSelectionChange,
  directories,
  generation,
  parentRunId,
  autoResume,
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
  parentRunId?: string;
  autoResume?: boolean;
  onConfigure: () => void;
  scope: ScopeId;
  files: Discovery["files"];
  initialSelection?: FileId[];
  onSelectionChange?: (selected: FileId[]) => void;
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
  const [selected, setSelection] = useState<Set<FileId>>(
    () =>
      new Set(
        initialSelection ??
          (files.length <= fileAnalysisPolicy.selection
            ? files.map(({ fileId }) => fileId)
            : []),
      ),
  );
  const selection = useMemo(
    () =>
      files
        .filter((file) => selected.has(file.fileId))
        .map((file) => file.fileId),
    [files, selected],
  );
  const discoverStage = useRef<HTMLDivElement>(null);
  const changedSelection = useRef<FileId | undefined>(undefined);
  useGSAP(
    () => {
      const id = changedSelection.current;
      changedSelection.current = undefined;
      if (!id || !discovering || !motionEnabled) return;
      const box = Array.from(
        discoverStage.current?.querySelectorAll<HTMLInputElement>(
          "[data-selection-id]",
        ) ?? [],
      ).find((input) => input.dataset.selectionId === id);
      if (box)
        gsap.from(box, { scale: 0.84, duration: 0.17, ease: "power2.out" });
    },
    {
      scope: discoverStage,
      dependencies: [selection, discovering, motionEnabled],
      revertOnUpdate: true,
    },
  );
  const [entries, setEntries] = useState<Entry[]>([]);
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
  const [cancelling, setCancelling] = useState(false);
  const analysisVisual = useRef<HTMLDivElement>(null);
  const flipState = useRef<ReturnType<typeof Flip.getState> | undefined>(
    undefined,
  );
  const [openedReview, setOpenedReview] = useState(false);
  const [organizationRequest, requestOrganization] = useState<{
    selected: FileId[];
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
  const [batch, setBatch] = useState<FileId[]>([]);
  const restoration = useRef<AbortController | undefined>(undefined);
  const [, refreshUsageView] = useState(0);
  const [hydrationPass, resumeHydration] = useState(0);
  const [restoredIds, setRestoredIds] = useState<FileId[]>([]);
  const restore = useCallback(
    (
      items: Entry[],
      results: Map<FileId, SemanticFileAnalysis>,
      receipts?: Map<FileId, string>,
    ) => {
      setEntries((previous) => {
        const incoming = new Set(items.map((item) => item.fileId));
        return [
          ...previous.filter((item) => !incoming.has(item.fileId)),
          ...items,
        ];
      });
      setProgress((previous) => {
        const next = { ...previous };
        for (const [id, result] of results) {
          const current = previous[id];
          if (
            current?.state === "finished" &&
            "result" in current.attempt &&
            current.attempt.dispatch === "dispatched"
          )
            continue;
          next[id] = {
            state: "finished",
            attempt: { dispatch: "local", result, receipt: receipts?.get(id) },
          };
        }
        return next;
      });
      setRestoredIds((previous) => [
        ...new Set([...previous, ...results.keys()]),
      ]);
    },
    [],
  );
  useEffect(() => {
    if (resetSignal.aborted) return;
    const abort = new AbortController();
    const stop = () => abort.abort();
    resetSignal.addEventListener("abort", stop, { once: true });
    restoration.current = abort;
    void controller
      .restore(scope, files, imageMode, abort.signal, restore)
      .catch(() => {
        if (!abort.signal.aborted)
          setMessage("Could not restore saved analysis.");
      });
    return () => {
      resetSignal.removeEventListener("abort", stop);
      stop();
    };
  }, [
    controller,
    files,
    hydrationPass,
    imageMode,
    resetSignal,
    restore,
    scope,
  ]);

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

  const [continuation, setContinuation] = useState<{
    eligible: FileId[];
    unavailable: number;
  }>();
  useEffect(() => {
    if (!parentRunId || !generation || !analysis.scheduler) return;
    const scheduler = analysis.scheduler;
    let attached = true;
    async function load() {
      const eligible: FileId[] = [];
      let unavailable = 0;
      let cursor: number | undefined;
      do {
        const page = await scheduler.continuation(
          scope,
          generation!,
          parentRunId!,
          cursor,
        );
        if (!attached) return;
        for (const row of page.rows) {
          if (row.fileId) eligible.push(row.fileId);
          else unavailable++;
        }
        cursor = page.next ?? undefined;
      } while (cursor !== undefined);
      setContinuation({ eligible, unavailable });
      setSelection(new Set(eligible));
    }
    void load().catch(() => {
      if (attached)
        setMessage("Could not match the previous run to this folder.");
    });
    return () => {
      attached = false;
    };
  }, [analysis.scheduler, generation, parentRunId, scope]);

  const [paidRetries, setPaidRetries] = useState(new Set<FileId>());
  const [retryPage, setRetryPage] = useState(0);

  const [keepSynced, setKeepSynced] = useState(false);

  async function analyzeSelection() {
    if (keepSynced && onRegisterSource) {
      try {
        await onRegisterSource(scope);
        onHistoryChange();
      } catch {
        setMessage(
          "Could not enable synchronization for this folder. Try again or analyze without syncing.",
        );
        return;
      }
    }
    await startAnalysis(pendingSelection, selection);
  }

  async function startAnalysis(ids = selection, cohort = ids) {
    if (parentRunId && !continuation) return;
    if (continuation) {
      const allowed = new Set(continuation.eligible);
      ids = ids.filter((id) => allowed.has(id));
    }
    if (!ids.length) {
      setBatch(cohort);
      setAnalysisFilter(undefined);
      setPage(0);
      setFailure(undefined);
      setMessage("");
      onAnalysisStarted();
      return;
    }
    restoration.current?.abort();
    await controller.start(
      {
        scope,
        generation,
        parentRunId,
        retryIds: ids.filter((id) => paidRetries.has(id)),
        ids,
        imageMode,
        budget,
        resetSignal,
      },
      {
        started() {
          setSubmittedMode(imageMode);
          onBusy(true);
          setBatch(cohort);
          onAnalysisStarted();
          setCancelling(false);
          setMessage("");
          setFailure(undefined);
          setRetryPage(0);
        },
        stage: setStage,
        usage: () => refreshUsageView((value) => value + 1),
        restored: restore,
        prepared(items) {
          const updated = new Set(items.map((item) => item.fileId));
          setEntries((previous) => [
            ...previous.filter((entry) => !updated.has(entry.fileId)),
            ...items,
          ]);
        },
        running(ids) {
          setAnalysisFilter(undefined);
          setPage(0);
          onAnalysisStarted();
          setBatch(cohort);
          setProgress((previous) => ({
            ...previous,
            ...Object.fromEntries(
              ids.map((id) => {
                const prior = previous[id];
                return [
                  id,
                  prior?.state === "finished" && "result" in prior.attempt
                    ? prior
                    : { state: "queued" },
                ];
              }),
            ),
          }));
        },
        progress: (file, value) =>
          setProgress((previous) => ({ ...previous, [file]: value })),
        progressBatch(updates) {
          setProgress((previous) => ({
            ...previous,
            ...Object.fromEntries(updates),
          }));
        },
        finished(outcome) {
          if ("failure" in outcome && outcome.failure) {
            setFailure(outcome.failure);
            setMessage(failureMessage(outcome.failure));
          } else {
            setMessage(outcome.message);
          }
        },
        idle() {
          if (!resetSignal.aborted) resumeHydration((value) => value + 1);
          setStage(undefined);
          onBusy(false);
        },
      },
    );
  }

  const resumed = useRef<string | undefined>(undefined);
  const resumeSafely = useEffectEvent((ids: FileId[]) => {
    void startAnalysis(ids, ids);
  });
  useEffect(() => {
    if (
      !autoResume ||
      !parentRunId ||
      resumed.current === parentRunId ||
      !continuation?.eligible.length ||
      deviceBusy ||
      review
    )
      return;
    resumed.current = parentRunId;
    resumeSafely(continuation.eligible);
  }, [autoResume, parentRunId, continuation, deviceBusy, review]);

  function updateSelection(ids: FileId[], checked: boolean) {
    changedSelection.current = ids.length === 1 ? ids[0] : undefined;
    const next = new Set(selected);
    for (const id of ids) {
      if (checked) next.add(id);
      else next.delete(id);
    }
    setSelection(next);
    onSelectionChange?.([...next]);
  }

  const usage = analysis.usage();
  const outcomes = batch.map((id) => progress[id]);
  const { total, unsupported, restored, success } = summarizeAnalysis(outcomes);
  const failed = outcomes.filter(
    (item) =>
      item?.state === "finished" &&
      "error" in item.attempt &&
      item.attempt.error.code !== "cancelled",
  ).length;
  const cancelled = outcomes.filter(
    (item) =>
      item?.state === "cancelled" ||
      (item?.state === "finished" &&
        "error" in item.attempt &&
        item.attempt.error.code === "cancelled"),
  ).length;
  const skipped = outcomes.filter((item) => item?.state === "skipped").length;
  const hasResults = Object.values(progress).some(
    (item) => item?.state === "finished" && "result" in item.attempt,
  );
  const canReview = hasResults && !stage && !deviceBusy;
  const running = stage === "running";
  const settled = success + failed + skipped + cancelled;
  const processing = outcomes.filter(
    (item) => item?.state === "analyzing",
  ).length;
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
  const selectedFile = files.find(({ fileId }) => fileId === inspected);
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
  const visibleAnalysisIds = [...new Set([...batch, ...restoredIds])];
  const activeBatch = new Set(visibleAnalysisIds);
  const { categories, classifications, unclassified, withCaveats } =
    projectSemanticCategories(visibleAnalysisIds, progress);
  const typeOf = (extension?: string) => {
    const suffix = extension?.toLowerCase() ?? "";
    if (/^(mp4|mov|mkv|webm|avi)$/.test(suffix))
      return { name: "Videos", tone: "video" };
    if (/^(mp3|wav|m4a|flac|ogg)$/.test(suffix))
      return { name: "Audio", tone: "audio" };
    if (/^(zip|7z|rar|tar|gz)$/.test(suffix))
      return { name: "Archives", tone: "archive" };
    const tone = fileVisualKind(extension);
    return {
      tone,
      name: {
        image: "Images",
        pdf: "PDFs",
        text: "Documents",
        data: "Spreadsheets & data",
        other: "Other",
      }[tone],
    };
  };
  const groups = new Map<
    string,
    { name: string; count: number; tone?: string }
  >();
  const stageFiles = discovering
    ? files
    : files.filter(({ fileId }) => activeBatch.has(fileId));
  for (const file of stageFiles) {
    const kind = typeOf(file.extension);
    const name = discovering ? kind.name : categories.get(file.fileId);
    if (name)
      groups.set(name, {
        name,
        count: (groups.get(name)?.count ?? 0) + 1,
        tone: discovering ? kind.tone : undefined,
      });
  }
  const summaries = new Map(
    stageFiles.flatMap(({ fileId }) => {
      if (discovering) return [];
      const value = progress[fileId];
      return value?.state === "finished" && "result" in value.attempt
        ? [[fileId, value.attempt.result.summary] as const]
        : [];
    }),
  );
  const searchTerm = query.trim().toLocaleLowerCase();
  const visibleFiles = stageFiles.filter(
    (file) =>
      [
        file.displayName,
        (file.parentPath ?? []).join("/"),
        discovering && folder,
        !discovering && summaries.get(file.fileId),
      ].some(
        (text) =>
          typeof text === "string" &&
          text.toLocaleLowerCase().includes(searchTerm),
      ) &&
      (!filter ||
        filter ===
          (discovering
            ? typeOf(file.extension).name
            : categories.get(file.fileId))),
  );
  const activeSort = discovering ? "name" : sort;
  const direction = !discovering && descending ? -1 : 1;
  visibleFiles.sort((a, b) => {
    let comparison = 0;
    switch (activeSort) {
      case "summary":
        comparison = (summaries.get(a.fileId) ?? "").localeCompare(
          summaries.get(b.fileId) ?? "",
        );
        break;
      case "status":
        comparison = (progress[a.fileId]?.state ?? "queued").localeCompare(
          progress[b.fileId]?.state ?? "queued",
        );
        break;
    }
    return (
      (comparison ||
        a.displayName.localeCompare(b.displayName) ||
        a.fileId.localeCompare(b.fileId)) * direction
    );
  });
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
  const root: ExplorerFolder = { id: "", name: folder, folders: [], files: [] };
  const descendants = new Map<string, FileId[]>();
  const locations = new Map<string, ExplorerFolder>();
  const matchingIds = discovering
    ? visibleFiles.map(({ fileId }) => fileId)
    : [];
  const allMatchingSelected =
    matchingIds.length > 0 && matchingIds.every((id) => selected.has(id));
  if (discovering) {
    const allowed = continuation ? new Set(continuation.eligible) : undefined;
    if (directories?.length) {
      const nodes = new Map<string, ExplorerFolder>();
      const parents = new Map<string, string>();
      for (const dir of directories) {
        nodes.set(
          dir.id,
          dir.parentId
            ? { id: dir.id, name: dir.name, folders: [], files: [] }
            : root,
        );
        if (dir.parentId) parents.set(dir.id, dir.parentId);
      }
      for (const [id, parent] of parents) {
        const node = nodes.get(id);
        if (node) nodes.get(parent)?.folders.push(node);
      }
      for (const file of files) {
        if (allowed && !allowed.has(file.fileId)) continue;
        let parent = file.parentId;
        for (let depth = 0; parent && depth <= 32; depth++) {
          const node = nodes.get(parent);
          if (!node) break;
          const ids = descendants.get(node.id) ?? [];
          ids.push(file.fileId);
          descendants.set(node.id, ids);
          parent = parents.get(parent);
        }
      }
      for (const file of visibleFiles) {
        const node = file.parentId ? nodes.get(file.parentId) : root;
        node?.files.push({ file, name: file.displayName });
      }
    } else {
      for (const file of files) {
        if (allowed && !allowed.has(file.fileId)) continue;
        let path = "";
        for (const part of ["", ...(file.parentPath ?? [])]) {
          if (part) path = path ? path + "/" + part : part;
          const id = path ? "current:" + path : "";
          const ids = descendants.get(id);
          if (ids) ids.push(file.fileId);
          else descendants.set(id, [file.fileId]);
        }
      }
      for (const file of visibleFiles)
        folderPath(root, locations, file.parentPath ?? []).files.push({
          file,
          name: file.displayName,
        });
    }
  }

  const pageIndex = Math.min(
    page,
    Math.max(0, Math.ceil(visibleFiles.length / pageSize) - 1),
  );
  const currentFiles = visibleFiles.slice(
    pageIndex * pageSize,
    (pageIndex + 1) * pageSize,
  );
  const retryIds = batch.filter((id) => {
    const item = progress[id];
    return (
      item &&
      (item.state === "cancelled" ||
        item.state === "skipped" ||
        (item.state === "excluded" && !unsupportedOutcome(item)) ||
        (item.state === "finished" && "error" in item.attempt))
    );
  });
  const retryRequiredIds = retryIds.filter((id) => {
    const row = progress[id];
    return (
      row?.state === "finished" &&
      "error" in row.attempt &&
      row.attempt.error.code === "retryRequired"
    );
  });
  const pendingSelection = selection.filter((id) => {
    const item = progress[id];
    return item?.state !== "finished" || !("result" in item.attempt);
  });
  const resumableSelection = pendingSelection.filter((id) => {
    const item = progress[id];
    return !item || item.state === "skipped" || item.state === "queued";
  });
  const selectedCached = selection.filter((id) => {
    const item = progress[id];
    return (
      item?.state === "finished" &&
      "result" in item.attempt &&
      item.attempt.dispatch === "local"
    );
  }).length;
  const configure = !stage && needsKey(failure);
  const budgetReached = !stage && failure === "budgetExceeded";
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
      if (!motionEnabled || discovering || review || !actionGroup.current)
        return;
      gsap.from(".analysis-primary-action", {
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
  useGSAP(
    () => {
      if (!motionEnabled || !discovering || review) return;
      gsap.from(".browser-row", {
        opacity: 0,
        y: 4,
        stagger: { amount: 0.15 },
        duration: 0.22,
        ease: "power2.out",
        clearProps: "transform,opacity",
      });
    },
    {
      scope: discoverStage,
      dependencies: [files, discovering, review, motionEnabled],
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
      {!stage && (discovering || canReview) && (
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
      <div className="analysis-actions" hidden={!stage}>
        {stage && (
          <button
            className="footer-back"
            disabled={cancelling}
            onClick={() => {
              setCancelling(true);
              controller.cancel();
              setMessage("Cancelling…");
            }}
          >
            {running ? "Cancel analysis" : "Cancel"}
          </button>
        )}
      </div>
      {!budgetReached &&
        (discovering
          ? message || (stage && !running)
          : cancelling || configure || (!running && !success && message)) && (
          <p
            className={
              configure ? "analysis-notice recovery" : "analysis-notice"
            }
            role="status"
          >
            {message ||
              (stage === "checking"
                ? "Preparing selected files…"
                : "Authorizing submission…")}
          </p>
        )}
      {configure && (
        <div className="recovery-actions">
          <button className="primary" onClick={onConfigure}>
            Configure API key
          </button>
          <button
            onClick={() =>
              void startAnalysis(retryIds.length ? retryIds : selection)
            }
            disabled={deviceBusy || (!retryIds.length && !selection.length)}
          >
            Try again
          </button>
        </div>
      )}
      {parentRunId && continuation && (
        <p role="status">
          {continuation.eligible.length} matching files ·{" "}
          {continuation.unavailable} changed or missing
        </p>
      )}
      {canReview && !discovering && (
        <button
          className={
            configure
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
            requestOrganization({ selected: [...selection] });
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
              {onRegisterSource && (
                <label>
                  <input
                    type="checkbox"
                    checked={keepSynced}
                    onChange={(event) => setKeepSynced(event.target.checked)}
                  />
                  Keep this folder synced with Library
                </label>
              )}
              <button
                className="primary"
                disabled={deviceBusy || !selection.length}
                onClick={() => void analyzeSelection()}
              >
                Analyze <span aria-hidden="true">→</span>
              </button>
            </div>
          )}
          {!discovering &&
            batch.length > 0 &&
            retryIds.length > 0 &&
            !configure &&
            !budgetReached && (
              <button
                className={canReview ? undefined : "primary"}
                disabled={deviceBusy}
                onClick={() => void startAnalysis(retryIds)}
              >
                Retry remaining files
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
        onClose={() => chargesTrigger.current?.focus()}
      >
        <h2 id="ai-charges-title">AI charges</h2>
        <p>
          {discovering
            ? "Supported files are processed by Meta Model API."
            : "Selected eligible summaries, permitted filename cues, and folder labels are sent to Meta Model API to generate proposals."}{" "}
          Charges may apply.
        </p>
        <p>
          Estimated session cost <b>{displayMoney(usage.estimated)}</b>
        </p>
        {!discovering &&
          (restored > 0 ||
            unsupported > 0 ||
            failed > 0 ||
            skipped > 0 ||
            cancelled > 0 ||
            unclassified > 0 ||
            withCaveats > 0 ||
            processing > 0) && (
            <ul className="analysis-outcomes">
              {restored > 0 && <li>{restored} restored</li>}
              {unsupported > 0 && <li>{unsupported} unsupported</li>}
              {failed > 0 && <li>{failed} failed</li>}
              {skipped > 0 && <li>{skipped} skipped</li>}
              {cancelled > 0 && <li>{cancelled} cancelled</li>}
              {unclassified > 0 && <li>{unclassified} unclassified</li>}
              {withCaveats > 0 && <li>{withCaveats} with analysis caveats</li>}
            </ul>
          )}
        {onRegisterSource && (
          <p>
            Syncing a folder sends supported new and changed files from the
            entire folder to Ember while Movroot is open.
          </p>
        )}
        <p>
          {selection.length - pendingSelection.length} selected files with
          results ({selectedCached} restored) · {pendingSelection.length}{" "}
          selected without results
        </p>
        {pendingSelection.length > 0 && (
          <p>
            Estimated processing if all remaining selected files need analysis{" "}
            {displayMoney(pendingSelection.length * 350_000)}.
          </p>
        )}
        {onBudgetChange && (
          <label>
            Analysis allowance{" "}
            <select
              value={budget}
              disabled={Boolean(stage)}
              onChange={(event) => onBudgetChange(Number(event.target.value))}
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
          <FileTypeIcon tone={typeOf(selectedFile?.extension).tone} />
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
              groups={[...groups.values()]}
              active={filter}
              motion={motionEnabled && !review}
              onFilter={(name) => {
                setFilter(name);
                setPage(0);
              }}
            />
          ) : (
            visibleAnalysisIds.length > 0 &&
            !review && (
              <AnalyzeSummary
                groups={rankCategories(classifications)}
                active={filter}
                filter={(name) => {
                  setFilter(name);
                  setPage(0);
                }}
                motion={motionEnabled}
                phase={
                  stage
                    ? "running"
                    : !total
                      ? "unsupported"
                      : success === total
                        ? restored === success
                          ? "restored"
                          : "complete"
                        : success
                          ? "partial"
                          : cancelled
                            ? "cancelled"
                            : "failed"
                }
                settled={settled}
                total={total}
                success={success}
              />
            )
          )}
        </div>
        {budgetReached && (
          <div className="workflow-notice" data-severity="warning">
            <p role="status">{message}</p>
            <button
              type="button"
              onClick={() => chargesDialog.current?.showModal()}
            >
              Change allowance
            </button>
            <button
              type="button"
              disabled={deviceBusy || !resumableSelection.length}
              onClick={() => void startAnalysis(resumableSelection, selection)}
            >
              Resume analysis
            </button>
          </div>
        )}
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
            visibleFiles.length || root.folders.length ? (
              <FolderExplorer
                root={root}
                searching={Boolean(searchTerm || filter)}
                selection={{
                  selected,
                  descendants,
                  disabled:
                    Boolean(stage) || deviceBusy || Boolean(continuation),
                  update: updateSelection,
                }}
                inspected={inspected}
                onInspect={inspect}
                header={
                  <div className="explorer-header">
                    <input
                      type="checkbox"
                      id="select-matching-files"
                      checked={allMatchingSelected}
                      ref={(box) => {
                        if (box)
                          box.indeterminate =
                            matchingIds.some((id) => selected.has(id)) &&
                            !allMatchingSelected;
                      }}
                      disabled={
                        Boolean(stage) || deviceBusy || Boolean(continuation)
                      }
                      onChange={(event) =>
                        updateSelection(
                          matchingIds,
                          event.currentTarget.checked,
                        )
                      }
                    />
                    <label htmlFor="select-matching-files">
                      Select matching files
                    </label>
                  </div>
                }
              />
            ) : (
              <p className="collection-empty">No matching files</p>
            )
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
                  const result =
                    outcome?.state === "finished" && "result" in outcome.attempt
                      ? outcome.attempt.result
                      : undefined;
                  const error =
                    outcome?.state === "finished" && "error" in outcome.attempt
                      ? outcome.attempt.error
                      : undefined;
                  const entry = entries.find((item) => item.fileId === id);
                  return (
                    <li key={id} className="browser-row">
                      {
                        <>
                          <AnalyzeStatus
                            status={
                              result
                                ? "successful"
                                : error?.code === "cancelled" ||
                                    outcome?.state === "cancelled"
                                  ? "cancelled"
                                  : error
                                    ? "failed"
                                    : outcome?.state === "skipped" ||
                                        outcome?.state === "excluded" ||
                                        entry?.status === "excluded"
                                      ? "skipped"
                                      : outcome?.state === "analyzing"
                                        ? "processing"
                                        : "queued"
                            }
                            motion={motionEnabled && !review}
                          />
                          <div className="analysis-file-identity">
                            <span
                              className="analysis-format"
                              data-tone={typeOf(file.extension).tone}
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
                                  tone={typeOf(file.extension).tone}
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
                            {result && (
                              <AnalyzeExcerpt
                                summary={result.summary}
                                onInspect={() => inspect(id)}
                              />
                            )}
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
          {discovering && !stage && (
            <div className="selection-actions">
              <span>
                {selected.size.toLocaleString()} selected
                {visibleFiles.length !== files.length &&
                  (() => {
                    const hidden =
                      selected.size -
                      visibleFiles.filter(({ fileId }) => selected.has(fileId))
                        .length;
                    return hidden > 0
                      ? ` · ${hidden.toLocaleString()} outside this filter`
                      : "";
                  })()}
              </span>
            </div>
          )}
          {!stage && retryRequiredIds.length > 0 && (
            <details>
              <summary>Choose previously sent files to retry</summary>
              {retryRequiredIds
                .slice(retryPage * 80, (retryPage + 1) * 80)
                .map((id) => (
                  <label key={id}>
                    <input
                      type="checkbox"
                      checked={paidRetries.has(id)}
                      onChange={(event) => {
                        const checked = event.currentTarget.checked;
                        setPaidRetries((previous) => {
                          const next = new Set(previous);
                          if (checked) next.add(id);
                          else next.delete(id);
                          return next;
                        });
                      }}
                    />
                    {files.find((file) => file.fileId === id)?.displayName}
                  </label>
                ))}
              {retryRequiredIds.length > 80 && (
                <nav aria-label="Paid retry pages">
                  <button
                    type="button"
                    disabled={retryPage === 0}
                    onClick={() => setRetryPage(retryPage - 1)}
                  >
                    Previous
                  </button>
                  <span>Page {retryPage + 1}</span>
                  <button
                    type="button"
                    disabled={(retryPage + 1) * 80 >= retryRequiredIds.length}
                    onClick={() => setRetryPage(retryPage + 1)}
                  >
                    Next
                  </button>
                </nav>
              )}
              <button
                type="button"
                disabled={!paidRetries.size || deviceBusy}
                onClick={() => void startAnalysis([...paidRetries])}
              >
                Review paid retries
              </button>
            </details>
          )}
        </div>
        {!review && footerHost && createPortal(actions, footerHost)}
      </div>
    </section>
  );
}
