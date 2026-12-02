#!/usr/bin/env python3
"""Summarize an isolated Movroot benchmark catalog without modifying it."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import sqlite3

PREFIX = "movroot-benchmark "
TOKEN_COLUMNS = ("input_tokens", "cached_input_tokens", "output_tokens", "reasoning_tokens")


def accounting(rows):
    return {
        "possible_sends": sum(row["dispatched_at"] is not None for row in rows),
        "attempts_with_usage": sum(row["accounting_state"] == "reconciled" for row in rows),
        "outstanding_attempts": sum(row["accounting_state"] == "outstanding" for row in rows),
        "estimated_nanodollars": sum(row["estimated_nanos"] or 0 for row in rows),
        "outstanding_nanodollars": sum(row["reserve_nanos"] for row in rows
                                       if row["accounting_state"] == "outstanding"),
        "tokens": {field: {"total": sum(row[field] or 0 for row in rows),
                           "reported_attempts": sum(row[field] is not None for row in rows)}
                   for field in TOKEN_COLUMNS},
    }


def trace_events(path):
    events = {}
    if path:
        with path.open(encoding="utf-8", errors="replace") as log:
            for line in log:
                if line.startswith(PREFIX):
                    event = json.loads(line[len(PREFIX):])
                    events.setdefault(event["attempt"], {})[event["event"]] = event
    return events


def transport(rows, events, elapsed):
    changes, statuses, retries = Counter(), Counter(), 0
    starts = paired = retry_after = 0
    for row in rows:
        entry = events.get(row["id"], {})
        start, end = entry.get("start"), entry.get("end")
        if start:
            starts += 1
            retries += bool((start["fields"] or {}).get("retry"))
        if end:
            if end["fields"]["status"] is not None:
                statuses[end["fields"]["status"]] += 1
            retry_after += end["fields"].get("retryAfterSeconds") is not None
        if start and end:
            paired += 1
            # Use the monotonic dispatch duration and the wall-clock start.
            duration = end["fields"]["elapsedMs"]
            if duration:
                changes[start["atMs"]] += 1
                changes[start["atMs"] + duration] -= 1
    active = peak = busy_ms = 0
    last = 0
    for timestamp, change in sorted(changes.items()):
        busy_ms += active * (timestamp - last)
        active += change
        peak = max(peak, active)
        last = timestamp
    return {
        "observed_starts": starts, "paired_starts": paired, "http_statuses": dict(statuses),
        "observed_429": statuses[429], "retry_after_responses": retry_after, "observed_file_retries": retries,
        "peak_concurrency": peak if paired else None,
        "average_concurrency": busy_ms / elapsed if elapsed and paired else None,
    }


def organization(db, workspace, attempts):
    values = []
    for run in db.execute("SELECT * FROM organization_runs WHERE workspace_id=? ORDER BY started_at,id",
                          (workspace,)):
        folders = db.execute("""
            SELECT f.* FROM organization_folders f JOIN organization_plans p ON p.id=f.plan_id
            WHERE p.run_id=?
        """, (run["id"],)).fetchall()
        by_id = {f["id"]: f for f in folders}

        def folder_segments(target):
            segments, seen = [], set()
            while target in by_id and target not in seen:
                seen.add(target)
                folder = by_id[target]
                segments.append(folder["segment"])
                target = folder["parent_id"]
            return list(reversed(segments))

        moves = renames = unknown_moves = 0
        for item in db.execute("""
            SELECT i.*, m.display_name, m.location_json FROM organization_items i
            JOIN organization_members m ON m.run_id=i.run_id AND m.ordinal=i.member_ordinal
            WHERE i.run_id=? AND i.disposition='place' AND i.decision <> 'rejected'
        """, (run["id"],)):
            target = item["edited_folder_id"] if item["destination_edited"] else item["target_folder_id"]
            location = json.loads(item["location_json"] or "null")
            if target:
                if isinstance(location, list) and location and target in by_id:
                    moves += location[:-1] != folder_segments(target)
                else:
                    unknown_moves += 1
            stem = item["edited_stem"] or item["suggested_stem"]
            if item["use_stem"] and stem and stem != Path(item["display_name"]).stem:
                renames += 1
        values.append({"run": run["id"], "state": run["state"],
                       "elapsed_ms": elapsed_ms(run), "proposed_folders": sum(f["kind"] == "create" for f in folders),
                       "proposed_moves": moves if unknown_moves == 0 else None,
                       "moves_without_location": unknown_moves, "proposed_renames": renames,
                       "accounting": accounting([a for a in attempts if a["organization_run"] == run["id"]])})
    return values


def elapsed_ms(run):
    return run["finished_at"] - run["started_at"] if run["finished_at"] is not None else None


def summarize(db, workspace, events):
    scan = db.execute("SELECT * FROM discovery_runs WHERE workspace_id=? ORDER BY file_count DESC,id DESC LIMIT 1",
                      (workspace,)).fetchone()
    if scan is None:
        raise ValueError("the selected workspace has no recorded discovery")
    files = db.execute("SELECT display_name,size_bytes FROM discovery_run_files WHERE scan_id=?",
                       (scan["id"],)).fetchall()
    runs = db.execute("SELECT * FROM analysis_runs WHERE workspace_id=? ORDER BY started_at,id",
                      (workspace,)).fetchall()
    outcomes = {}
    rank = {"provider": 2, "cache": 1}
    cache_uses = 0
    for item in db.execute("""
        SELECT i.state,
               CASE WHEN i.representation<>'metadata' THEN i.completion_source END completion_source,
               CASE WHEN i.representation='metadata' AND i.state='succeeded' THEN 'metadataSummary' ELSE i.failure_code END failure_code,
               v.file_id
        FROM analysis_run_items i JOIN analysis_runs r ON r.id=i.run_id
        JOIN file_versions v ON v.id=i.file_version_id WHERE r.workspace_id=?
        ORDER BY r.started_at,r.id,i.ordinal
    """, (workspace,)):
        cache_uses += item["completion_source"] == "cache"
        prior = outcomes.get(item["file_id"])
        if prior is None or rank.get(item["completion_source"], 0) >= rank.get(prior["completion_source"], 0):
            outcomes[item["file_id"]] = item
    counts = Counter()
    skips = Counter()
    for item in outcomes.values():
        source = item["completion_source"]
        state = item["state"]
        if item["failure_code"] == "metadataSummary":
            counts["metadata_summaries"] += 1
        else:
            counts[source if source in rank else state] += 1
            if state == "skipped":
                skips[item["failure_code"] or "unspecified"] += 1
    attempts = db.execute("""
        SELECT a.*,r.id AS analysis_run,i.representation,s.run_id AS organization_run FROM inference_attempts a
        LEFT JOIN analysis_run_items i ON i.id=a.run_item_id
        LEFT JOIN analysis_runs r ON r.id=i.run_id
        LEFT JOIN organization_steps s ON s.id=a.organization_step_id
        LEFT JOIN organization_runs o ON o.id=s.run_id
        WHERE r.workspace_id=? OR o.workspace_id=? OR a.search_process_id IS NOT NULL
        ORDER BY a.reserved_at,a.id
    """, (workspace, workspace)).fetchall()
    file_attempts = [a for a in attempts if a["analysis_run"] and a["representation"] != "metadata"]
    metadata_attempts = [a for a in attempts if a["representation"] == "metadata"]
    search_attempts = [a for a in attempts if a["search_process_id"]]
    intervals = sorted((r["started_at"], r["finished_at"]) for r in runs if r["finished_at"] is not None)
    elapsed = end = 0
    for start, finish in intervals:
        elapsed += max(0, finish - max(end, start))
        end = max(end, finish)
    fresh = counts["provider"]
    file_money = accounting(file_attempts)
    per_file = file_money["estimated_nanodollars"] / 1e9 / fresh if fresh else None
    return {
        "workspace": workspace, "discovery": {"scan": scan["id"], "status": scan["status"],
            "files": scan["file_count"], "known_bytes": sum(f["size_bytes"] or 0 for f in files),
            "unknown_file_sizes": sum(f["size_bytes"] is None for f in files),
            "types": dict(Counter(Path(f["display_name"]).suffix.lower() or "(none)" for f in files))},
        "analysis": {"runs": [{"id": r["id"], "state": r["state"], "elapsed_ms": elapsed_ms(r),
                              "stop_reason": r["stop_reason"]} for r in runs],
            "outcomes": dict(counts), "skipped_reasons": dict(skips),
            "fresh": fresh, "cache_hits": cache_uses, "cache_only_files": counts["cache"], "elapsed_ms": elapsed,
            "files_per_second": fresh * 1000 / elapsed if elapsed else None,
            "estimated_usd_per_fresh_file": per_file,
            "estimated_usd_per_1000_fresh_files": per_file * 1000 if per_file is not None else None,
            "accounting": file_money, "transport": transport(file_attempts, events, elapsed),
            **({"metadata_summary_accounting": accounting(metadata_attempts)} if metadata_attempts else {})},
        "organization": organization(db, workspace, attempts),
        "search": [{"attempt": a["id"], "latency_ms": events.get(a["id"], {}).get("published", {})
                    .get("fields", {}).get("elapsedMs"), "accounting": accounting([a])} for a in search_attempts],
        "total_accounting": accounting(attempts),
        "total_transport": transport(attempts, events, None),
    }


def markdown(report):
    discovery, analysis = report["discovery"], report["analysis"]
    transport_stats, total = analysis["transport"], report["total_accounting"]
    lines = ["# Movroot benchmark evidence", "",
             "Results from the supplied catalog. USD figures based on recorded usage are estimates.",
             "Search attempts include the entire isolated catalog. Concurrency and 429 counts reflect observed transport events.",
             "", "| Metric | Value |", "| --- | --- |"]
    metrics = {
        "Commit": report["commit"], "Installer SHA-256": report["installer_sha256"],
        "Corpus manifest SHA-256": report["corpus_manifest_sha256"],
        "Discovered files": discovery["files"], "Discovered bytes": discovery["known_bytes"],
        "Formats": ", ".join(f"{name} ({n})" for name, n in sorted(discovery["types"].items())),
        "Fresh published analyses": analysis["fresh"], "Cache reuse events": analysis["cache_hits"],
        "Terminal outcomes": str(analysis["outcomes"]), "Skipped reasons": str(analysis["skipped_reasons"]),
        "Active analysis seconds": analysis["elapsed_ms"] / 1000, "Fresh files/s": analysis["files_per_second"],
        "Possible API sends": total["possible_sends"], "Tokens": str(total["tokens"]),
        "Observed API starts": report["total_transport"]["observed_starts"] if report["trace_supplied"] else None,
        "Observed HTTP 429s": report["total_transport"]["observed_429"] if report["trace_supplied"] else None,
        "Observed retries": transport_stats["observed_file_retries"] if report["trace_supplied"] else None,
        "Peak analysis concurrency": transport_stats["peak_concurrency"],
        "Average analysis concurrency": transport_stats["average_concurrency"],
        "Estimated total USD": total["estimated_nanodollars"] / 1e9,
        "Provider-reported attributable USD": report["provider_usd"],
        "Outstanding USD": total["outstanding_nanodollars"] / 1e9,
        "Estimated USD per fresh file": analysis["estimated_usd_per_fresh_file"],
        "Estimated USD per 1,000 fresh files": analysis["estimated_usd_per_1000_fresh_files"],
    }
    for name, value in metrics.items():
        lines.append(f"| {name} | {'Unavailable' if value is None else value} |")
    lines += ["", "## Organization", ""]
    for org in report["organization"]:
        lines.append(f"- {org['state']} in {org['elapsed_ms']} ms. {org['proposed_folders']} folders, "
                     f"{org['proposed_moves']} moves and {org['proposed_renames']} renames. "
                     f"Estimated USD {org['accounting']['estimated_nanodollars'] / 1e9:.9f}.")
    lines += ["", "## Search", ""]
    for index, search in enumerate(report["search"], 1):
        lines.append(f"- Query {index}. {search['latency_ms']} ms end-to-end. "
                     f"Estimated USD {search['accounting']['estimated_nanodollars'] / 1e9:.9f}.")
    lines += ["", "See the JSON report for run status, accounting details and trace coverage."]
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("catalog", type=Path)
    parser.add_argument("--workspace", help="Required when the catalog contains multiple workspaces")
    parser.add_argument("--trace", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--commit")
    parser.add_argument("--installer-sha256")
    parser.add_argument("--manifest", type=Path)
    parser.add_argument("--provider-usd", type=str, help="Dashboard-attributed USD, copied exactly")
    args = parser.parse_args()
    outputs = [args.out / "results.json", args.out / "report.md"]
    if any(path.resolve() == args.catalog.resolve() for path in outputs):
        parser.error("report output would overwrite the input catalog")
    with sqlite3.connect(args.catalog.resolve().as_uri() + "?mode=ro", uri=True) as db:
        db.row_factory = sqlite3.Row
        db.execute("BEGIN")
        workspaces = [r[0] for r in db.execute("SELECT DISTINCT workspace_id FROM discovery_runs")]
        if not args.workspace and len(workspaces) != 1:
            parser.error("supply --workspace, preferably from an isolated benchmark catalog")
        report = summarize(db, args.workspace or workspaces[0], trace_events(args.trace))
    report.update({"version": 1, "trace_supplied": args.trace is not None, "commit": args.commit,
                   "installer_sha256": args.installer_sha256, "provider_usd": args.provider_usd,
                   "corpus_manifest_sha256": hashlib.sha256(args.manifest.read_bytes()).hexdigest()
                   if args.manifest else None})
    args.out.mkdir(parents=True, exist_ok=True)
    for path, content in zip(outputs, (json.dumps(report, indent=2) + "\n", markdown(report))):
        with path.open("x", encoding="utf-8") as output:
            output.write(content)


if __name__ == "__main__":
    main()
