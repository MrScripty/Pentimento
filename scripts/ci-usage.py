"""Report time spent on a revision, including cancelled jobs and reruns."""

import argparse
from collections import Counter
from datetime import datetime
from decimal import Decimal, InvalidOperation
import json
from pathlib import Path
import subprocess


def query(endpoint, items):
    text = subprocess.check_output(
        ["gh", "api", endpoint, "--paginate", "--jq", items + " | @json"], text=True
    )
    return (json.loads(line) for line in text.splitlines())


def fetch(revision):
    sha = subprocess.check_output(
        ["git", "rev-parse", "--verify", "--end-of-options", revision + "^{commit}"],
        text=True,
    ).strip()
    repo = "repos/{owner}/{repo}/actions/runs"
    for run in query(f"{repo}?head_sha={sha}&per_page=100", ".workflow_runs[].id"):
        yield from query(f"{repo}/{run}/jobs?filter=all&per_page=100", ".jobs[]")


def read_files(paths):
    for path in paths:
        yield from json.loads(path.read_text(encoding="utf-8"))["jobs"]


def records(jobs):
    seen = set()
    for job in jobs:
        if job["id"] in seen or job["status"] != "completed":
            continue
        seen.add(job["id"])
        if not job["started_at"] or not job["completed_at"]:
            continue
        start = datetime.fromisoformat(job["started_at"])
        finish = datetime.fromisoformat(job["completed_at"])
        labels = "+".join(sorted(job["labels"])) or "unassigned"
        seconds = max(0, int((finish - start).total_seconds()))
        yield start, finish, labels, seconds, job


def prices(items, parser):
    result = {}
    for item in items:
        key, sep, amount = item.partition("=")
        try:
            rate = Decimal(amount)
            if not key or not sep or not rate.is_finite() or rate < 0:
                raise ValueError
        except (ValueError, InvalidOperation):
            parser.error("Expected --rate <runner-label>=<nonnegative-cost-per-minute>")
        result[key] = rate
    return result


def report(rows, rates):
    seconds = Counter()
    lines = []
    for start, finish, runner, duration, job in sorted(rows, key=lambda row: row[0]):
        seconds[runner] += duration
        lines.append(
            f"{job['run_id']} {runner} {job['name']} {job['conclusion']} {duration / 60:.2f} min"
        )
    if not lines:
        return "No finished jobs with timestamps."
    for runner, elapsed in sorted(seconds.items()):
        line = f"{runner} total {elapsed / 60:.2f} runner-minutes"
        if runner in rates:
            line += f", estimated cost {rates[runner] * elapsed / 60:.2f}"
        lines.append(line)
    lines.append(f"Total {sum(seconds.values()) / 60:.2f} runner-minutes")
    return "\n".join(lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument(
        "--revision", default="HEAD", help="Local revision to look up with gh"
    )
    source.add_argument(
        "--files", type=Path, nargs="+", help="Saved GitHub jobs responses"
    )
    parser.add_argument(
        "--rate", action="append", default=[], help="Cost per minute by runner label"
    )
    args = parser.parse_args()
    rates = prices(args.rate, parser)
    jobs = read_files(args.files) if args.files else fetch(args.revision)
    print(report(records(jobs), rates))
