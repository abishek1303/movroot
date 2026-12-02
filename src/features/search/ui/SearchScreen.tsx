import {
  ArrowUp,
  ExternalLink,
  Folder,
  FolderOpen,
  Info,
  Plus,
  SquarePen,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { gsap, useGSAP } from "../../../components/motion/engine";
import { fileVisualKind } from "../../../components/motion/Artwork";
import { FileDetailsContent } from "../../file-analysis/ui/FileDetailsContent";
import { FileTypeIcon } from "../../file-analysis/ui/FilesystemBrowser";
import {
  searchFailure,
  type FileAction,
  type SearchAnswer,
  type SearchHit,
  type SearchPort,
} from "../application/search";

const examples = [
  "Find the screenshot of my concert tickets",
  "Show my insurance documents",
  "Find receipts from November",
  "Summarize my project notes",
];

function image(file: SearchHit) {
  return /^(png|jpe?g)$/i.test(file.extension ?? "");
}

function tone(file: SearchHit) {
  return fileVisualKind(file.extension ?? "");
}

export function SearchScreen({
  active,
  motionEnabled,
  search,
  catalogRevision,
  allowance,
  onAddContext,
  onConfigure,
}: {
  active: boolean;
  motionEnabled: boolean;
  search: SearchPort;
  catalogRevision: number;
  allowance: number;
  onAddContext: () => void;
  onConfigure: () => void;
}) {
  const [question, setQuestion] = useState("");
  const [submitted, setSubmitted] = useState("");
  const [welcomeExited, setWelcomeExited] = useState(false);
  const [reply, setReply] = useState<{
    answer: SearchAnswer;
    revision: number;
  }>();
  const [failure, setFailure] = useState<Parameters<typeof searchFailure>[0]>();
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [context, setContext] = useState<{
    revision: number;
    available?: boolean;
  }>();
  const [workingFile, setWorkingFile] = useState<string>();
  const [inspected, setInspected] = useState<SearchHit>();
  const [previews, setPreviews] = useState<Record<string, string>>({});
  const pending = useRef<AbortController>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const scene = useRef<HTMLElement>(null);
  const detailDialog = useRef<HTMLDialogElement>(null);
  const detailTrigger = useRef<HTMLButtonElement>(null);
  const infoDialog = useRef<HTMLDialogElement>(null);
  const infoId = useId();
  const content = useRef<HTMLDivElement>(null);
  const detailId = useId();
  const visibleReply = reply;
  const answer = visibleReply?.answer;
  const hasSubmitted = !!submitted;
  const checkingContext = active && context?.revision !== catalogRevision;
  const needsContext =
    (context?.revision === catalogRevision && context.available === false) ||
    failure === "searchContextRequired";

  useEffect(() => {
    if (!active) return;
    let current = true;
    void search.workspaces().then((result) => {
      if (!current) return;
      const available = result.ok ? result.value.length > 0 : undefined;
      setContext({ revision: catalogRevision, available });
      if (available)
        setFailure((previous) =>
          previous === "searchContextRequired" ? undefined : previous,
        );
    });
    return () => {
      current = false;
    };
  }, [active, catalogRevision, search]);

  useEffect(
    () => () => {
      pending.current?.abort();
    },
    [],
  );

  useEffect(() => {
    let valid = true;
    const urls: Record<string, string> = {};
    async function load() {
      const verifiedImages = (answer?.files ?? [])
        .filter((file) => file.access === "verified" && image(file))
        .slice(0, 6);
      for (const file of verifiedImages) {
        if (!valid) break;
        const preview = await search.file(file, "preview");
        if (valid && preview.ok && preview.value.byteLength > 0) {
          urls[file.id] = URL.createObjectURL(
            new Blob([new Uint8Array(preview.value)], { type: "image/png" }),
          );
          setPreviews({ ...urls });
        }
      }
    }
    void load();
    return () => {
      valid = false;
      Object.values(urls).forEach((url) => URL.revokeObjectURL(url));
    };
  }, [answer, search]);

  useLayoutEffect(() => {
    const field = input.current;
    if (!active || !field) return;
    function resize() {
      if (!field) return;
      field.style.height = "auto";
      field.style.height = `${field.scrollHeight}px`;
    }
    resize();
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, [active, needsContext, question]);

  useLayoutEffect(() => {
    if (submitted && content.current) content.current.scrollTop = 0;
  }, [submitted]);

  useGSAP(
    () => {
      if (!active || !motionEnabled || needsContext) return;
      if (!hasSubmitted) {
        gsap.from(".search-intro", { opacity: 0, y: 8, duration: 0.25 });
        gsap.to(".search-sparkle", {
          scale: 1.1,
          duration: 1.25,
          repeat: -1,
          yoyo: true,
          ease: "sine.inOut",
        });
        return;
      }
      const reveal = gsap.timeline();
      if (scene.current?.querySelector(".search-intro")) {
        reveal.to(".search-intro", {
          opacity: 0,
          y: -8,
          duration: 0.18,
          onComplete: () => setWelcomeExited(true),
        });
      }
      reveal.from(".search-turn", { opacity: 0, y: 7, duration: 0.23 });
    },
    {
      scope: scene,
      dependencies: [active, motionEnabled, needsContext, hasSubmitted],
      revertOnUpdate: true,
    },
  );

  useGSAP(
    () => {
      if (!active || !motionEnabled) return;
      gsap.from(".search-answer, .search-file", {
        opacity: 0,
        y: 6,
        stagger: 0.035,
        duration: 0.22,
        clearProps: "transform,opacity",
      });
    },
    {
      scope: scene,
      dependencies: [active, motionEnabled, answer, failure],
      revertOnUpdate: true,
    },
  );

  function newSearch() {
    setQuestion("");
    setSubmitted("");
    setWelcomeExited(false);
    setReply(undefined);
    setPreviews({});
    setFailure(undefined);
    setNotice("");
    if (content.current) content.current.scrollTop = 0;
    input.current?.focus();
  }

  async function submit() {
    if (
      checkingContext ||
      needsContext ||
      pending.current ||
      !question.trim() ||
      workingFile
    )
      return;
    await ask(question.trim());
  }

  async function ask(text: string) {
    if (pending.current) return;
    if (content.current) content.current.scrollTop = 0;
    setSubmitted(text);
    setQuestion("");
    const controller = new AbortController();
    pending.current = controller;
    setBusy(true);
    setReply(undefined);
    setPreviews({});
    setFailure(undefined);
    setNotice("");
    const result = await search.ask(text, null, controller.signal, allowance);
    pending.current = null;
    setBusy(false);
    if (result.ok)
      setReply({
        answer: result.value,
        revision: catalogRevision,
      });
    else {
      setQuestion(text);
      setFailure(result.error.code);
    }
  }

  async function runFileAction(file: SearchHit, action: FileAction) {
    if (workingFile) return;
    setWorkingFile(file.id);
    setNotice("");
    const result = await search.file(file, action);
    if (!result.ok) {
      setNotice(
        result.error === "unknownFile" || result.error === "resourceChanged"
          ? "The file moved, changed, or is no longer available. Refresh the original folder and search again."
          : "Couldn’t access this file. Check its location in Library.",
      );
    }
    setWorkingFile(undefined);
  }

  function inspect(file: SearchHit, trigger: HTMLButtonElement) {
    detailTrigger.current = trigger;
    setInspected(file);
    detailDialog.current?.showModal();
  }

  if (needsContext && !busy)
    return (
      <section className="search-screen" aria-label="Ask Movroot" ref={scene}>
        <div className="search-content">
          <div className="search-intro">
            <Sparkles className="search-sparkle" aria-hidden="true" />
            <h2>
              Ask <span>Movroot.</span>
            </h2>
            <p>{searchFailure("searchContextRequired")}</p>
            <button type="button" className="primary" onClick={onAddContext}>
              Open Library
            </button>
          </div>
        </div>
      </section>
    );

  return (
    <section className="search-screen" aria-label="Ask Movroot" ref={scene}>
      {submitted && (
        <div className="search-tools">
          <button
            type="button"
            title="New search"
            aria-label="New search"
            disabled={busy || !!workingFile}
            onClick={newSearch}
          >
            <SquarePen aria-hidden="true" />
          </button>
        </div>
      )}
      <div
        className="search-content"
        ref={content}
        tabIndex={0}
        aria-label="Search content"
      >
        {(!submitted || (motionEnabled && !welcomeExited)) && (
          <div
            className="search-intro"
            inert={!!submitted}
            data-leaving={!!submitted}
          >
            <Sparkles className="search-sparkle" aria-hidden="true" />
            <h2>
              Ask <span>Movroot.</span>
            </h2>
            <p>Find files, get answers, or explore what you’ve scanned.</p>
            <div className="search-examples" aria-label="Example questions">
              {examples.map((example) => (
                <button
                  type="button"
                  key={example}
                  onClick={() => {
                    setQuestion(example);
                    input.current?.focus();
                  }}
                >
                  {example}
                </button>
              ))}
            </div>
          </div>
        )}
        <div className="search-turn" hidden={!submitted && !notice}>
          {submitted && (
            <p className="search-question" aria-label="Submitted question">
              {submitted}
            </p>
          )}
          {notice && (
            <p className="search-notice" role="status">
              {notice}
            </p>
          )}
          {busy && (
            <div className="search-answer search-progress" role="status">
              <span className="search-answer-icon">
                <Sparkles aria-hidden="true" />
              </span>
              <strong>Looking through your analyzed files…</strong>
            </div>
          )}
          {failure && (
            <div className="search-answer" role="status">
              <span className="search-answer-icon">
                <Sparkles aria-hidden="true" />
              </span>
              <div>
                <p>{searchFailure(failure)}</p>
                {[
                  "credentialMissing",
                  "invalidCredential",
                  "authentication",
                  "credentialStore",
                ].includes(failure) && (
                  <button
                    type="button"
                    className="subtle"
                    onClick={onConfigure}
                  >
                    Open Settings
                  </button>
                )}
              </div>
            </div>
          )}
          {answer && (
            <>
              <div className="search-answer" role="status">
                <span className="search-answer-icon">
                  <Sparkles aria-hidden="true" />
                </span>
                <div>
                  {answer.outcome === "insufficientEvidence" && (
                    <strong>More evidence needed</strong>
                  )}
                  <p>{answer.answer}</p>
                  {visibleReply &&
                    visibleReply.revision !== catalogRevision && (
                      <p className="search-caveat">
                        The catalog may have changed. Ask again for current
                        results.
                      </p>
                    )}
                  {answer.files.some((file) => file.access === "indexed") && (
                    <p className="search-caveat">
                      Some matches use saved analysis from folders whose files
                      haven’t been verified in this session.
                    </p>
                  )}
                </div>
              </div>
              {!!answer.files.length && (
                <div className="search-results">
                  <ul aria-label="Supporting files">
                    {answer.files.map((file) => (
                      <li className="search-file" key={file.id}>
                        <button
                          type="button"
                          className="search-preview"
                          aria-label={`Details for ${file.name}`}
                          onClick={(event) =>
                            inspect(file, event.currentTarget)
                          }
                        >
                          {previews[file.id] ? (
                            <img src={previews[file.id]} alt="" />
                          ) : (
                            <FileTypeIcon tone={tone(file)} />
                          )}
                        </button>
                        <div className="search-file-text">
                          <button
                            className="search-file-name"
                            type="button"
                            onClick={(event) =>
                              inspect(file, event.currentTarget)
                            }
                          >
                            {file.name}
                          </button>
                          <p className="search-location">
                            <Folder aria-hidden="true" />{" "}
                            {[file.workspaceLabel, ...file.parents].join(" / ")}
                          </p>
                          <p>{file.reason}</p>
                          {file.access === "indexed" && (
                            <p className="search-caveat">
                              Indexed · folder access required
                            </p>
                          )}
                        </div>
                        <div className="search-file-actions">
                          <button
                            type="button"
                            title="Open file"
                            aria-label={`Open file ${file.name}`}
                            disabled={!!workingFile}
                            onClick={() => void runFileAction(file, "open")}
                          >
                            <ExternalLink aria-hidden="true" />
                          </button>
                          <button
                            type="button"
                            title="Show in folder"
                            aria-label={`Show in folder ${file.name}`}
                            disabled={!!workingFile}
                            onClick={() => void runFileAction(file, "reveal")}
                          >
                            <FolderOpen aria-hidden="true" />
                          </button>
                        </div>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
            </>
          )}
        </div>
      </div>
      <footer className="search-footer">
        <form
          className="search-form"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <textarea
            aria-label="Ask about your files"
            ref={input}
            placeholder="Ask anything about your files…"
            maxLength={1200}
            rows={1}
            value={question}
            readOnly={busy}
            onChange={(event) => setQuestion(event.target.value)}
            onKeyDown={(event) => {
              if (
                event.key === "Enter" &&
                !event.shiftKey &&
                !event.nativeEvent.isComposing
              ) {
                event.preventDefault();
                event.currentTarget.form?.requestSubmit();
              }
            }}
          />
          <div className="search-composer-controls">
            <button
              type="button"
              className="search-add-context"
              onClick={onAddContext}
            >
              <Plus aria-hidden="true" /> Add context
            </button>

            <div className="search-meta">
              <button
                type="button"
                aria-label="Search privacy and cost"
                title="Search privacy and cost"
                onClick={() => infoDialog.current?.showModal()}
              >
                <Info aria-hidden="true" />
              </button>
              {answer?.estimatedNanos != null && (
                <span>
                  Est. ${(answer.estimatedNanos / 1_000_000_000).toFixed(5)}
                </span>
              )}
              {answer?.viaEmber && answer.estimatedNanos === null && (
                <span>Estimate unavailable</span>
              )}
            </div>
            {busy ? (
              <button
                type="button"
                className="search-submit"
                aria-label="Cancel search"
                title="Cancel search"
                onClick={() => pending.current?.abort()}
              >
                <Square aria-hidden="true" />
              </button>
            ) : (
              <button
                className="primary search-submit"
                type="submit"
                aria-label="Ask Movroot"
                title="Ask Movroot"
                disabled={checkingContext || !question.trim() || !!workingFile}
              >
                <ArrowUp aria-hidden="true" />
              </button>
            )}
          </div>
        </form>
      </footer>
      <dialog
        ref={infoDialog}
        className="workflow-dialog"
        aria-labelledby={infoId}
      >
        <h2 id={infoId}>Search privacy and cost</h2>
        <p>
          Ember receives your question and eligible saved summaries. Search
          charges may apply. Each question is handled independently.
        </p>
        <button type="button" onClick={() => infoDialog.current?.close()}>
          Close
        </button>
      </dialog>
      <dialog
        className="workflow-dialog file-details-dialog"
        ref={detailDialog}
        aria-labelledby={detailId}
        onClose={() => {
          setInspected(undefined);
          detailTrigger.current?.focus({ preventScroll: true });
        }}
      >
        <div className="file-details-heading">
          {inspected && <FileTypeIcon tone={tone(inspected)} />}
          <h2 id={detailId}>{inspected?.name}</h2>
          <button
            type="button"
            autoFocus
            className="workflow-icon-button"
            aria-label="Close file details"
            onClick={() => detailDialog.current?.close()}
          >
            <X aria-hidden="true" />
          </button>
        </div>
        {inspected && (
          <>
            {previews[inspected.id] && (
              <img src={previews[inspected.id]} alt={inspected.name} />
            )}
            {inspected.access === "indexed" && (
              <p>Saved analysis. Current contents are unverified.</p>
            )}
            <FileDetailsContent {...inspected} />
          </>
        )}
      </dialog>
    </section>
  );
}
