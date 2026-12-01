import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Check, CircleMinus, Ellipsis, TriangleAlert, X } from "lucide-react";
import {
  Camera,
  Code,
  CookingPot,
  FileText,
  Folder,
  GraduationCap,
  HeartPulse,
  Monitor,
  Palette,
  Plane,
  Wallet,
} from "lucide-react";
import { Flip, gsap, useGSAP } from "../../../components/motion/engine";
import type { SemanticIcon } from "../application/contracts";

const icons = {
  wallet: Wallet,
  plane: Plane,
  code: Code,
  "heart-pulse": HeartPulse,
  "graduation-cap": GraduationCap,
  "cooking-pot": CookingPot,
  camera: Camera,
  palette: Palette,
  "file-text": FileText,
  monitor: Monitor,
  folder: Folder,
};
export function rankCategories(items: { name: string; icon?: SemanticIcon }[]) {
  const groups = new Map<
    string,
    { count: number; icons: Map<SemanticIcon, number> }
  >();
  for (const { name, icon } of items) {
    const group = groups.get(name) ?? { count: 0, icons: new Map() };
    group.count++;
    if (icon) group.icons.set(icon, (group.icons.get(icon) ?? 0) + 1);
    groups.set(name, group);
  }
  return [...groups]
    .map(([name, { count, icons }]) => ({
      name,
      count,
      icon:
        [...icons].sort(
          ([a, x], [b, y]) => y - x || a.localeCompare(b),
        )[0]?.[0] ?? "folder",
    }))
    .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
}

type Ranked = ReturnType<typeof rankCategories>;
export function AnalyzeSummary({
  groups,
  active,
  filter,
  motion,
  phase,
  settled,
  total,
  success,
  outcomes,
}: {
  groups: Ranked;
  active?: string;
  filter: (name?: string) => void;
  motion: boolean;
  outcomes?: string;
  phase:
    | "restored"
    | "unsupported"
    | "running"
    | "complete"
    | "partial"
    | "failed"
    | "cancelled";
  settled: number;
  total: number;
  success: number;
}) {
  const [displayed, setDisplayed] = useState(groups);
  const othersDialog = useRef<HTMLDialogElement>(null);
  const othersTrigger = useRef<HTMLButtonElement>(null);
  const othersTitle = useId();
  const cards = useRef<HTMLDivElement>(null);
  const previous = useRef<ReturnType<typeof Flip.getState> | undefined>(
    undefined,
  );
  const counts = useRef(new Map<string, number>());
  const ring = useRef<HTMLDivElement>(null);
  const arc = useRef<SVGCircleElement>(null);
  const number = useRef<HTMLSpanElement>(null);
  const animated = useRef({ ratio: 0, count: 0 });
  const groupKey = JSON.stringify(groups);
  const pendingGroups = useRef(groupKey);
  const updateTimer = useRef<number | undefined>(undefined);
  useEffect(() => {
    pendingGroups.current = groupKey;
    if (!motion || updateTimer.current !== undefined) return;
    updateTimer.current = window.setTimeout(() => {
      updateTimer.current = undefined;
      const next = JSON.parse(pendingGroups.current) as Ranked;
      if (cards.current) {
        const current = cards.current.querySelectorAll<HTMLElement>(
          "[data-category-card]",
        );
        const nextOrder = next.slice(0, 3).map(({ name }) => name);
        if (next.length > 3) nextOrder.push("others-card");
        const orderChanged =
          current.length !== nextOrder.length ||
          nextOrder.some(
            (key, index) => current[index]?.dataset.flipId !== key,
          );
        if (orderChanged) previous.current = Flip.getState(current);
      }
      setDisplayed(next);
    }, 200);
  }, [groupKey, motion]);
  useEffect(
    () => () => {
      window.clearTimeout(updateTimer.current);
      updateTimer.current = undefined;
    },
    [motion],
  );
  const visibleGroups = motion ? displayed : groups;
  const top = visibleGroups.slice(0, 3);
  const others = visibleGroups.slice(3);
  const cardOrder =
    JSON.stringify(top.map(({ name }) => name)) + Boolean(others.length);
  useGSAP(
    () => {
      if (!motion) return;
      gsap.from("[data-category-card]", {
        opacity: 0,
        y: 5,
        duration: 0.26,
        stagger: 0.045,
        clearProps: "opacity,transform",
      });
    },
    { scope: cards, dependencies: [motion], revertOnUpdate: true },
  );
  useGSAP(
    () => {
      const state = previous.current;
      previous.current = undefined;
      if (!motion || !state || !cards.current) return;
      const targets = cards.current.querySelectorAll("[data-category-card]");
      if (!targets.length) return;
      const flip = Flip.from(state, {
        targets,
        duration: 0.28,
        ease: "power2.out",
        prune: true,
        onEnter: (elements) =>
          gsap.fromTo(
            elements,
            { opacity: 0, y: 5 },
            {
              opacity: 1,
              y: 0,
              duration: 0.23,
              stagger: 0.045,
              clearProps: "opacity,transform",
            },
          ),
      });
      return () => {
        flip.revert();
      };
    },
    { scope: cards, dependencies: [cardOrder, motion], revertOnUpdate: true },
  );
  useGSAP(
    () => {
      for (const element of cards.current?.querySelectorAll<HTMLElement>(
        "[data-count]",
      ) ?? []) {
        const key =
          element.closest<HTMLElement>("[data-flip-id]")?.dataset.flipId;
        if (!key) continue;
        const target = Number(element.dataset.count);
        const prior = counts.current.get(key) ?? 0;
        counts.current.set(key, target);
        if (!motion || prior === target) {
          element.textContent = target.toLocaleString();
          continue;
        }
        const value = { count: prior };
        const paint = () => {
          element.textContent = Math.round(value.count).toLocaleString();
        };
        paint();
        gsap.to(value, {
          count: target,
          duration: 0.32,
          ease: "power2.out",
          onUpdate: paint,
          onInterrupt: () => {
            element.textContent = target.toLocaleString();
          },
        });
      }
    },
    {
      scope: cards,
      dependencies: [visibleGroups, motion],
      revertOnUpdate: true,
    },
  );
  const ratio = total ? settled / total : 0;
  const count = phase === "running" ? settled : success;
  useLayoutEffect(() => {
    const value = animated.current;
    function paint() {
      arc.current?.setAttribute(
        "stroke-dashoffset",
        String(100 - value.ratio * 100),
      );
      if (number.current)
        number.current.textContent =
          phase === "running"
            ? `${Math.round(value.ratio * 100)}%`
            : `${Math.round(value.count)} / ${total}`;
    }
    if (!motion) {
      Object.assign(value, { ratio, count });
      paint();
      return;
    }
    paint();
    const tween = gsap.to(value, {
      ratio,
      count,
      duration: 0.32,
      ease: "power2.out",
      onUpdate: paint,
    });
    return () => {
      tween.kill();
    };
  }, [ratio, count, total, phase, motion]);
  useGSAP(
    () => {
      if (!motion || (phase !== "complete" && phase !== "restored")) return;
      gsap.fromTo(
        ".analysis-ring-track",
        { rotation: -90 },
        {
          rotation: 270,
          transformOrigin: "50% 50%",
          duration: 0.65,
          ease: "power2.inOut",
          clearProps: "transform",
        },
      );
      gsap.fromTo(
        arc.current,
        { strokeDashoffset: 18 },
        {
          strokeDashoffset: 0,
          duration: 0.65,
          ease: "power2.inOut",
          clearProps: "strokeDashoffset",
        },
      );
      gsap.from(".analysis-ring-mark", {
        scale: 0.55,
        opacity: 0,
        duration: 0.3,
        delay: 0.12,
        ease: "back.out(1.4)",
      });
    },
    { scope: ring, dependencies: [phase, motion], revertOnUpdate: true },
  );
  const label = {
    running: "Processed",
    complete: "Analyzed",
    restored: "Restored",
    unsupported: "No supported files",
    partial: "Partially analyzed",
    failed: "Incomplete",
    cancelled: "Cancelled",
  }[phase];
  const Mark = {
    running: null,
    complete: Check,
    restored: Check,
    unsupported: null,
    partial: TriangleAlert,
    failed: X,
    cancelled: CircleMinus,
  }[phase];
  return (
    <div className="analyze-summary">
      {outcomes && phase !== "running" && <p role="status">{outcomes}</p>}
      <div
        className="analysis-ring"
        data-phase={phase}
        ref={ring}
        role="img"
        aria-label={`${label}: ${count} of ${total}${phase === "running" ? `, ${Math.round(ratio * 100)} percent` : ""}`}
      >
        <svg
          className="analysis-ring-track"
          viewBox="0 0 120 120"
          aria-hidden="true"
        >
          <circle cx="60" cy="60" r="53" />
          <circle
            ref={arc}
            cx="60"
            cy="60"
            r="53"
            pathLength="100"
            strokeDasharray="100"
            strokeDashoffset={100 - ratio * 100}
          />
        </svg>
        <div className="analysis-ring-label" aria-hidden="true">
          {Mark && <Mark className="analysis-ring-mark" />}
          <span ref={number}>
            {phase === "running"
              ? `${Math.round(ratio * 100)}%`
              : `${success} / ${total}`}
          </span>
          {phase !== "running" && <small>{label}</small>}
        </div>
      </div>
      <div className="analysis-category-cards" ref={cards}>
        {top.map(({ name, count, icon }) => {
          const Icon = icons[icon];
          const tone =
            [...name].reduce(
              (hash, char) => (hash * 31 + char.codePointAt(0)!) >>> 0,
              0,
            ) % 5;
          return (
            <button
              type="button"
              className="analysis-category-card"
              data-category-card
              data-flip-id={name}
              data-category-tone={tone}
              key={name}
              aria-pressed={active === name}
              onClick={() => filter(active === name ? undefined : name)}
            >
              <Icon aria-hidden="true" />
              <span>{name}</span>
              <strong className="category-count" data-count={count}>
                {count.toLocaleString()}
              </strong>
            </button>
          );
        })}
        {others.length > 0 && (
          <div
            className="analysis-others"
            data-category-card
            data-flip-id="others-card"
          >
            <button
              type="button"
              className="discover-icon"
              ref={othersTrigger}
              aria-haspopup="dialog"
              aria-pressed={others.some(({ name }) => name === active)}
              onClick={() => othersDialog.current?.showModal()}
            >
              <Ellipsis aria-hidden="true" />
              <span>Others</span>
              <strong
                className="category-count"
                data-count={others.reduce((sum, item) => sum + item.count, 0)}
              >
                {others
                  .reduce((sum, item) => sum + item.count, 0)
                  .toLocaleString()}
              </strong>
            </button>
          </div>
        )}
      </div>
      <dialog
        ref={othersDialog}
        className="workflow-dialog"
        aria-labelledby={othersTitle}
        onClose={() => othersTrigger.current?.focus()}
      >
        <h2 id={othersTitle}>Other categories</h2>
        <div className="analysis-other-list">
          {others.map(({ name, count }) => (
            <button
              key={name}
              type="button"
              aria-pressed={name === active}
              onClick={() => {
                filter(active === name ? undefined : name);
                othersDialog.current?.close();
              }}
            >
              {name}
              <span>{count}</span>
            </button>
          ))}
        </div>
        <button
          type="button"
          className="dialog-close"
          onClick={() => othersDialog.current?.close()}
        >
          Close
        </button>
      </dialog>
    </div>
  );
}
