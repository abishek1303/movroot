import type {
  Discovery,
  FileId,
  ScopeId,
} from "../../discovery/application/contracts";
import type { Failure } from "../../inference/application/contracts";
import type { CredentialSettings } from "../../inference/application/provider";
import type { Entry, ImageMode, SemanticFileAnalysis } from "./contracts";
import type { FileAnalysis, FileProgress } from "./workflow";

export function needsKey(code?: Failure["code"]) {
  return (
    code === "credentialMissing" ||
    code === "authentication" ||
    code === "invalidCredential" ||
    code === "credentialConfiguration" ||
    code === "credentialStore"
  );
}

interface Submission {
  scope: ScopeId;
  ids: FileId[];
  imageMode: ImageMode;
  budget: number;
  resetSignal: AbortSignal;
  files: Discovery["files"];
}

interface Observer {
  started(): void;
  stage(stage: "checking" | "authorizing" | "running"): void;
  prepared(items: Entry[]): void;
  running(ids: FileId[]): void;
  restored(entries: Entry[], results: Map<FileId, SemanticFileAnalysis>): void;
  progress(file: FileId, value: FileProgress): void;
  finished(outcome: {
    cancelled: boolean;
    failure?: Failure["code"];
    message: string;
  }): void;
  idle(): void;
}

export function createAnalysisController(
  analysis: FileAnalysis,
  credentials: CredentialSettings,
) {
  let active: (() => void) | undefined;
  let restoration:
    | {
        scope: ScopeId;
        files: Discovery["files"];
        mode: ImageMode;
        checked: Set<FileId>;
      }
    | undefined;
  return {
    refreshUsage: () => analysis.refreshUsage(),
    cancel() {
      active?.();
    },
    async restore(
      scope: ScopeId,
      files: Discovery["files"],
      mode: ImageMode,
      signal: AbortSignal,
      restore: Observer["restored"],
    ) {
      if (!analysis.repository?.cached) return;
      const candidates = analysis.repository?.candidates
        ? new Set(await analysis.repository?.candidates(scope, mode))
        : undefined;
      if (
        !restoration ||
        restoration.scope !== scope ||
        restoration.files !== files ||
        restoration.mode !== mode
      ) {
        restoration = { scope, files, mode, checked: new Set() };
      }
      const current = restoration;
      const eligible = files.filter(
        (file) =>
          (!candidates || candidates.has(file.fileId)) &&
          !current.checked.has(file.fileId),
      );
      for (
        let index = 0;
        index < eligible.length && !signal.aborted;
        index += 64
      ) {
        const page = eligible.slice(index, index + 64);
        const hits = await analysis.repository?.cached(
          scope,
          page.map((item) => item.fileId),
          mode,
          signal,
        );
        if (signal.aborted || !hits) return;
        for (const { fileId } of page) current.checked.add(fileId);
        presentHits(page, hits, restore);
      }
    },
    async start(submission: Submission, observer: Observer) {
      if (active || submission.resetSignal.aborted || !submission.ids.length)
        return;
      const controller = new AbortController();
      const { signal } = controller;
      let ids = [...submission.ids];
      let planId: string | undefined;
      const abort = () => {
        controller.abort();
        if (planId) void analysis.port.discard(planId, true);
      };
      const message = (text: string, cancelled = false) =>
        observer.finished({ message: text, cancelled });
      active = abort;
      submission.resetSignal.addEventListener("abort", abort, { once: true });
      observer.started();
      observer.stage("checking");
      try {
        if (analysis.repository?.cached) {
          const hits = await analysis.repository?.cached(
            submission.scope,
            ids,
            submission.imageMode,
            signal,
          );
          if (signal.aborted) return message("Preparation cancelled.");
          if (hits.length) {
            const cached = new Set(hits.map((hit) => hit.fileId));
            ids = ids.filter((id) => !cached.has(id));
            if (!ids.length) observer.running(submission.ids);
            presentHits(submission.files, hits, observer.restored);
            if (!ids.length) return message("");
          }
        }
        const credential = await credentials.status();
        if (signal.aborted) return message("Preparation cancelled.");
        if (!credential.ok || credential.value.source === "missing") {
          observer.finished({
            failure: credential.ok
              ? "credentialMissing"
              : credential.error.code,
            message: "",
            cancelled: false,
          });
          return;
        }
        const result = await analysis.port.prepare(
          submission.scope,
          ids,
          signal,
          submission.imageMode,
        );
        if ("manifest" in result) planId = result.manifest.planId;
        if (signal.aborted) return message("Preparation cancelled.");
        if ("error" in result) {
          return message(
            result.error === "resourceChanged" || result.error === "unknownFile"
              ? "The folder contents changed. Start over to read the files again."
              : "Could not prepare the selected files. Try again.",
          );
        }
        const { manifest } = result;
        observer.prepared(manifest.items);
        const items = manifest.items.filter((item) => item.status === "ready");
        if (!items.length)
          return message(
            "None of the selected files can be sent. See file details.",
          );
        observer.stage("authorizing");
        if (
          !(await analysis.port.approve(manifest.planId, submission.budget)) ||
          signal.aborted
        )
          return message("Transmission cancelled.");

        observer.running(items.map(({ fileId }) => fileId));
        observer.stage("running");
        let failure: Failure["code"] | undefined;
        const status = await analysis.run(
          manifest.planId,
          items,
          submission.budget,
          signal,
          (file, value) => {
            observer.progress(file, value);
            if (value.state !== "finished" || !("error" in value.attempt))
              return;
            const code = value.attempt.error.code;
            if (code !== "cancelled" && (!failure || needsKey(code)))
              failure = code;
          },
        );
        if (signal.aborted) {
          message(
            "Remaining work cancelled. Meta may still process a dispatched request.",
            true,
          );
        } else {
          observer.finished({ failure, message: status, cancelled: false });
        }
      } catch {
        message(
          signal.aborted
            ? "Analysis cancelled."
            : "Analysis was interrupted. Try again.",
        );
      } finally {
        try {
          if (planId) await analysis.port.discard(planId, signal.aborted);
        } finally {
          submission.resetSignal.removeEventListener("abort", abort);
          active = undefined;
          observer.idle();
        }
      }
    },
  };
}

function presentHits(
  files: Discovery["files"],
  hits: Awaited<
    ReturnType<NonNullable<NonNullable<FileAnalysis["repository"]>["cached"]>>
  >,
  restore: Observer["restored"],
) {
  if (!hits.length) return;
  const byId = new Map(files.map((file) => [file.fileId, file]));
  const entries: Entry[] = [];
  const results = new Map<FileId, SemanticFileAnalysis>();
  for (const { fileId, format, coverage, result } of hits) {
    const file = byId.get(fileId);
    if (!file) continue;
    entries.push({
      status: "ready",
      fileId,
      name: file.displayName,
      extension: file.extension ?? "",
      format,
      coverage,
    });
    results.set(fileId, result);
  }
  if (entries.length) restore(entries, results);
}
