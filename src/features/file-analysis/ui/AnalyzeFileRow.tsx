import { useEffect, useRef, useState } from "react";
import { Check, CircleMinus, SkipForward, X } from "lucide-react";
import { gsap, useGSAP } from "../../../components/motion/engine";

type Status =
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
}: {
  status: Status;
  motion: boolean;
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
      if (!motion || !visible || status === "queued") return;
      const pulse = status === "processing";
      gsap.fromTo(
        ".analysis-status-mark",
        { opacity: 0.5, scale: 0.75 },
        {
          opacity: 1,
          scale: 1,
          duration: pulse ? 0.65 : 0.23,
          repeat: pulse ? -1 : 0,
          yoyo: pulse,
          ease: "power2.out",
        },
      );
    },
    {
      scope: root,
      dependencies: [status, visible, motion],
      revertOnUpdate: true,
    },
  );
  const Mark = marks[status];
  const label = status[0].toUpperCase() + status.slice(1);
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
  expanded,
  onInspect,
}: {
  summary: string;
  expanded: boolean;
  onInspect: () => void;
}) {
  const excerpt = useRef<HTMLSpanElement>(null);
  const [truncated, setTruncated] = useState(false);
  useEffect(() => {
    const element = excerpt.current;
    if (!element) return;
    function measure() {
      if (element)
        setTruncated(element.scrollHeight > element.clientHeight + 1);
    }
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [summary]);
  return (
    <div className="analyze-excerpt">
      <span ref={excerpt}>{summary}</span>
      {truncated && (
        <button type="button" aria-expanded={expanded} onClick={onInspect}>
          {expanded ? "Read less" : "Read more"}
        </button>
      )}
    </div>
  );
}
