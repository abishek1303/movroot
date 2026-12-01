import { useLayoutEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import type { BrowserFile } from "./FilesystemBrowser";
import { FileTypeIcon, fileSize } from "./FilesystemBrowser";
import { fileVisualKind } from "../../../components/motion/Artwork";

export type ExplorerFile = { file: BrowserFile; name: string; status?: string };
export type ExplorerFolder = {
  id: string;
  name: string;
  folders: ExplorerFolder[];
  files: ExplorerFile[];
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
};
const rowHeight = 34;
const overscan = 6;

export function FolderExplorer({
  root,
  label,
  searching,
  selection,
  inspected,
  onInspect,
  header,
}: {
  root: ExplorerFolder;
  label?: string;
  searching: boolean;
  selection?: {
    selected: Set<FileId>;
    descendants: Map<string, FileId[]>;
    disabled: boolean;
    update(ids: FileId[], checked: boolean): void;
  };
  inspected?: FileId;
  onInspect?(file: FileId): void;
  header?: ReactNode;
}) {
  const [expanded, setExpanded] = useState(() => new Set([root.id]));
  const [searchCollapsed, setSearchCollapsed] = useState<Set<string>>(
    new Set(),
  );
  const isOpen = (id: string) =>
    searching ? !searchCollapsed.has(id) : expanded.has(id);
  const viewport = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(340);
  const [focused, setFocused] = useState<string>();
  const requested = useRef<string | undefined>(undefined);
  const rows = useMemo(() => {
    const result: Row[] = [];
    function walk(folder: ExplorerFolder, depth: number, parent?: string) {
      const key = "folder:" + folder.id;
      result.push({ key, depth, parent, folder });
      if (
        !(searching ? !searchCollapsed.has(folder.id) : expanded.has(folder.id))
      )
        return;
      const folders = [...folder.folders].sort((a, b) =>
        a.name.localeCompare(b.name),
      );
      for (const child of folders) walk(child, depth + 1, key);
      for (const leaf of folder.files)
        result.push({
          key: "file:" + leaf.file.fileId,
          depth: depth + 1,
          parent: key,
          leaf,
        });
    }
    walk(root, 0);
    return result;
  }, [root, expanded, searching, searchCollapsed]);

  useLayoutEffect(() => {
    const element = viewport.current;
    if (!element) return;
    const observe = new ResizeObserver(() => setHeight(element.clientHeight));
    observe.observe(element);
    return () => observe.disconnect();
  }, []);

  const first = Math.max(
    0,
    Math.min(Math.floor(top / rowHeight), rows.length - 1) - overscan,
  );
  const end = Math.min(
    rows.length,
    first + Math.ceil(height / rowHeight) + overscan * 2,
  );
  const focusIndex = rows.findIndex(({ key }) => key === focused);
  const tabIndex = focusIndex >= first && focusIndex < end ? focusIndex : first;

  useLayoutEffect(() => {
    if (!requested.current) return;
    const target = Array.from(
      viewport.current?.querySelectorAll<HTMLElement>("[data-explorer-key]") ??
        [],
    ).find((element) => element.dataset.explorerKey === requested.current);
    target?.focus({ preventScroll: true });
    requested.current = undefined;
  }, [focused, first, end]);

  function go(index: number) {
    const row = rows[index];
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
    const update = searching ? setSearchCollapsed : setExpanded;
    update((previous) => {
      const next = new Set(previous);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  }

  return (
    <div className="folder-explorer">
      {header}
      <div
        className="explorer-viewport"
        ref={viewport}
        onScroll={(event) => setTop(event.currentTarget.scrollTop)}
      >
        <div
          role="tree"
          aria-label={
            label ?? (selection ? "Current folders" : "Proposed folders")
          }
          style={{ height: rows.length * rowHeight }}
        >
          {rows
            .slice(first, end)
            .map(({ folder, leaf, key, depth, parent }, offset) => {
              const index = first + offset;
              const ids = folder
                ? (selection?.descendants.get(folder.id) ?? [])
                : leaf
                  ? [leaf.file.fileId]
                  : [];
              const checked = Boolean(
                ids.length && ids.every((id) => selection?.selected.has(id)),
              );
              const mixed =
                !checked && ids.some((id) => selection?.selected.has(id));
              return (
                <div
                  key={key}
                  role="treeitem"
                  aria-level={depth + 1}
                  aria-expanded={folder ? isOpen(folder.id) : undefined}
                  aria-selected={
                    leaf && !selection && onInspect
                      ? inspected === leaf.file.fileId
                      : undefined
                  }
                  aria-checked={
                    selection ? (mixed ? "mixed" : checked) : undefined
                  }
                  aria-label={folder?.name ?? leaf?.name}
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
                        go(rows.length - 1);
                        break;
                      case "ArrowRight":
                        if (folder && !isOpen(folder.id)) toggle(folder.id);
                        else if (rows[index + 1]?.parent === key) go(index + 1);
                        break;
                      case "ArrowLeft":
                        if (folder && isOpen(folder.id)) toggle(folder.id);
                        else if (parent)
                          go(rows.findIndex((row) => row.key === parent));
                        break;
                      case " ":
                        if (selection && !selection.disabled && ids.length)
                          selection.update(ids, !checked);
                        else if (!selection && leaf)
                          onInspect?.(leaf.file.fileId);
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
                  {selection && (
                    <input
                      type="checkbox"
                      tabIndex={-1}
                      data-selection-id={leaf?.file.fileId}
                      aria-label={`Select ${folder?.name ?? leaf?.name}`}
                      disabled={selection.disabled || !ids.length}
                      checked={checked}
                      ref={(input) => {
                        if (input) input.indeterminate = mixed;
                      }}
                      onClick={(event) => event.stopPropagation()}
                      onChange={(event) =>
                        selection.update(ids, event.currentTarget.checked)
                      }
                    />
                  )}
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
                  {leaf && selection && leaf.file.sizeBytes !== undefined && (
                    <small>{fileSize(leaf.file.sizeBytes)}</small>
                  )}
                </div>
              );
            })}
        </div>
      </div>
    </div>
  );
}
