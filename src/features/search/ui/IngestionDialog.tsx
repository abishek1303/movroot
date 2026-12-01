import { useLayoutEffect, useRef } from "react";
import { gsap, useGSAP } from "../../../components/motion/engine";

export type IngestionView =
  | { phase: "consent"; files: boolean }
  | {
      phase: "progress";
      name: string;
      total?: number;
      completed: number;
      cancelling?: boolean;
    };

export function IngestionDialog({
  view,
  allowance,
  hasQuestion,
  motion,
  onProceed,
  onCancel,
  onBackground,
}: {
  view: IngestionView;
  allowance: number;
  hasQuestion: boolean;
  motion: boolean;
  onProceed: (ask: boolean) => void;
  onCancel: () => void;
  onBackground?: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const artwork = useRef<SVGSVGElement>(null);
  const running = view.phase === "progress";
  useLayoutEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);

  useGSAP(
    () => {
      if (!motion || !running) return;
      gsap
        .timeline({ repeat: -1, repeatDelay: 0.55 })
        .to(".ingestion-image", {
          x: 36,
          y: 25,
          opacity: 0,
          duration: 0.8,
          ease: "power2.inOut",
        })
        .to(
          ".ingestion-document",
          { x: -36, y: 25, opacity: 0, duration: 0.8, ease: "power2.inOut" },
          "<0.2",
        )
        .fromTo(
          ".ingestion-spark",
          { opacity: 0.35, scale: 0.75 },
          { opacity: 1, scale: 1, duration: 0.4, transformOrigin: "center" },
          ">-0.1",
        );
    },
    { scope: artwork, dependencies: [motion, running], revertOnUpdate: true },
  );

  return (
    <dialog
      className="workflow-dialog search-ingestion-dialog"
      ref={dialog}
      aria-labelledby="search-ingestion-title"
      onCancel={(event) => {
        event.preventDefault();
        onCancel();
      }}
    >
      {view.phase === "consent" ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            const form = new FormData(event.currentTarget);
            onProceed(form.has("continueQuestion"));
          }}
        >
          <h2 id="search-ingestion-title">
            {view.files ? "Add files" : "Add folder"}
          </h2>
          <p>
            Movroot sends supported new and changed files from this selection to
            Ember while running. Saved analyses are reused. You can remove the
            source from Library to stop syncing it.
            {allowance > 0 && (
              <>
                {" "}
                Your processing limit is{" "}
                {(allowance / 1_000_000_000).toLocaleString(undefined, {
                  style: "currency",
                  currency: "USD",
                })}
                .
              </>
            )}
          </p>
          {hasQuestion && (
            <label className="ingestion-question-option">
              <input type="checkbox" name="continueQuestion" defaultChecked />{" "}
              Ask Ember my draft question using saved evidence after analysis,
              within the same allowance
            </label>
          )}
          <div className="ingestion-consent-actions">
            <button type="button" onClick={onCancel}>
              Cancel
            </button>
            <button type="submit" className="primary">
              {view.files ? "Choose files" : "Choose folder"}
            </button>
          </div>
        </form>
      ) : (
        <div className="search-ingestion-progress">
          <svg
            ref={artwork}
            className="ingestion-art"
            viewBox="0 0 200 118"
            fill="none"
            aria-hidden="true"
          >
            <path
              d="M55 37q33 0 42 40m49-40q-33 0-42 40"
              stroke="currentColor"
              strokeDasharray="3 5"
              opacity=".55"
            />
            <g
              className="ingestion-image"
              stroke="currentColor"
              strokeWidth="1.6"
            >
              <rect
                x="23"
                y="14"
                width="39"
                height="43"
                rx="6"
                fill="var(--surface)"
              />
              <circle cx="50" cy="26" r="3" />
              <path d="m31 48 10-13 12 13Z" />
            </g>
            <g
              className="ingestion-document"
              stroke="currentColor"
              strokeWidth="1.6"
            >
              <rect
                x="138"
                y="10"
                width="37"
                height="43"
                rx="6"
                fill="var(--surface)"
              />
              <path d="M145 23h22m-22 8h22m-22 8h15" />
            </g>
            <path
              d="M58 56q0-6 7-6h21l13 10h35q8 0 8 8v27q0 7-8 7H65q-7 0-7-7Z"
              fill="var(--accent-surface)"
              stroke="currentColor"
              strokeWidth="2"
            />
            <rect
              x="64"
              y="69"
              width="84"
              height="35"
              rx="7"
              fill="var(--accent)"
            />
            <circle
              cx="143"
              cy="96"
              r="15"
              fill="var(--field)"
              stroke="currentColor"
              strokeWidth="2"
            />
            <path
              d="m136 96 5 5 9-10"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
            <path
              className="ingestion-spark"
              d="m100 14 3 9 9 3-9 3-3 9-3-9-9-3 9-3Z"
              fill="currentColor"
            />
          </svg>
          <h2 id="search-ingestion-title">Making your files searchable</h2>
          <p className="ingestion-selected-name">{view.name}</p>
          <progress
            aria-label="Files processed"
            max={view.total ?? 1}
            value={
              view.total === undefined && motion ? undefined : view.completed
            }
          />
          <p role="status">
            {view.total === undefined
              ? "Finding files…"
              : `${view.completed} of ${view.total} files processed`}
          </p>
          {onBackground && (
            <button type="button" onClick={onBackground}>
              Background
            </button>
          )}
          <button type="button" disabled={view.cancelling} onClick={onCancel}>
            {view.cancelling ? "Cancelling…" : "Cancel"}
          </button>
        </div>
      )}
    </dialog>
  );
}
