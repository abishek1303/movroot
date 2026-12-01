import { useId, useRef } from "react";
import { gsap, useGSAP } from "../../../components/motion/engine";
import type { CSSProperties, ReactNode, RefObject } from "react";
import type { Discovery } from "../../discovery/application/contracts";

export type BrowserFile = Discovery["files"][number];
export const rowPageSize = 25;

const glyphs: Record<string, string> = {
  image: "M3 4h18v16H3zM5 17l5-5 4 4 3-3 3 3M8 9h.01",
  pdf: "M5 3h10l4 4v14H5zM8 16c3-2 5-7 4-7-2 0-1 6 4 6",
  text: "M5 3h10l4 4v14H5zM8 11h8m-8 4h8m-8 3h5",
  data: "M3 4h18v16H3zM3 10h18M3 15h18M10 4v16",
  video: "M3 4h18v16H3zM10 8l6 4-6 4z",
  audio: "M4 12v-2a8 8 0 0 1 16 0v2m-16 0h4v7H4zm12 0h4v7h-4z",
  archive: "M3 4h18v5H3zM5 9v11h14V9m-9 4h4",
};
export function FileTypeIcon({ tone = "other" }: { tone?: string }) {
  return (
    <svg
      className="file-type-icon"
      data-tone={tone}
      aria-hidden="true"
      viewBox="0 0 24 24"
    >
      <path d={glyphs[tone] ?? "M5 3h10l4 4v14H5zM14 3v6h5"} />
    </svg>
  );
}
export function fileSize(bytes?: number) {
  if (bytes === undefined) return "Size unavailable";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const unit =
    bytes > 0 ? Math.min(4, Math.floor(Math.log(bytes) / Math.log(1024))) : 0;
  return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 }).format(bytes / 1024 ** unit)} ${units[unit]}`;
}

export function FilesystemBrowser({
  title,
  query,
  onSearch,
  controls,
  children,
  scrollRef,
  footer,
  embedded,
  searchLimit,
}: {
  title: string;
  query: string;
  onSearch: (value: string) => void;
  controls?: ReactNode;
  children: ReactNode;
  scrollRef?: RefObject<HTMLDivElement | null>;
  footer?: ReactNode;
  embedded?: boolean;
  searchLimit?: number;
}) {
  return (
    <section className="filesystem-browser" aria-label={title}>
      <div className="browser-toolbar">
        <strong>{title}</strong>
        <input
          type="search"
          maxLength={searchLimit}
          aria-label={`Search ${title.toLowerCase()}`}
          placeholder={
            title === "History"
              ? "Search history…"
              : embedded
                ? "Search files and folders…"
                : "Search files…"
          }
          value={query}
          onChange={(event) => onSearch(event.target.value)}
        />
        {controls}
      </div>
      {embedded ? (
        children
      ) : (
        <div
          className="review-scroll"
          ref={scrollRef}
          role="region"
          aria-label={title + " list"}
          tabIndex={0}
        >
          {children}
        </div>
      )}
      {footer && <div className="browser-footer">{footer}</div>}
    </section>
  );
}

export function DistributionBreakdown({
  label,
  groups,
  active,
  onFilter,
  motion,
}: {
  label: string;
  groups: { name: string; count: number; tone?: string }[];
  active?: string;
  onFilter: (name?: string) => void;
  motion: boolean;
}) {
  const root = useRef<HTMLElement>(null);
  const dialog = useRef<HTMLDialogElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const title = useId();
  const previous = useRef(new Map<string, number>());
  const total = groups.reduce((sum, item) => sum + item.count, 0);
  const ordered = [...groups].sort(
    (a, b) => b.count - a.count || a.name.localeCompare(b.name),
  );
  const remainder = ordered.slice(3);
  const top = ordered.slice(0, 3);
  const otherCount = remainder.reduce((sum, item) => sum + item.count, 0);
  const segments = otherCount
    ? [...top, { name: "Others", count: otherCount, tone: "other" }]
    : top;
  const version = JSON.stringify(
    segments.map(({ name, count }) => [name, count]),
  );
  const order = JSON.stringify(segments.map(({ name }) => name));

  useGSAP(
    () => {
      for (const segment of root.current?.querySelectorAll<HTMLElement>(
        "[data-distribution-segment]",
      ) ?? []) {
        const key = segment.dataset.distributionSegment!;
        const next = Number(segment.dataset.share);
        const prior = previous.current.get(key) ?? 0;
        previous.current.set(key, next);
        if (motion && prior !== next)
          gsap.fromTo(
            segment,
            { flexGrow: prior },
            {
              flexGrow: next,
              duration: 0.38,
              ease: "power2.out",
              clearProps: "flexGrow",
            },
          );
      }
    },
    { scope: root, dependencies: [version, motion], revertOnUpdate: true },
  );

  useGSAP(
    () => {
      if (motion)
        gsap.from(".distribution-groups > button", {
          opacity: 0,
          y: 4,
          duration: 0.24,
          stagger: 0.045,
          clearProps: "opacity,transform",
        });
    },
    { scope: root, dependencies: [order, motion], revertOnUpdate: true },
  );
  if (!total) return null;

  function category(name: string, count: number, tone?: string) {
    return (
      <>
        <FileTypeIcon tone={tone} />
        <span>
          <strong>{name}</strong>
          <small>
            {count.toLocaleString()} · {Math.round((count / total) * 100)}%
          </small>
        </span>
      </>
    );
  }
  return (
    <section className="distribution" aria-label={label} ref={root}>
      <div className="distribution-bar" aria-hidden="true">
        {segments.map(({ name, count, tone }) => (
          <span
            key={name}
            data-distribution-segment={name}
            data-tone={tone}
            data-share={count / total}
            style={{ "--distribution-share": count / total } as CSSProperties}
          />
        ))}
      </div>
      <div className="distribution-groups">
        {top.map(({ name, count, tone }) => (
          <button
            key={name}
            type="button"
            data-tone={tone}
            aria-pressed={name === active}
            onClick={() => onFilter(name === active ? undefined : name)}
          >
            {category(name, count, tone)}
          </button>
        ))}
        {!!otherCount && (
          <button
            type="button"
            ref={trigger}
            data-tone="other"
            aria-haspopup="dialog"
            data-active={remainder.some(({ name }) => name === active)}
            onClick={() => dialog.current?.showModal()}
          >
            {category("Others", otherCount, "other")}
          </button>
        )}
      </div>
      {!!otherCount && (
        <dialog
          className="workflow-dialog"
          ref={dialog}
          aria-labelledby={title}
          onClose={() => trigger.current?.focus()}
        >
          <h2 id={title}>Other file types</h2>
          <div className="analysis-other-list">
            {remainder.map(({ name, count, tone }) => (
              <button
                key={name}
                type="button"
                data-tone={tone}
                aria-pressed={active === name}
                onClick={() => {
                  onFilter(name === active ? undefined : name);
                  dialog.current?.close();
                }}
              >
                {category(name, count, tone)}
              </button>
            ))}
          </div>
          <button type="button" onClick={() => dialog.current?.close()}>
            Close
          </button>
        </dialog>
      )}
    </section>
  );
}
