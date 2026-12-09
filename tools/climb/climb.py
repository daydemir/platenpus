#!/usr/bin/env python3
from __future__ import annotations

import argparse
import concurrent.futures
import datetime as dt
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
STATE_DIR = REPO_ROOT / ".climb-state"
GATE_FILE = STATE_DIR / "gate_state.json"
RUNS_FILE = STATE_DIR / "runs.jsonl"
BEST_FILE = STATE_DIR / "best.json"
BRIEF_FILE = STATE_DIR / "next_brief.md"

SPRINT_START_UTC = "2026-12-09T06:46:00Z"
SPRINT_DURATION_SECONDS = 20 * 3600
POST_SPRINT_COOLDOWN_SECONDS = 3 * 3600
TARGET_SCORE = 9.5

ACTIVE_CATEGORIES = [
    "code_quality",
    "cli_driven_architecture",
    "info_architecture_simplicity",
    "functionality_and_parity",
    "scanner_and_archive_integrity",
]

UI_CATEGORIES = [
    "design_and_visuals",
    "accessibility",
]

CODING_PRINCIPLES = (
    "DRY, functional, lean, clean, simple. Hard cuts, not band-aids. "
    "No fallbacks unless explicitly asked. Fail fast. Compile-time type safe. "
    "CLI-driven (core logic in CLIs, UI on top, use CLI to make sure everything works end to end with tests before building any UI). "
    "No loose strings. Minimize global mutable state, side effects, nil checks, force-unwraps. "
    "Changes should simplify, not complicate. Less code, while maintaining readability, is always better. "
    "Strict type safe enums for choices. Removing code beats adding code. Zero comments in source code. "
    "Root out bugs and recurring waste where they live instead of stepping around them."
)


def utc_now() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc)


def iso_z(t: dt.datetime) -> str:
    return t.astimezone(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_iso(s: str) -> dt.datetime:
    return dt.datetime.strptime(s, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=dt.timezone.utc)


def load_gate_state() -> dict:
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    if GATE_FILE.exists():
        return json.loads(GATE_FILE.read_text())
    start = parse_iso(SPRINT_START_UTC)
    state = {
        "sprint_start_utc": iso_z(start),
        "unthrottled_until_utc": iso_z(start + dt.timedelta(seconds=SPRINT_DURATION_SECONDS)),
        "post_sprint_cooldown_seconds": POST_SPRINT_COOLDOWN_SECONDS,
        "last_grade_at_utc": None,
        "total_grade_runs": 0,
        "current_stage": 1,
    }
    GATE_FILE.write_text(json.dumps(state, indent=2) + "\n")
    return state


def save_gate_state(state: dict) -> None:
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    GATE_FILE.write_text(json.dumps(state, indent=2) + "\n")


def gate_status(state: dict, now: dt.datetime | None = None) -> dict:
    now = now or utc_now()
    unthrottled_until = parse_iso(state["unthrottled_until_utc"])
    in_sprint = now < unthrottled_until
    last_raw = state.get("last_grade_at_utc")
    if in_sprint or not last_raw:
        allowed = True
        wait_seconds = 0
        next_allowed = iso_z(now)
    else:
        last_t = parse_iso(last_raw)
        cooldown = int(state.get("post_sprint_cooldown_seconds", POST_SPRINT_COOLDOWN_SECONDS))
        next_t = last_t + dt.timedelta(seconds=cooldown)
        wait_seconds = max(0, int((next_t - now).total_seconds()))
        allowed = wait_seconds == 0
        next_allowed = iso_z(next_t)
    return {
        "now_utc": iso_z(now),
        "mode": "sprint_unthrottled" if in_sprint else "throttled_3h_gate",
        "sprint_remaining_seconds": max(0, int((unthrottled_until - now).total_seconds())),
        "grade_allowed_now": allowed,
        "cooldown_wait_seconds": wait_seconds,
        "next_allowed_utc": next_allowed,
        "total_grade_runs": state.get("total_grade_runs", 0),
        "current_stage": state.get("current_stage", 1),
    }


def run_cmd(cmd: list[str], cwd: pathlib.Path = REPO_ROOT, timeout: int = 300) -> tuple[int, str, str]:
    env = os.environ.copy()
    env["PATH"] = f"/opt/homebrew/bin:/usr/local/bin:{pathlib.Path.home()}/.cargo/bin:{pathlib.Path.home()}/.local/bin:" + env.get("PATH", "")
    proc = subprocess.run(cmd, cwd=str(cwd), capture_output=True, text=True, timeout=timeout, env=env)
    return proc.returncode, proc.stdout, proc.stderr


def scan_rust_hygiene() -> dict:
    crates_dir = REPO_ROOT / "crates"
    if not crates_dir.exists():
        return {"ok": False, "error": "crates/ directory missing", "sloc": 0, "comment_hits": [], "unwrap_hits": []}
    comment_hits: list[str] = []
    unwrap_hits: list[str] = []
    sloc = 0
    comment_re = re.compile(r"(^|[^:])//|/\*")
    unwrap_re = re.compile(r"\.(unwrap|expect)\s*\(|panic!\s*\(")
    for path in sorted(crates_dir.rglob("*.rs")):
        rel = str(path.relative_to(REPO_ROOT))
        in_test_file = "/tests/" in rel
        lines = path.read_text().splitlines()
        in_cfg_test = False
        for idx, line in enumerate(lines, start=1):
            stripped = line.strip()
            if stripped:
                sloc += 1
            if comment_re.search(line):
                comment_hits.append(f"{rel}:{idx}: {stripped[:100]}")
            if stripped.startswith("#[cfg(test)]"):
                in_cfg_test = True
            if not in_test_file and not in_cfg_test and unwrap_re.search(line):
                unwrap_hits.append(f"{rel}:{idx}: {stripped[:100]}")
    return {
        "ok": len(comment_hits) == 0 and len(unwrap_hits) == 0 and sloc > 0,
        "sloc": sloc,
        "comment_hits": comment_hits[:25],
        "unwrap_hits": unwrap_hits[:25],
    }


def run_tier1_check() -> dict:
    checks: dict[str, dict] = {}
    hygiene = scan_rust_hygiene()
    checks["rust_hygiene"] = hygiene

    for name, cmd in [
        ("cargo_fmt", ["cargo", "fmt", "--all", "--", "--check"]),
        ("cargo_clippy", ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]),
        ("cargo_test", ["cargo", "test", "--workspace"]),
    ]:
        rc, out, err = run_cmd(cmd)
        checks[name] = {
            "ok": rc == 0,
            "rc": rc,
            "tail": (out + "\n" + err).strip()[-2000:],
        }

    e2e_ok = False
    e2e_detail: dict = {}
    if checks["cargo_test"]["ok"]:
        with tempfile.TemporaryDirectory(prefix="platenpus-e2e-") as td:
            rc1, out1, err1 = run_cmd(["cargo", "run", "-q", "-p", "platenpus-cli", "--", "--root", td, "demo-box"])
            rc2, out2, err2 = run_cmd(["cargo", "run", "-q", "-p", "platenpus-cli", "--", "--root", td, "verify"])
            rc3, out3, err3 = run_cmd(["cargo", "run", "-q", "-p", "platenpus-cli", "--", "density", "--transmittance", "0.08", "--base-transmittance", "0.8"])
            density_ok = False
            try:
                d_json = json.loads(out3)
                val = float(d_json.get("relative_optical_density", -999))
                density_ok = abs(val - 1.0) < 1e-6
            except Exception:
                density_ok = False
            e2e_ok = rc1 == 0 and rc2 == 0 and rc3 == 0 and density_ok
            e2e_detail = {
                "ok": e2e_ok,
                "demo_box_rc": rc1,
                "verify_rc": rc2,
                "density_rc": rc3,
                "density_exact_1_0": density_ok,
                "verify_stdout": out2.strip()[:1000],
                "errors": (err1 + "\n" + err2 + "\n" + err3).strip()[:1000],
            }
    checks["cli_e2e_demo_box"] = e2e_detail if e2e_detail else {"ok": False, "skipped": True}

    all_ok = all(v.get("ok", False) for v in checks.values())
    rc_sha, sha_out, _ = run_cmd(["git", "rev-parse", "--short", "HEAD"])
    return {
        "ok": all_ok,
        "git_sha": sha_out.strip() if rc_sha == 0 else "unknown",
        "sloc": hygiene.get("sloc", 0),
        "checks": checks,
    }


def collect_code_snapshot(max_bytes: int = 120000) -> str:
    parts: list[str] = []
    used = 0
    crates_dir = REPO_ROOT / "crates"
    if crates_dir.exists():
        for path in sorted(list(crates_dir.rglob("Cargo.toml")) + list(crates_dir.rglob("*.rs"))):
            rel = path.relative_to(REPO_ROOT)
            body = path.read_text()
            chunk = f"=== {rel} ===\n{body}\n"
            if used + len(chunk) > max_bytes:
                parts.append(f"=== {rel} (truncated) ===\n")
                break
            parts.append(chunk)
            used += len(chunk)
    return "\n".join(parts)


def build_grader_prompt(tier1: dict, include_ui: bool) -> str:
    cats = ACTIVE_CATEGORIES + (UI_CATEGORIES if include_ui else [])
    cat_list = ", ".join(cats)
    snapshot = collect_code_snapshot()
    return f"""You are an independent, blind, adversarial software quality, architecture, and product grader.

User's overarching goal:
"the best desktop app (macOS, Windows, and Linux) in the world for scanning old photos and using any scanner to do so, built according to our coding principles — sequentially piece by piece, CLI first."

Mandatory Coding Principles:
{CODING_PRINCIPLES}

Grading instructions:
- Grade strictly and honestly on a 0.0 to 10.0 scale for EVERY category: {cat_list}.
- Do NOT inflate scores. A solid Stage 1 CLI foundation should be scored honestly against production perfection (e.g., missing real hardware/imaging/UI stages should reflect truthfully in functionality_and_parity while Stage 1 code quality, info architecture, and CLI-driven design are graded rigorously on what is built).
- Inspect every line of source code below for violations of the coding principles: comments, loose strings, unnecessary abstractions, bloated code, unwrap/expect/panic, fallbacks, unclear CLI UX, or contract gaps.
- Return ONLY a single valid JSON object (no markdown fences, no prose outside JSON) with this exact schema:
{{
  "categories": {{
    "<category_name>": {{
      "score": 0.0,
      "rationale": "concrete cited reason"
    }}
  }},
  "overall_verdict": "pass" | "request_changes",
  "blocking_findings": [
    {{
      "severity": "blocking" | "material" | "minor",
      "category": "<category_name>",
      "location": "file:symbol or area",
      "issue": "exact concrete problem",
      "fix": "exact concrete minimal fix or code to delete"
    }}
  ],
  "highest_leverage_next_step": "single concrete next step for the builder"
}}

Tier 1 Deterministic Check Output:
{json.dumps(tier1, indent=2)}

Current Rust Workspace Source Snapshot:
{snapshot}
"""


def invoke_darma_grader(label: str, instances: list[str], model: str, effort: str, prompt_path: pathlib.Path, images: list[str]) -> dict:
    last_err = ""
    for inst in instances:
        cmd = [
            "darma", "t3", "run",
            "--instance", inst,
            "--model", model,
            "--effort", effort,
            "--access", "read",
            "--prompt", str(prompt_path),
            "--workdir", str(REPO_ROOT),
            "--timeout", "900",
        ]
        for img in images:
            cmd.extend(["--image", img])
        rc, out, err = run_cmd(cmd, timeout=960)
        if rc == 0:
            try:
                meta = json.loads(out.strip().splitlines()[-1])
                res_path = pathlib.Path(meta["result"])
                raw = res_path.read_text().strip()
                m = re.search(r"\{[\s\S]*\}", raw)
                parsed = json.loads(m.group(0) if m else raw)
                return {
                    "ok": True,
                    "grader": label,
                    "instance": inst,
                    "model": model,
                    "effort": effort,
                    "result": parsed,
                }
            except Exception as exc:
                last_err = f"parse error from {inst}: {exc} | raw={out[:400]}"
                continue
        last_err = f"{inst} rc={rc}: {err.strip()[:400]}"
        if "SUBSCRIPTION_LIMIT" in err:
            continue
        break
    return {"ok": False, "grader": label, "model": model, "error": last_err}


def run_dual_grade(images: list[str], include_ui: bool, force: bool = False) -> dict:
    state = load_gate_state()
    gstat = gate_status(state)
    if not gstat["grade_allowed_now"] and not force:
        return {"skipped": True, "reason": "cooldown_active", "gate": gstat}

    tier1 = run_tier1_check()
    if not tier1["ok"]:
        return {"skipped": True, "reason": "tier1_failed", "tier1": tier1, "gate": gstat}

    prompt_text = build_grader_prompt(tier1, include_ui=include_ui)
    STATE_DIR.mkdir(parents=True, exist_ok=True)
    prompt_file = STATE_DIR / "last_grader_prompt.txt"
    prompt_file.write_text(prompt_text)

    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        f_opus = pool.submit(
            invoke_darma_grader,
            "opus",
            ["claude-personal", "claude-suelio"],
            "claude-opus-5-5",
            "high",
            prompt_file,
            images,
        )
        f_neon = pool.submit(
            invoke_darma_grader,
            "neon",
            ["antigravity"],
            "gemini-4-neon",
            "high",
            prompt_file,
            [],
        )
        r_opus = f_opus.result()
        r_neon = f_neon.result()

    now_str = iso_z(utc_now())
    if r_opus["ok"] or r_neon["ok"]:
        state["last_grade_at_utc"] = now_str
        state["total_grade_runs"] = int(state.get("total_grade_runs", 0)) + 1
        save_gate_state(state)

    cats = ACTIVE_CATEGORIES + (UI_CATEGORIES if include_ui else [])
    min_score = 10.0
    all_target_met = r_opus["ok"] and r_neon["ok"]
    blocking_all: list[dict] = []
    summary_scores: dict[str, dict[str, float]] = {}

    for g in (r_opus, r_neon):
        if not g["ok"]:
            all_target_met = False
            continue
        res = g["result"]
        g_scores: dict[str, float] = {}
        for c in cats:
            sc = float(res.get("categories", {}).get(c, {}).get("score", 0.0))
            g_scores[c] = sc
            min_score = min(min_score, sc)
            if sc < TARGET_SCORE:
                all_target_met = False
        summary_scores[g["grader"]] = g_scores
        for f in res.get("blocking_findings", []):
            if f.get("severity") == "blocking":
                all_target_met = False
            blocking_all.append({"grader": g["grader"], **f})

    record = {
        "timestamp_utc": now_str,
        "git_sha": tier1["git_sha"],
        "sloc": tier1["sloc"],
        "gate_mode": gstat["mode"],
        "summary_scores": summary_scores,
        "min_category_score": min_score if summary_scores else 0.0,
        "goal_met": all_target_met,
        "opus": r_opus,
        "neon": r_neon,
    }
    with RUNS_FILE.open("a") as fh:
        fh.write(json.dumps(record) + "\n")

    brief_lines = [
        f"# Next DeepSeek Climb Brief (after {tier1['git_sha']} @ {now_str})",
        f"SLOC: {tier1['sloc']} | Min score: {record['min_category_score']:.2f}",
        "",
        "## Priority Findings From Blind Graders",
    ]
    for item in blocking_all[:20]:
        brief_lines.append(
            f"- [{item.get('severity','?')}] ({item.get('category','?')}) {item.get('location','?')}: {item.get('issue','')} -> FIX: {item.get('fix','')}"
        )
    for g in (r_opus, r_neon):
        if g["ok"]:
            brief_lines.append(f"\nNext step ({g['grader']}): {g['result'].get('highest_leverage_next_step','')}")
    BRIEF_FILE.write_text("\n".join(brief_lines) + "\n")
    return record


def main() -> int:
    parser = argparse.ArgumentParser(prog="climb", description="Platenpus stateful climb & dual-grader CLI")
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("status")
    sub.add_parser("check")
    p_grade = sub.add_parser("grade")
    p_grade.add_argument("--image", action="append", default=[])
    p_grade.add_argument("--ui", action="store_true")
    p_grade.add_argument("--force", action="store_true")

    args = parser.parse_args()
    if args.cmd == "status":
        print(json.dumps(gate_status(load_gate_state()), indent=2))
        return 0
    if args.cmd == "check":
        res = run_tier1_check()
        print(json.dumps(res, indent=2))
        return 0 if res["ok"] else 1
    if args.cmd == "grade":
        res = run_dual_grade(args.image, args.ui, args.force)
        print(json.dumps(res, indent=2))
        return 0 if not res.get("skipped") else 2
    return 1


if __name__ == "__main__":
    sys.exit(main())
