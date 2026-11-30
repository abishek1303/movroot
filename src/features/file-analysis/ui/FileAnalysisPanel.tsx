import { summarizeAnalysis, unsupportedOutcome } from "../application/outcomes";
import type { ExecutionAction } from "../../organization/application/execution";
import type { OrganizationIntent } from "../../history/application/history";
import type { OrganizationPort } from "../../organization/application/organization";
import { createAnalysisController, needsKey } from "../application/controller";
import { projectSemanticCategories } from "../application/semantic-category";
import { Info, Layers, ArrowRight } from "lucide-react";
import { AnalyzeSummary, rankCategories } from "./AnalyzeSummary";
import { AnalyzeStatus, AnalyzeExcerpt } from "./AnalyzeFileRow";
import { createPortal } from "react-dom";
import { DiscoverPopover } from "../../discovery/ui/DiscoverPopover";
import {
  DistributionBreakdown,
  FilesystemBrowser,
  fileSize,
  FileTypeIcon,
  rowPageSize,
} from "./FilesystemBrowser";
import { fileVisualKind } from "../../../components/motion/Artwork";
import type { Failure } from "../../inference/application/contracts";
import { Flip, gsap, useGSAP } from "../../../components/motion/engine";
import {
  useCallback,
  useEffect,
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
import { formatMismatch, suggestedName } from "../application/contracts";
import type {
  Entry,
  ImageMode,
  SemanticFileAnalysis,
} from "../application/contracts";
import { ReviewPreview } from "./ReviewPreview";
import { fileAnalysisPolicy } from "../application/run";
import type { FileAnalysis, FileProgress } from "../application/run";

const imageSubmissionKey = "movroot.analysis.image-submission.v1";

function loadImageMode(): ImageMode {
  try {
    if (window.localStorage.getItem(imageSubmissionKey) === "original")
      return "original";
  } catch {
    // Unavailable storage uses the more private default.
  }
  return "prepared";
}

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

function description(entry: Entry) {
  if (entry.status === "excluded") {
    return (
      (
        {
          pdfEncrypted: "Encrypted PDFs are unsupported.",
          unsupportedResource: "Unsupported file format or structure.",
          limitExceeded: "File exceeds preparation limits.",
          decodeFailed: "Malformed content or unsupported encoding.",
          resourceChanged: "File changed. Refresh the listing and check again.",
        } as Record<string, string>
      )[entry.error] ?? `Excluded (${entry.error}).`
    );
  }
  const coverage = entry.coverage;
  if (coverage.kind === "original") {
    const detail = coverage.dimensions
      ? coverage.dimensions.join(" × ")
      : "PDF page coverage is uncertain";
    return `Original ${entry.format.toUpperCase()} · all ${coverage.sourceBytes} source bytes · ${detail} · embedded metadata and hidden content included${formatMismatch(entry) ? " · extension differs from detected format" : ""}`;
  }
  const detail =
    coverage.kind === "text"
      ? `${coverage.sourceBytes === coverage.coveredBytes ? "Full text" : "Text excerpt"} · ${coverage.coveredBytes} of ${coverage.sourceBytes} source bytes · ${coverage.transmittedBytes} normalized bytes${coverage.bomRemoved ? " · BOM removed" : ""}${coverage.lineEndingsNormalized ? " · line endings normalized" : ""}`
      : `Full frame · ${coverage.original.join(" × ")} → ${coverage.transmitted.join(" × ")} · re-encoded${coverage.resized ? " and resized" : ""}${coverage.orientationApplied ? " · orientation applied" : ""} · ${coverage.sourceBytes} source bytes → ${coverage.transmittedBytes} prepared bytes`;
  return `${entry.format.toUpperCase()} · ${detail}${formatMismatch(entry) ? " · extension differs from detected format" : ""}`;
}

function ModelText({
  text,
  preview = text,
  limit = 240,
}: {
  text: string;
  preview?: string;
  limit?: number;
}) {
  const characters = Array.from(preview);
  const shortened = characters.length > limit;
  if (!shortened && preview === text) return text;
  const excerpt = shortened
    ? `${characters
        .slice(0, limit - 1)
        .join("")
        .trimEnd()}…`
    : preview;
  return (
    <details>
      <summary>{excerpt} (show full)</summary>
      <p>{text}</p>
    </details>
  );
}

function ModelList({
  values,
  count,
  separator,
}: {
  values: string[];
  count: number;
  separator: string;
}) {
  return (
    <ModelText
      text={values.join(separator)}
      preview={values.slice(0, count).join(separator)}
    />
  );
}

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
      return "The provider request limit has been reached.";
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
  actionHost,
  analysis,
  organization,
  organizationIntent,
  onExecute,
  onConfigure,
  scope,
  files,
  generation,
  parentRunId,
  deviceBusy,
  review,
  onReview,
  onBusy,
  resetSignal,
  motionEnabled,
  onAnalysisStarted,
  discovering,
  onDiscover,
  folder,
  onPreview,
  preview,
  onPreviewError,
  onPreviewLoad,
}: {
  actionHost: HTMLDivElement | null;
  analysis: FileAnalysis;
  organization: OrganizationPort;
  organizationIntent?: OrganizationIntent;
  onExecute?: (action: ExecutionAction) => Promise<void>;
  generation?: string;
  parentRunId?: string;
  onConfigure: () => void;
  scope: ScopeId;
  files: Discovery["files"];
  deviceBusy: boolean;
  review: boolean;
  onReview: (review: boolean) => void;
  onBusy: (busy: boolean) => void;
  resetSignal: AbortSignal;
  motionEnabled: boolean;
  onAnalysisStarted: () => void;
  discovering: boolean;
  onDiscover: () => void;
  folder: string;
  onPreview: (id: FileId, name: string) => void;
  preview?: { url: string; fileId: FileId };
  onPreviewError: () => void;
  onPreviewLoad: () => void;
}) {
  const [selected, setSelection] = useState<Set<FileId>>(
    () =>
      new Set(
        files.length <= fileAnalysisPolicy.selection
          ? files.map(({ fileId }) => fileId)
          : [],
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
  const [stage, setStage] = useState<"checking" | "authorizing" | "running">();
  const [failure, setFailure] = useState<Failure["code"]>();
  const [cancelledRun, setCancelledRun] = useState(false);
  const [message, setMessage] = useState("");
  const [imageMode, setImageMode] = useState(loadImageMode);
  const [budget, setBudget] = useState(fileAnalysisPolicy.defaultBudget);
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

  async function startAnalysis(ids = selection, cohort = ids) {
    if (parentRunId && !continuation) return;
    if (continuation) {
      const allowed = new Set(continuation.eligible);
      ids = ids.filter((id) => allowed.has(id));
    }
    if (!ids.length) {
      setBatch(cohort);
      setFilter(undefined);
      setPage(0);
      setFailure(undefined);
      setMessage("");
      setCancelledRun(false);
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
          onBusy(true);
          setCancelling(false);
          setMessage("");
          setFailure(undefined);
          setCancelledRun(false);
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
          setFilter(undefined);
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
        finished(outcome) {
          if ("failure" in outcome && outcome.failure) {
            setFailure(outcome.failure);
            setMessage(failureMessage(outcome.failure));
          } else {
            setMessage(outcome.message);
          }
          setCancelledRun(outcome.cancelled);
        },
        idle() {
          if (!resetSignal.aborted) resumeHydration((value) => value + 1);
          setStage(undefined);
          onBusy(false);
        },
      },
    );
  }

  function toggle(file: FileId) {
    changedSelection.current = file;
    setSelection((previous) => {
      const next = new Set(previous);
      if (!next.delete(file)) next.add(file);
      return next;
    });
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
  const [filter, setFilter] = useState<string>();
  const [sort, setSort] = useState("listing");
  const [page, setPage] = useState(0);
  const [inspected, setInspected] = useState<FileId>();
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

  useGSAP(
    () => {
      if (!motionEnabled || discovering || review) return;
      if (inspected)
        gsap.from(".browser-inspection", { y: -4, opacity: 0, duration: 0.2 });
      if (preview)
        gsap.from(".analysis-format img", {
          opacity: 0,
          scale: 0.92,
          duration: 0.22,
        });
    },
    {
      scope: discoverStage,
      dependencies: [inspected, preview, motionEnabled, discovering, review],
      revertOnUpdate: true,
    },
  );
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
  const visibleFiles = stageFiles.filter(
    (file) =>
      file.displayName
        .toLocaleLowerCase()
        .includes(query.trim().toLocaleLowerCase()) &&
      (!filter ||
        filter ===
          (discovering
            ? typeOf(file.extension).name
            : categories.get(file.fileId))),
  );
  if (sort === "name")
    visibleFiles.sort((a, b) => a.displayName.localeCompare(b.displayName));
  if (sort === "size")
    visibleFiles.sort((a, b) => (b.sizeBytes ?? -1) - (a.sizeBytes ?? -1));
  const knownSizes = files.filter((file) => file.sizeBytes !== undefined);
  const aggregate = knownSizes.reduce(
    (sum, file) => sum + (file.sizeBytes ?? 0),
    0,
  );
  const [expanded, setExpanded] = useState(true);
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
  const configure = !stage && needsKey(failure);
  const phase = running
    ? "running"
    : cancelledRun || cancelled
      ? "cancelled"
      : success === total
        ? total === 0
          ? "unsupported"
          : restored === success
            ? "restored"
            : "complete"
        : success
          ? "partial"
          : "failed";
  const ranked = rankCategories(classifications);
  const usageDetails = (
    <details className="usage-details">
      <summary>
        Session usage and estimates{" "}
        <span>
          Est. cost <b>{displayMoney(usage.estimated)}</b>
        </span>
      </summary>
      <p>
        File analysis session · {usage.input} input / {usage.output} output
        tokens · {usage.cached} cached · {usage.reasoning} reasoning ·{" "}
        {usage.upperEstimate ? "includes upper estimates" : "estimated"}{" "}
        {money(usage.estimated)}.
      </p>
      <p>
        Provisional reserves {money(usage.reserved + usage.inFlight)} ·{" "}
        {usage.unresolved} unreconciled sends · {usage.ambiguous} ambiguous
        attempts. The threshold is a local control and provider charges can
        differ.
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
  const actions = (
    <div
      className={
        discovering ? "discover-actions" : "discover-actions analyze-actions"
      }
      ref={actionGroup}
    >
      {!discovering && (
        <DiscoverPopover
          label="Analysis information"
          icon={<Info aria-hidden="true" />}
          motion={motionEnabled}
          above
        >
          <strong>Analysis information</strong>
          <p>
            Estimated session cost <b>{displayMoney(usage.estimated)}</b>
          </p>
          <ul className="analysis-outcomes">
            <li>{restored} restored</li>
            <li>{success - restored} newly analyzed</li>
            <li>{unsupported} unsupported</li>
            <li>{failed} failed</li>
            <li>{skipped} skipped</li>
            <li>{cancelled} cancelled</li>
            {unclassified > 0 && <li>{unclassified} unclassified</li>}
            {withCaveats > 0 && <li>{withCaveats} with analysis caveats</li>}
            {running && (
              <li>
                {processing} processing · {batch.length - settled - processing}{" "}
                queued
              </li>
            )}
          </ul>
          {message && <p>{message}</p>}
          {usageDetails}
          {!stage && (
            <button
              type="button"
              data-dismiss-popover
              onClick={() => {
                setFilter(undefined);
                setPage(0);
                onDiscover();
              }}
            >
              Back to Discover
            </button>
          )}
        </DiscoverPopover>
      )}
      <div className="analysis-actions" hidden={!stage}>
        {stage && (
          <button
            className={discovering ? undefined : "analysis-primary-action"}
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
      {(discovering
        ? message || (stage && !running)
        : cancelling || configure || (!running && !success && message)) && (
        <p
          className={configure ? "analysis-notice recovery" : "analysis-notice"}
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
      {discovering && files.length > 5 && !stage && (
        <button
          type="button"
          disabled={deviceBusy}
          onClick={() =>
            setSelection(
              new Set(
                selected.size ===
                  (continuation?.eligible.length ?? files.length)
                  ? []
                  : (continuation?.eligible ??
                      files.map(({ fileId }) => fileId)),
              ),
            )
          }
        >
          {selected.size === (continuation?.eligible.length ?? files.length)
            ? "Clear selection"
            : "Select all"}
        </button>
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
      {canReview && (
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
                disabled={deviceBusy || !selection.length}
                onClick={() => void startAnalysis(pendingSelection, selection)}
              >
                <svg viewBox="0 0 24 24" aria-hidden="true">
                  <path d="M12 2c0 6-4 10-10 10 6 0 10 4 10 10 0-6 4-10 10-10-6 0-10-4-10-10Z" />
                </svg>
                Analyze <span aria-hidden="true">→</span>
              </button>
            </div>
          )}
          {!discovering &&
            batch.length > 0 &&
            retryIds.length > 0 &&
            !configure && (
              <button
                className={canReview ? undefined : "primary"}
                disabled={deviceBusy}
                onClick={() => void startAnalysis(retryIds)}
              >
                Retry remaining files
              </button>
            )}
          {discovering && (
            <DiscoverPopover
              label="Analysis options"
              motion={motionEnabled}
              above
              icon={
                <svg aria-hidden="true" viewBox="0 0 24 24">
                  <path d="M3 7h7m4 0h7M3 17h12m4 0h2M14 7a2 2 0 1 0-4 0 2 2 0 0 0 4 0Zm5 10a2 2 0 1 0-4 0 2 2 0 0 0 4 0Z" />
                </svg>
              }
            >
              <>
                <strong>Analysis options</strong>
                <fieldset
                  disabled={Boolean(stage) || deviceBusy}
                  aria-label="Files and budget"
                >
                  <label className="budget-control">
                    Session budget
                    <select
                      value={budget}
                      onChange={(event) =>
                        setBudget(Number(event.target.value))
                      }
                    >
                      {fileAnalysisPolicy.budgets.map((limit) => (
                        <option key={limit} value={limit}>
                          {displayMoney(limit)}
                        </option>
                      ))}
                    </select>
                  </label>
                  <label>
                    <input
                      type="checkbox"
                      checked={imageMode === "original"}
                      onChange={(event) => {
                        const mode = event.target.checked
                          ? "original"
                          : "prepared";
                        const imageIds = new Set(
                          entries
                            .filter(
                              (entry) =>
                                entry.status === "ready" &&
                                (entry.format === "png" ||
                                  entry.format === "jpeg"),
                            )
                            .map((entry) => entry.fileId),
                        );
                        setEntries((previous) =>
                          previous.filter(
                            (entry) => !imageIds.has(entry.fileId),
                          ),
                        );
                        setProgress((previous) => {
                          const next = { ...previous };
                          for (const id of imageIds) delete next[id];
                          return next;
                        });
                        setRestoredIds((previous) =>
                          previous.filter((id) => !imageIds.has(id)),
                        );
                        setImageMode(mode);
                        try {
                          window.localStorage.setItem(imageSubmissionKey, mode);
                        } catch {
                          // The current folder can still use the chosen mode.
                        }
                      }}
                    />
                    Send original images with embedded metadata
                  </label>
                </fieldset>
                <details>
                  <summary>What Analyze sends</summary>
                  <p>
                    Analyze authorizes Movroot to send selected, supported file
                    content to Meta Model API. Processing may incur charges.
                    Folder discovery stays on this device.
                  </p>
                  <ul>
                    <li>
                      Images are re-encoded by default to remove embedded
                      metadata.
                    </li>
                    <li>
                      Text is normalized and may be limited to an excerpt.
                    </li>
                    <li>
                      Original images and PDFs can include embedded metadata or
                      hidden content.
                    </li>
                  </ul>
                  {entries.length > 0 && (
                    <>
                      <p>Most recent preparation for each file</p>
                      <ul>
                        {entries.map((entry) => (
                          <li key={entry.fileId}>
                            <strong>{entry.name}</strong> · {description(entry)}
                          </li>
                        ))}
                      </ul>
                    </>
                  )}
                </details>
                {usageDetails}
              </>
            </DiscoverPopover>
          )}
        </div>
      )}
    </div>
  );

  return (
    <section aria-label="Semantic file analysis">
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
            progress={progress}
            intent={organizationIntent}
            onExecute={onExecute}
            scope={{ scopeId: scope, listingGeneration: generation }}
            originalImages={imageMode === "original"}
            visible={review}
            onBack={() => onReview(false)}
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
          {discovering && (
            <div className="stage-count">
              <strong>{files.length.toLocaleString()}</strong>{" "}
              {files.length === 1 ? "file" : "files"} discovered
              {knownSizes.length > 0 && (
                <small>
                  {fileSize(aggregate)}
                  {knownSizes.length === files.length
                    ? " total"
                    : " of known file sizes"}
                </small>
              )}
            </div>
          )}
          {discovering ? (
            <DistributionBreakdown
              label="File types"
              groups={[...groups.values()]}
              compact
              active={filter}
              motion={motionEnabled && !review}
              onFilter={(value) => {
                setPage(0);
                setFilter(value);
              }}
            />
          ) : (
            batch.length > 0 &&
            !review && (
              <AnalyzeSummary
                groups={ranked}
                active={filter}
                filter={(value) => {
                  setPage(0);
                  setFilter(value);
                }}
                motion={motionEnabled}
                phase={phase}
                settled={settled}
                total={total}
                success={success}
                outcomes={`${restored} restored · ${success - restored} newly analyzed · ${unsupported} unsupported · ${Math.max(0, total - success)} unresolved`}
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
          compact={{
            motion: motionEnabled,
            filtered: Boolean(filter),
            sorted: sort !== "listing",
            filter: (
              <select
                aria-label={
                  discovering ? "Filter by file type" : "Filter by category"
                }
                value={filter ?? ""}
                onChange={(event) => {
                  setFilter(event.target.value || undefined);
                  setPage(0);
                }}
              >
                <option value="">
                  {discovering ? "All file types" : "All categories"}
                </option>
                {[...groups.keys()].sort().map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </select>
            ),
          }}
          controls={
            <select
              aria-label="Sort files"
              value={sort}
              onChange={(event) => {
                setSort(event.target.value);
                setPage(0);
              }}
            >
              <option value="listing">Listing order</option>
              <option value="name">Name</option>
              <option value="size">Size</option>
            </select>
          }
          footer={
            ((discovering && Boolean(filter || query.trim())) ||
              visibleFiles.length > rowPageSize) && (
              <>
                <span>{visibleFiles.length} items</span>
                {visibleFiles.length > rowPageSize && (
                  <div>
                    <button disabled={!page} onClick={() => setPage(page - 1)}>
                      Previous
                    </button>{" "}
                    <button
                      disabled={(page + 1) * rowPageSize >= visibleFiles.length}
                      onClick={() => setPage(page + 1)}
                    >
                      Next
                    </button>
                  </div>
                )}
              </>
            )
          }
        >
          <details
            open={!discovering || expanded}
            onToggle={
              discovering
                ? (event) => setExpanded(event.currentTarget.open)
                : undefined
            }
          >
            <summary>{folder}</summary>
            <ul className="browser-files">
              {visibleFiles
                .slice(page * rowPageSize, (page + 1) * rowPageSize)
                .map((file) => {
                  const id = file.fileId;
                  const outcome = progress[id];
                  const result =
                    outcome?.state === "finished" && "result" in outcome.attempt
                      ? ((inspected === id ? inspectedDetail : undefined) ??
                        outcome.attempt.result)
                      : undefined;
                  const error =
                    outcome?.state === "finished" && "error" in outcome.attempt
                      ? outcome.attempt.error
                      : undefined;
                  const entry = entries.find((item) => item.fileId === id);
                  const state = result
                    ? "Analyzed"
                    : error
                      ? error.code === "cancelled"
                        ? "Cancelled"
                        : "Failed"
                      : entry?.status === "excluded"
                        ? "Excluded"
                        : outcome?.state === "analyzing"
                          ? "Analyzing…"
                          : outcome?.state === "queued"
                            ? "Queued"
                            : outcome?.state === "skipped"
                              ? "Skipped"
                              : outcome?.state === "cancelled"
                                ? "Cancelled"
                                : stage === "checking" && selected.has(id)
                                  ? "Preparing…"
                                  : "Eligibility checked at preparation";
                  return (
                    <li key={id} className="browser-row">
                      {discovering && (
                        <input
                          aria-label={`Select ${file.displayName}`}
                          data-selection-id={id}
                          type="checkbox"
                          checked={selected.has(id)}
                          disabled={Boolean(stage) || deviceBusy}
                          onChange={() => toggle(id)}
                        />
                      )}
                      {discovering ? (
                        <>
                          <button
                            className="browser-file"
                            aria-pressed={inspected === id}
                            onClick={() =>
                              setInspected(inspected === id ? undefined : id)
                            }
                          >
                            <FileTypeIcon tone={typeOf(file.extension).tone} />
                            <span>{file.displayName}</span>
                          </button>
                          {file.sizeBytes !== undefined && (
                            <span>{fileSize(file.sizeBytes)}</span>
                          )}
                          <small>
                            {entry?.status === "excluded" ? "Excluded" : ""}
                          </small>
                        </>
                      ) : (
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
                                    : outcome?.state === "skipped"
                                      ? "skipped"
                                      : outcome?.state === "analyzing"
                                        ? "processing"
                                        : "queued"
                            }
                            motion={motionEnabled && !review}
                          />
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
                              aria-expanded={inspected === id}
                              onClick={() =>
                                setInspected(inspected === id ? undefined : id)
                              }
                            >
                              {file.displayName}
                            </button>
                            {result && (
                              <AnalyzeExcerpt
                                summary={result.summary}
                                expanded={inspected === id}
                                onInspect={() =>
                                  setInspected(
                                    inspected === id ? undefined : id,
                                  )
                                }
                              />
                            )}
                          </div>
                        </>
                      )}
                      {inspected === id && (
                        <div className="browser-inspection">
                          {!discovering && result && <p>{result.summary}</p>}
                          <p>
                            {error
                              ? failureMessage(error.code)
                              : entry
                                ? description(entry)
                                : state}
                          </p>
                          {result && (
                            <p>
                              {[
                                result.semanticType,
                                result.likelyPurpose,
                                ...result.uncertainty,
                              ]
                                .filter(Boolean)
                                .join(" · ")}
                            </p>
                          )}
                          {/^(png|jpe?g)$/i.test(file.extension ?? "") && (
                            <button
                              disabled={deviceBusy || Boolean(stage)}
                              onClick={() => onPreview(id, file.displayName)}
                            >
                              Preview image
                            </button>
                          )}
                          {preview?.fileId === id && (
                            <img
                              src={preview.url}
                              alt={file.displayName}
                              onLoad={onPreviewLoad}
                              onError={onPreviewError}
                            />
                          )}
                        </div>
                      )}
                    </li>
                  );
                })}
            </ul>
            {!visibleFiles.length && <p>No matching files.</p>}
          </details>
        </FilesystemBrowser>
        {!review && (actionHost ? createPortal(actions, actionHost) : actions)}
        {entries.some((entry) => entry.fileId === inspected) && (
          <details className="analysis-details">
            <summary>File details and submission coverage</summary>
            <ul>
              {entries
                .filter((entry) => entry.fileId === inspected)
                .map((entry) => {
                  const current = progress[entry.fileId];
                  const attempt =
                    current?.state === "finished" ? current.attempt : undefined;
                  const value =
                    attempt && "result" in attempt
                      ? (inspectedDetail ?? attempt.result)
                      : undefined;
                  const proposal =
                    value && entry.status === "ready"
                      ? suggestedName(value.suggestedStem, entry)
                      : null;
                  const error =
                    attempt && "error" in attempt ? attempt.error : undefined;
                  const usage = attempt?.metrics?.usage;
                  const cost = attempt?.metrics?.cost;
                  return (
                    <li key={entry.fileId}>
                      <strong>{entry.name}</strong>
                      <p>
                        {entry.status === "ready" && (
                          <strong>Submission coverage · </strong>
                        )}
                        {description(entry)}
                      </p>
                      {current && (
                        <p>
                          {current.state === "finished"
                            ? error
                              ? failureMessage(error.code)
                              : "Complete"
                            : current.state}
                        </p>
                      )}
                      {value && entry.status === "ready" && (
                        <>
                          <h3>Model interpretation</h3>
                          <p>
                            Use the submission coverage above for what was sent.
                            Model descriptions of coverage can be mistaken.
                          </p>
                          <ModelText text={value.summary} />
                          <dl>
                            <dt>Presentation</dt>
                            <dd>{value.presentation}</dd>
                            <dt>Semantic content</dt>
                            <dd>
                              {
                                <ModelText
                                  text={value.semanticType}
                                  limit={60}
                                />
                              }
                            </dd>
                            {value.observations.length > 0 && (
                              <>
                                <dt>Observations</dt>
                                <dd>
                                  <ModelList
                                    values={value.observations}
                                    count={3}
                                    separator=" · "
                                  />
                                </dd>
                              </>
                            )}
                            {value.topic && (
                              <>
                                <dt>Inferred topic</dt>
                                <dd>
                                  {<ModelText text={value.topic} limit={80} />}
                                </dd>
                              </>
                            )}
                            {value.likelyPurpose && (
                              <>
                                <dt>Likely purpose</dt>
                                <dd>
                                  {
                                    <ModelText
                                      text={value.likelyPurpose}
                                      limit={100}
                                    />
                                  }
                                </dd>
                              </>
                            )}
                            {value.tags.length > 0 && (
                              <>
                                <dt>Tags</dt>
                                <dd>
                                  <ModelList
                                    values={value.tags}
                                    count={5}
                                    separator=", "
                                  />
                                </dd>
                              </>
                            )}
                            {value.entities.length > 0 && (
                              <>
                                <dt>Entities</dt>
                                <dd>
                                  <ModelList
                                    values={value.entities}
                                    count={4}
                                    separator=", "
                                  />
                                </dd>
                              </>
                            )}
                            {proposal && (
                              <>
                                <dt>Proposed filename</dt>
                                <dd>{proposal}</dd>
                              </>
                            )}
                            <dt>Sensitivity flags</dt>
                            <dd>
                              {value.sensitivity.join(", ") ||
                                "None reported by the model"}
                            </dd>
                            {value.uncertainty.length > 0 && (
                              <>
                                <dt>Uncertainty</dt>
                                <dd>{value.uncertainty.join(" · ")}</dd>
                              </>
                            )}
                          </dl>
                        </>
                      )}
                      {attempt?.metrics && (
                        <p>
                          {attempt.metrics.elapsedMs} ms ·{" "}
                          {attempt.metrics.diagnostics?.providerStatus ??
                            "Provider status unavailable"}
                          {attempt.metrics.diagnostics?.httpStatus &&
                            ` · HTTP ${attempt.metrics.diagnostics.httpStatus}`}
                        </p>
                      )}
                      {attempt?.metrics?.diagnostics?.validationIssues
                        ?.length ? (
                        <p>
                          {attempt.metrics.diagnostics.validationIssues.some(
                            (issue) => issue.endsWith(": too_big"),
                          )
                            ? "Validation · local safety limit exceeded · "
                            : "Validation · "}
                          {attempt.metrics.diagnostics.validationIssues.join(
                            " · ",
                          )}
                        </p>
                      ) : null}
                      {value && (
                        <p>
                          Normalization ·{" "}
                          {attempt?.metrics?.diagnostics?.normalizedFields?.join(
                            ", ",
                          ) || "None"}
                        </p>
                      )}
                      {usage && (
                        <p>
                          {usage.inputTokens} input / {usage.outputTokens}{" "}
                          output tokens
                          {usage.cachedInputTokens !== undefined &&
                            ` · ${usage.cachedInputTokens} cached`}
                          {usage.reasoningTokens !== undefined &&
                            ` · ${usage.reasoningTokens} reasoning`}
                          {cost &&
                            ` · ${cost.upperEstimate ? "upper estimate" : "estimated"} ${money(cost.nanodollars)}`}
                        </p>
                      )}
                      {attempt?.dispatch !== "local" && attempt && !cost && (
                        <p>
                          {attempt.dispatch === "ambiguous"
                            ? "Dispatch uncertain"
                            : "Dispatched without usable billing data"}
                        </p>
                      )}
                    </li>
                  );
                })}
            </ul>
          </details>
        )}
      </div>
    </section>
  );
}
