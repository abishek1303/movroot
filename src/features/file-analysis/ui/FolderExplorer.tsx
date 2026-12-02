import { useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ExclusionChange } from "../../discovery/application/contracts";
import { Ban, ChevronRight, Undo2 } from "lucide-react";
import type { BrowserFile } from "./FilesystemBrowser";
import { FileTypeIcon, fileSize } from "./FilesystemBrowser";
import { gsap } from "../../../components/motion/engine";
import { fileVisualKind } from "../../../components/motion/Artwork";

export type ExplorerFile = { file: BrowserFile; name: string; status?: string };
export type ExplorerFolder = {
  id: string;
  name: string;
  folders: ExplorerFolder[];
  files: ExplorerFile[];
  canExclude?: boolean;
};
export function folderPath(
  root: ExplorerFolder,
  locations: Map<string, ExplorerFolder>,
  parts: string[],
) {
  let parent = root;
  let path = "";
  for (const name of parts) {
    path = path ? path + "/" + name : name;
    let folder = locations.get(path);
    if (!folder) {
      folder = { id: "current:" + path, name, folders: [], files: [] };
      locations.set(path, folder);
      parent.folders.push(folder);
    }
    parent = folder;
  }
  return parent;
}

type FileId = BrowserFile["fileId"];
type Row = {
  key: string;
  depth: number;
  parent?: string;
  folder?: ExplorerFolder;
  leaf?: ExplorerFile;
  inheritedExclusion?: boolean;
};
const rowHeight = 34;
const overscan = 6;

export function FolderExplorer({
  root,
  label,
  searching,
  exclusions,
  showSizes,
  inspected,
  onInspect,
  autoExpand,
  animation,
  layout,
}: {
  root: ExplorerFolder;
  label?: string;
  searching: boolean;
  exclusions?: {
    files: ReadonlySet<FileId>;
    explicitFiles: ReadonlySet<FileId>;
    folders: ReadonlySet<string>;
    disabled: boolean;
    update(change: ExclusionChange): void;
  };
  showSizes?: boolean;
  inspected?: FileId;
  onInspect?(file: FileId): void;
  autoExpand?: ReadonlySet<string>;
  animation?: object;
  layout?: object;
}) {
  const [expanded, setExpanded] = useState(() => new Map<string, boolean>());
  const [searchCollapsed, setSearchCollapsed] = useState<Set<string>>(
    new Set(),
  );
  const isOpen = (id: string) =>
    searching
      ? !searchCollapsed.has(id)
      : (expanded.get(id) ?? (id === root.id || autoExpand?.has(id) === true));
  const viewport = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(340);
  const [focused, setFocused] = useState<string>();
  const requested = useRef<string | undefined>(undefined);
  const excludedFolders = exclusions?.folders;
  const outline = useMemo(() => {
    // A contiguous group of file children needs one range. Only the viewport
    // materializes individual rows, even when an open folder has many files.
    type Range = { start: number } & (
      | { row: Row }
      | {
          files: ExplorerFile[];
          depth: number;
          parent: string;
          inheritedExclusion: boolean;
        }
    );
    const ranges: Range[] = [];
    const foldersByKey = new Map<string, number>();
    let length = 0;
    function walk(
      folder: ExplorerFolder,
      depth: number,
      parent?: string,
      inheritedExclusion = false,
    ) {
      const key = "folder:" + folder.id;
      foldersByKey.set(key, length);
      ranges.push({
        start: length++,
        row: { key, depth, parent, folder, inheritedExclusion },
      });
      if (
        !(searching
          ? !searchCollapsed.has(folder.id)
          : (expanded.get(folder.id) ??
            (folder.id === root.id || autoExpand?.has(folder.id) === true)))
      )
        return;
      const folders = [...folder.folders].sort((a, b) =>
        a.name.localeCompare(b.name),
      );
      const excluded =
        inheritedExclusion || excludedFolders?.has(folder.id) === true;
      for (const child of folders) walk(child, depth + 1, key, excluded);
      if (folder.files.length) {
        ranges.push({
          start: length,
          files: folder.files,
          depth: depth + 1,
          parent: key,
          inheritedExclusion: excluded,
        });
        length += folder.files.length;
      }
    }
    walk(root, 0);
    return {
      length,
      at(index: number): Row | undefined {
        if (index < 0 || index >= length) return;
        let low = 0;
        let high = ranges.length;
        while (low + 1 < high) {
          const mid = Math.floor((low + high) / 2);
          if (ranges[mid].start <= index) low = mid;
          else high = mid;
        }
        const range = ranges[low];
        if ("row" in range) return range.row;
        const leaf = range.files[index - range.start];
        return {
          key: "file:" + leaf.file.fileId,
          depth: range.depth,
          parent: range.parent,
          leaf,
          inheritedExclusion: range.inheritedExclusion,
        };
      },
      index(key: string) {
        if (key.startsWith("folder:")) return foldersByKey.get(key) ?? -1;
        const fileId = key.slice(5);
        for (const range of ranges) {
          if (!("files" in range)) continue;
          const offset = range.files.findIndex(
            ({ file }) => file.fileId === fileId,
          );
          if (offset >= 0) return range.start + offset;
        }
        return -1;
      },
    };
  }, [root, expanded, searching, searchCollapsed, autoExpand, excludedFolders]);

  useLayoutEffect(() => {
    const element = viewport.current;
    if (!element) return;
    const observe = new ResizeObserver(() => setHeight(element.clientHeight));
    observe.observe(element);
    return () => observe.disconnect();
  }, []);

  const first = Math.max(
    0,
    Math.min(Math.floor(top / rowHeight), outline.length - 1) - overscan,
  );
  const end = Math.min(
    outline.length,
    first + Math.ceil(height / rowHeight) + overscan * 2,
  );
  const windowRows = Array.from({ length: end - first }, (_, offset) =>
    outline.at(first + offset)!,
  );
  const focusedOffset = windowRows.findIndex(({ key }) => key === focused);
  const tabIndex = first + Math.max(0, focusedOffset);

  useLayoutEffect(() => {
    if (!requested.current) return;
    const target = Array.from(
      viewport.current?.querySelectorAll<HTMLElement>("[data-explorer-key]") ??
        [],
    ).find((element) => element.dataset.explorerKey === requested.current);
    target?.focus({ preventScroll: true });
    requested.current = undefined;
  }, [focused, first, end]);

  const previousOutline = useRef<typeof outline | undefined>(undefined);
  const previousLayout = useRef<object | undefined>(undefined);
  const visibleRows = useRef(new Map<string, number>());
  const tweens = useRef(new Map<HTMLElement, gsap.core.Tween>());
  const lastAnimation = useRef<
    | {
        batch: object;
        open: typeof expanded;
        searchOpen: typeof searchCollapsed;
      }
    | undefined
  >(undefined);
  useLayoutEffect(() => {
    const animations = tweens.current;
    return () => {
      for (const [element, tween] of animations) {
        tween.kill();
        gsap.set(element, { clearProps: "transform,opacity" });
      }
      animations.clear();
    };
  }, []);
  useLayoutEffect(() => {
    const region = viewport.current;
    if (!region) return;
    if (layout && previousLayout.current !== layout && region.scrollTop > 0) {
      const index = Math.floor(region.scrollTop / rowHeight);
      const anchor = previousOutline.current?.at(index);
      const next = anchor && outline.index(anchor.key);
      if (next !== undefined && next >= 0 && next !== index) {
        region.scrollTop += (next - index) * rowHeight;
        setTop(region.scrollTop);
      }
    }
    previousLayout.current = layout;
    previousOutline.current = outline;

    const animations = tweens.current;
    for (const [element, tween] of animations) {
      if (animation && region.contains(element)) continue;
      tween.kill();
      gsap.set(element, { clearProps: "transform,opacity" });
      animations.delete(element);
    }
    const prior = lastAnimation.current;
    const animate =
      animation &&
      region.clientHeight &&
      (prior?.batch !== animation ||
        prior.open !== expanded ||
        prior.searchOpen !== searchCollapsed);
    if (animation && region.clientHeight)
      lastAnimation.current = {
        batch: animation,
        open: expanded,
        searchOpen: searchCollapsed,
      };
    else lastAnimation.current = undefined;

    const nextVisible = new Map<string, number>();
    let inserted = 0;
    for (const row of region.querySelectorAll<HTMLElement>(".explorer-row")) {
      const key = row.dataset.explorerKey!;
      const offset = Number.parseFloat(row.style.top) - region.scrollTop;
      if (offset + rowHeight <= 0 || offset >= region.clientHeight) continue;
      nextVisible.set(key, offset);
      if (!animate || (animations.size >= 14 && !animations.has(row))) continue;
      const previous = visibleRows.current.get(key);
      if (
        previous === offset ||
        (previous === undefined && key === `folder:${root.id}`)
      )
        continue;
      const entering = previous === undefined;
      const y = entering
        ? -9
        : previous - offset + Number(gsap.getProperty(row, "y"));
      const opacity = entering ? 0 : Number(gsap.getProperty(row, "opacity"));
      const x = entering
        ? key.startsWith("file:")
          ? -15
          : -10
        : Number(gsap.getProperty(row, "x"));
      animations.get(row)?.kill();
      const tween = gsap.fromTo(
        row,
        { x, y: gsap.utils.clamp(-68, 68, y), opacity },
        {
          x: 0,
          y: 0,
          opacity: 1,
          duration: entering ? 0.32 : 0.28,
          delay: entering ? Math.min(inserted++, 10) * 0.016 : 0,
          ease: "power2.out",
          clearProps: "transform,opacity",
          onComplete: () => animations.delete(row),
        },
      );
      animations.set(row, tween);
    }
    visibleRows.current = nextVisible;
  }, [
    animation,
    expanded,
    height,
    layout,
    outline,
    root.id,
    searchCollapsed,
    top,
  ]);

  function go(index: number) {
    const row = outline.at(index);
    const element = viewport.current;
    if (!element || !row) return;
    const y = index * rowHeight;
    if (y < element.scrollTop) element.scrollTop = y;
    else if (y + rowHeight > element.scrollTop + element.clientHeight)
      element.scrollTop = y + rowHeight - element.clientHeight;
    setTop(element.scrollTop);
    setFocused(row.key);
    requested.current = row.key;
  }

  function toggle(id: string) {
    if (searching) {
      setSearchCollapsed((previous) => {
        const next = new Set(previous);
        if (!next.delete(id)) next.add(id);
        return next;
      });
    } else {
      const open = !isOpen(id);
      setExpanded((previous) => new Map(previous).set(id, open));
    }
  }

  return (
    <div className="folder-explorer">
      <div
        className="explorer-viewport"
        ref={viewport}
        onScroll={(event) => setTop(event.currentTarget.scrollTop)}
      >
        <div
          role="tree"
          aria-label={
            label ?? (showSizes ? "Current folders" : "Proposed folders")
          }
          style={{ height: outline.length * rowHeight }}
        >
          {windowRows.map(
            (
              { folder, leaf, key, depth, parent, inheritedExclusion },
              offset,
            ) => {
              const index = first + offset;
              const name = folder?.name ?? leaf?.name;
              const target = folder?.canExclude
                ? { kind: "folder" as const, id: folder.id }
                : leaf
                  ? { kind: "file" as const, id: leaf.file.fileId }
                  : undefined;
              const explicit = folder
                ? exclusions?.folders.has(folder.id)
                : leaf && exclusions?.explicitFiles.has(leaf.file.fileId);
              const excluded =
                inheritedExclusion ||
                explicit ||
                (leaf && exclusions?.files.has(leaf.file.fileId));
              const canToggle = exclusions && target && (!excluded || explicit);
              const action = explicit ? `Include ${name}` : `Exclude ${name}`;
              return (
                <div
                  key={key}
                  role="treeitem"
                  aria-level={depth + 1}
                  aria-expanded={folder ? isOpen(folder.id) : undefined}
                  aria-selected={
                    leaf && onInspect
                      ? inspected === leaf.file.fileId
                      : undefined
                  }
                  aria-label={name}
                  data-excluded={excluded ? true : undefined}
                  data-inspected={
                    leaf && inspected === leaf.file.fileId ? true : undefined
                  }
                  data-explorer-key={key}
                  className="explorer-row browser-row"
                  tabIndex={index === tabIndex ? 0 : -1}
                  style={{
                    top: index * rowHeight,
                    height: rowHeight,
                    paddingInlineStart: 8 + depth * 14,
                  }}
                  onFocus={() => setFocused(key)}
                  onClick={() => {
                    if (folder) toggle(folder.id);
                    else if (leaf) onInspect?.(leaf.file.fileId);
                  }}
                  onKeyDown={(event) => {
                    if (event.target !== event.currentTarget) return;
                    switch (event.key) {
                      case "ArrowDown":
                        go(index + 1);
                        break;
                      case "ArrowUp":
                        go(index - 1);
                        break;
                      case "Home":
                        go(0);
                        break;
                      case "End":
                        go(outline.length - 1);
                        break;
                      case "ArrowRight":
                        if (folder && !isOpen(folder.id)) toggle(folder.id);
                        else if (outline.at(index + 1)?.parent === key)
                          go(index + 1);
                        break;
                      case "ArrowLeft":
                        if (folder && isOpen(folder.id)) toggle(folder.id);
                        else if (parent) go(outline.index(parent));
                        break;
                      case "ContextMenu":
                      case "F10":
                        if (event.key === "F10" && !event.shiftKey) return;
                        event.currentTarget
                          .querySelector<HTMLButtonElement>(
                            ".explorer-exclusion",
                          )
                          ?.focus();
                        break;
                      case " ":
                        if (folder) toggle(folder.id);
                        else if (leaf) onInspect?.(leaf.file.fileId);
                        break;
                      case "Enter":
                        if (folder) toggle(folder.id);
                        else if (leaf) onInspect?.(leaf.file.fileId);
                        break;
                      default:
                        return;
                    }
                    event.preventDefault();
                  }}
                >
                  <span
                    className="explorer-chevron"
                    data-open={folder && isOpen(folder.id)}
                  >
                    {folder && <ChevronRight aria-hidden="true" size={14} />}
                  </span>
                  {folder ? (
                    <span className="folder-icon" aria-hidden="true" />
                  ) : (
                    leaf && (
                      <FileTypeIcon
                        tone={fileVisualKind(leaf.file.extension)}
                      />
                    )
                  )}
                  <span
                    className="explorer-name"
                    title={folder?.name ?? leaf?.name}
                  >
                    {folder?.name ?? leaf?.name}
                  </span>
                  {leaf?.status && <small>{leaf.status}</small>}
                  {excluded && <small>Excluded</small>}
                  {leaf && showSizes && leaf.file.sizeBytes !== undefined && (
                    <small>{fileSize(leaf.file.sizeBytes)}</small>
                  )}
                  {canToggle && (
                    <button
                      className="explorer-exclusion workflow-icon-button"
                      type="button"
                      aria-label={action}
                      title={
                        explicit
                          ? "Include in analysis"
                          : "Exclude from analysis"
                      }
                      tabIndex={index === tabIndex ? 0 : -1}
                      disabled={exclusions.disabled}
                      onClick={(event) => {
                        event.stopPropagation();
                        exclusions.update({ ...target, excluded: !explicit });
                      }}
                    >
                      {explicit ? (
                        <Undo2 aria-hidden="true" />
                      ) : (
                        <Ban aria-hidden="true" />
                      )}
                    </button>
                  )}
                </div>
              );
            },
          )}
        </div>
      </div>
    </div>
  );
}
