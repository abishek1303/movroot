import { useRef } from "react";
import { FileGlyph, FolderGlyph } from "../../../components/motion/Artwork";
import { gsap, useGSAP } from "../../../components/motion/engine";

const lanes = [
  { kind: "image", x: 29, y: 41, curve: "C 77 -33 109 -18 176 29" },
  { kind: "pdf", x: 52, y: 78, curve: "C 58 -19 103 -18 153 -8" },
  { kind: "text", x: 26, y: 117, curve: "C 75 13 114 2 179 -47" },
] as const;

export function ProposalLoading({ motion }: { motion: boolean }) {
  const artwork = useRef<SVGSVGElement>(null);
  useGSAP(
    () => {
      if (!motion) return;
      const files =
        artwork.current?.querySelectorAll<SVGGElement>(".proposal-file");
      const timeline = gsap.timeline({ repeat: -1, repeatDelay: 0.65 });
      files?.forEach((file, index) => {
        timeline
          .to(
            file,
            {
              motionPath: { path: `M 0 0 ${lanes[index].curve}` },
              duration: 1.18,
              ease: "power2.inOut",
            },
            index * 0.22,
          )
          .to(
            file,
            { opacity: 0, scale: 0.45, duration: 0.28 },
            0.9 + index * 0.22,
          );
      });
      timeline.from(
        ".proposal-branch",
        {
          y: 7,
          scale: 0.85,
          opacity: 0.45,
          stagger: 0.11,
          duration: 0.45,
          ease: "power2.out",
          transformOrigin: "50% 50%",
        },
        0.78,
      );
    },
    { scope: artwork, dependencies: [motion], revertOnUpdate: true },
  );

  return (
    <div className="proposal-loading">
      <svg ref={artwork} viewBox="0 0 300 150" aria-hidden="true">
        <g fill="none" stroke="var(--accent)" strokeWidth="1" opacity=".48">
          {lanes.map(({ kind, x, y, curve }) => (
            <path
              key={kind}
              transform={`translate(${x} ${y})`}
              d={`M 0 0 ${curve}`}
            />
          ))}
          <path d="M225 85v15m-34 14v-14h68v14" />
        </g>
        <g transform="translate(191 121) scale(.51)">
          <g className="proposal-branch">
            <FolderGlyph tone="image" />
          </g>
        </g>
        <g transform="translate(259 121) scale(.51)">
          <g className="proposal-branch">
            <FolderGlyph tone="pdf" />
          </g>
        </g>
        <g transform="translate(225 64) scale(1.14)">
          <g className="proposal-branch">
            <FolderGlyph />
          </g>
        </g>
        {lanes.map(({ kind, x, y }) => (
          <g key={kind} transform={`translate(${x} ${y})`}>
            <g className="proposal-file">
              <FileGlyph kind={kind} />
            </g>
          </g>
        ))}
      </svg>
      <p role="status">Organizing your files…</p>
    </div>
  );
}
