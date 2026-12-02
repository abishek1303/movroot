import { useEffect, useRef, useState } from "react";
import { Check, CircleMinus, SkipForward, X } from "lucide-react";
import { gsap, useGSAP } from "../../../components/motion/engine";

export type Status =
  "queued" | "processing" | "successful" | "failed" | "skipped" | "cancelled";
const marks = {
  queued: null,
  processing: null,
  successful: Check,
  failed: X,
  skipped: SkipForward,
  cancelled: CircleMinus,
};

export function AnalyzeStatus({
  status,
  motion,
  label = status[0].toUpperCase() + status.slice(1),
}: {
  status: Status;
  motion: boolean;
  label?: string;
}) {
  const root = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!motion || !root.current) return;
    const observer = new IntersectionObserver(([entry]) =>
      setVisible(entry.isIntersecting),
    );
    observer.observe(root.current);
    return () => observer.disconnect();
  }, [motion]);
  useGSAP(
    () => {
      if (!motion || !visible) return;
      if (status === "processing") {
        gsap.to(".analysis-status-mark", {
          rotation: 360,
          duration: 0.9,
          repeat: -1,
          ease: "none",
        });
      } else if (status === "queued") {
        gsap.fromTo(
          ".analysis-status-mark",
          { opacity: 0.45, scale: 0.75 },
          {
            opacity: 1,
            scale: 1,
            duration: 0.8,
            repeat: -1,
            yoyo: true,
            ease: "sine.inOut",
          },
        );
      } else {
        gsap.from(".analysis-status-mark", {
          opacity: 0.5,
          scale: 0.75,
          duration: 0.23,
          ease: "power2.out",
        });
      }
    },
    {
      scope: root,
      dependencies: [status, visible, motion],
      revertOnUpdate: true,
    },
  );
  const Mark = marks[status];
  return (
    <span
      className="analysis-row-status"
      data-status-kind={status}
      ref={root}
      role="img"
      aria-label={label}
      title={label}
    >
      <span className="analysis-status-mark">
        {Mark && <Mark aria-hidden="true" />}
      </span>
    </span>
  );
}

export function AnalyzeExcerpt({
  summary,
  onInspect,
}: {
  summary: string;
  onInspect(button: HTMLButtonElement): void;
}) {
  const measure = useRef<HTMLSpanElement>(null);
  const region = useRef<HTMLDivElement>(null);
  const [truncated, setTruncated] = useState(false);
  useEffect(() => {
    const container = region.current;
    const text = measure.current;
    if (!container || !text) return;
    function update() {
      if (container && text)
        setTruncated(
          text.getBoundingClientRect().width > container.clientWidth + 0.5,
        );
    }
    update();
    const observer = new ResizeObserver(update);
    observer.observe(container);
    observer.observe(text);
    return () => observer.disconnect();
  }, [summary]);
  return (
    <div className="analysis-excerpt" ref={region}>
      <span
        className="analysis-excerpt-measure"
        ref={measure}
        aria-hidden="true"
      >
        {summary}
      </span>
      <span className="analysis-excerpt-text">{summary}</span>
      {truncated && (
        <button
          type="button"
          aria-haspopup="dialog"
          onClick={(event) => onInspect(event.currentTarget)}
        >
          Read more
        </button>
      )}
    </div>
  );
}
