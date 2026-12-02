import type { ReactNode } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";

export function Pagination({
  count,
  size,
  page,
  onPage,
}: {
  count: number;
  size: number;
  page: number;
  onPage: (page: number) => void;
}) {
  const pages = Math.ceil(count / size);
  if (pages <= 1) return null;
  return (
    <PageControls
      label="Pages"
      range={`${page * size + 1}–${Math.min(count, (page + 1) * size)} of ${count.toLocaleString()}`}
      indicator={`${page + 1} / ${pages}`}
      onPrevious={page > 0 ? () => onPage(page - 1) : undefined}
      onNext={page + 1 < pages ? () => onPage(page + 1) : undefined}
    />
  );
}

export function PageControls({
  label,
  range,
  pageSizeControl,
  indicator,
  onPrevious,
  onNext,
}: {
  label: string;
  range?: string;
  pageSizeControl?: ReactNode;
  indicator: string;
  onPrevious?: () => void;
  onNext?: () => void;
}) {
  return (
    <nav className="collection-pages" aria-label={label}>
      <span>{range}</span>
      {pageSizeControl}
      <button
        type="button"
        aria-label="Previous page"
        title="Previous page"
        disabled={!onPrevious}
        onClick={onPrevious}
      >
        <ChevronLeft aria-hidden="true" size={16} />
      </button>
      <span className="page-indicator">{indicator}</span>
      <button
        type="button"
        aria-label="Next page"
        title="Next page"
        disabled={!onNext}
        onClick={onNext}
      >
        <ChevronRight aria-hidden="true" size={16} />
      </button>
    </nav>
  );
}
