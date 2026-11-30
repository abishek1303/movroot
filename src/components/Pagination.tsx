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
    <nav className="collection-pages" aria-label="Pages">
      <span>
        {page * size + 1}–{Math.min(count, (page + 1) * size)} of{" "}
        {count.toLocaleString()}
      </span>
      <button
        type="button"
        aria-label="Previous page"
        disabled={!page}
        onClick={() => onPage(page - 1)}
      >
        <ChevronLeft aria-hidden="true" size={16} />
      </button>
      <span
        className="page-indicator"
        aria-label={`Page ${page + 1} of ${pages}`}
      >
        {page + 1} / {pages}
      </span>
      <button
        type="button"
        aria-label="Next page"
        disabled={page + 1 >= pages}
        onClick={() => onPage(page + 1)}
      >
        <ChevronRight aria-hidden="true" size={16} />
      </button>
    </nav>
  );
}
