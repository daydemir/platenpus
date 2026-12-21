#!/usr/bin/env python3
from __future__ import annotations

import argparse
import concurrent.futures
import datetime as dt
import enum
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
STATE_DIR = pathlib.Path.home() / ".local" / "share" / "platenpus-climb"
GATE_FILE = STATE_DIR / "gate_state.json"
RUNS_FILE = STATE_DIR / "runs.jsonl"
BRIEF_FILE = STATE_DIR / "next_brief.md"

SPRINT_START_UTC = "2026-12-09T06:46:00Z"
SPRINT_DURATION_SECONDS = 20 * 3600
POST_SPRINT_COOLDOWN_SECONDS = 3 * 3600
TARGET_SCORE = 9.5
MAX_FINDINGS_PER_GRADER = 6


class Stage(enum.IntEnum):
    CLI_CORE = 1
    ACQUISITION = 2
    COLOR_RESTORATION = 3
    ENRICHMENT = 4
    EXPORT = 5
    DESKTOP_UI = 6


class Category(str, enum.Enum):
    CODE_QUALITY = "code_quality"
    ARCHITECTURE_AND_CONTRACTS = "architecture_and_contracts"
    TEST_RIGOR = "test_rigor"
    STAGE_PRODUCT = "stage_product"


class Severity(str, enum.Enum):
    BLOCKING = "blocking"
    MATERIAL = "material"


class Gate(str, enum.Enum):
    FMT = "fmt"
    CLIPPY = "clippy"
    TESTS = "tests"
    NO_COMMENTS = "no_comments"
    NO_PANIC_PATHS = "no_panic_paths"
    NO_ESCAPE_HATCHES = "no_escape_hatches"
    CLI_JSON_CONTRACT = "cli_json_contract"
    INTEGRITY_DRILLS = "integrity_drills"
    CLEAN_TREE = "clean_tree"
    BACKS_PRESERVED = "backs_preserved"
    PADDED_BIT_DEPTH_REJECTED = "padded_bit_depth_rejected"
    VIRTUAL_SCANNER_MATRIX = "virtual_scanner_matrix"
    BENCH_BUDGET = "bench_budget"
    OUTSIDE_MASK_IDENTITY = "outside_mask_identity"
    DETERMINISTIC_RENDER = "deterministic_render"
    UNVALIDATED_IR_DISABLED = "unvalidated_ir_disabled"
    OFFLINE_ENRICHMENT = "offline_enrichment"
    MODEL_LICENSES = "model_licenses"
    NO_AUTO_CONFIRM = "no_auto_confirm"
    LOST_ACK_IDEMPOTENT = "lost_ack_idempotent"
    FIELD_ACCOUNTING = "field_accounting"
    XMP_ROUND_TRIP = "xmp_round_trip"
    KEYBOARD_ONLY_FLOWS = "keyboard_only_flows"
    ACCESSIBILITY_TREE = "accessibility_tree"
    SCALABLE_TEXT_AND_REDUCED_MOTION = "scalable_text_and_reduced_motion"
    SWITCH_LATENCY_P95 = "switch_latency_p95"
    PACKAGED_LAUNCH = "packaged_launch"


GATE_SINCE = {
    Gate.FMT: Stage.CLI_CORE,
    Gate.CLIPPY: Stage.CLI_CORE,
    Gate.TESTS: Stage.CLI_CORE,
    Gate.NO_COMMENTS: Stage.CLI_CORE,
    Gate.NO_PANIC_PATHS: Stage.CLI_CORE,
    Gate.NO_ESCAPE_HATCHES: Stage.CLI_CORE,
    Gate.CLI_JSON_CONTRACT: Stage.CLI_CORE,
    Gate.INTEGRITY_DRILLS: Stage.CLI_CORE,
    Gate.CLEAN_TREE: Stage.CLI_CORE,
    Gate.BACKS_PRESERVED: Stage.ACQUISITION,
    Gate.PADDED_BIT_DEPTH_REJECTED: Stage.ACQUISITION,
    Gate.VIRTUAL_SCANNER_MATRIX: Stage.ACQUISITION,
    Gate.BENCH_BUDGET: Stage.ACQUISITION,
    Gate.OUTSIDE_MASK_IDENTITY: Stage.COLOR_RESTORATION,
    Gate.DETERMINISTIC_RENDER: Stage.COLOR_RESTORATION,
    Gate.UNVALIDATED_IR_DISABLED: Stage.COLOR_RESTORATION,
    Gate.OFFLINE_ENRICHMENT: Stage.ENRICHMENT,
    Gate.MODEL_LICENSES: Stage.ENRICHMENT,
    Gate.NO_AUTO_CONFIRM: Stage.ENRICHMENT,
    Gate.LOST_ACK_IDEMPOTENT: Stage.EXPORT,
    Gate.FIELD_ACCOUNTING: Stage.EXPORT,
    Gate.XMP_ROUND_TRIP: Stage.EXPORT,
    Gate.KEYBOARD_ONLY_FLOWS: Stage.DESKTOP_UI,
    Gate.ACCESSIBILITY_TREE: Stage.DESKTOP_UI,
    Gate.SCALABLE_TEXT_AND_REDUCED_MOTION: Stage.DESKTOP_UI,
    Gate.SWITCH_LATENCY_P95: Stage.DESKTOP_UI,
    Gate.PACKAGED_LAUNCH: Stage.DESKTOP_UI,
}

RUBRIC = {
    Category.CODE_QUALITY: (
        "What lints cannot see: duplication, dead or speculative code, needless abstraction, "
        "fallbacks and defaults that hide failure, a string or serde_json::Value where an enum or "
        "newtype belongs, avoidable side effects, band-aids. Name the code to delete."
    ),
    Category.ARCHITECTURE_AND_CONTRACTS: (
        "One small mental model. Core logic lives in the library; the CLI only parses into types "
        "and prints. Each concept has one type, one schema and one owner. Commands, errors and "
        "contracts are obvious from --help and the types. Any UI holds no logic."
    ),
    Category.TEST_RIGOR: (
        "Tests would catch a wrong implementation: tamper, races, malformed input, boundaries and "
        "crashes are attacked through the public CLI and library. No masked assertions, no test "
        "that restates the implementation, no stub or fixture standing in for a feature."
    ),
}

STAGE_PRODUCT = {
    Stage.CLI_CORE: (
        "Archive integrity and truthfulness. Original bytes are immutable, the ledger is "
        "tamper-evident, a crash, unplug or lost acknowledgment leaves a verifiable or explicitly "
        "recoverable archive, nothing is silently dropped, and no record states anything that was "
        "not measured."
    ),
    Stage.ACQUISITION: (
        "Acquisition, crop and pairing. Every claimed path (ImageCaptureCore, eSCL, WIA/TWAIN, "
        "standalone SANE CLI, file and watch-folder ingest) really acquires, reports effective bit "
        "depth and IR honestly, and leaves vendor software working after cancel or unplug. "
        "Multi-photo split, edge-only deskew and front/back pairing answer 'ambiguous' rather than "
        "guess, and keep every back, blank ones included."
    ),
    Stage.COLOR_RESTORATION: (
        "Color, film physics and restoration. Inversion is physical (relative density -log10(T/T_b), "
        "dye crosstalk, print curves), IR cleaning is off wherever it is unvalidated, pixels outside "
        "the declared repair mask are byte-identical, and nothing invents faces or detail or erases grain."
    ),
    Stage.ENRICHMENT: (
        "Local enrichment. Dates are EDTF with honest precision, transcription is kept apart from "
        "interpretation, every suggestion carries its evidence and stays suggested until a person "
        "confirms it, face clusters never merge identities silently, and nothing leaves the machine."
    ),
    Stage.EXPORT: (
        "Export and receipts. Each destination (Apple Photos, Google Photos, Immich, MWG 2.0 "
        "folder) accounts for every item and field as visible, accepted, normalized, unsupported, "
        "dropped or unobservable. A retry after a lost acknowledgment creates no duplicate. "
        "Credentials never enter the archive."
    ),
    Stage.DESKTOP_UI: (
        "Desktop craft, from the screenshots and recordings supplied. The blast radius of a bulk "
        "edit is clear before commit, provenance is inspectable and a mistake is undone in one "
        "step, photo and handwriting are legible side by side, a 40-item batch flows by keyboard "
        "without losing focus, suggested and confirmed states are unmistakable, and there is no "
        "dashboard clutter."
    ),
}

SCORE_ANCHORS = (
    "10: nothing to delete or fix in this stage's slice of a best-in-the-world product. "
    "9.5: cosmetic residue only. 8: sound, with a few material issues. "
    "6: works, with principle violations throughout; also the ceiling for any category holding a blocking finding. "
    "4: wrong in a way that risks user data or states a falsehood. 2: stub or fabrication."
)

GRADER_RULES = (
    "Score each category against the active stage only, never against later stages. "
    "Tier 1 gates are already proven; do not re-litigate them. "
    f"Return at most {MAX_FINDINGS_PER_GRADER} findings, blocking first, each a concrete deletion or fix, "
    "and exactly one highest-leverage next step of one sentence."
)

CODING_PRINCIPLES = (
    "DRY, functional, lean, clean, simple. Hard cuts, not band-aids. "
    "No fallbacks unless explicitly asked. Fail fast. Compile-time type safe. "
    "CLI-driven (core logic in CLIs, UI on top, use CLI to make sure everything works end to end with tests before building any UI). "
    "No loose strings. Minimize global mutable state, side effects, nil checks, force-unwraps. "
    "Changes should simplify, not complicate. Less code, while maintaining readability, is always better. "
    "Strict type safe enums for choices. Removing code beats adding code. Zero comments in source code. "
    "Root out bugs and recurring waste where they live instead of stepping around them."
)


def active_gates(stage: Stage) -> list[Gate]:
    return [gate for gate, since in GATE_SINCE.items() if since <= stage]


def category_rubric(stage: Stage) -> dict[Category, str]:
    return {**RUBRIC, Category.STAGE_PRODUCT: STAGE_PRODUCT[stage]}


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
    legacy = REPO_ROOT / ".climb-state" / "gate_state.json"
    if legacy.exists():
        data = json.loads(legacy.read_text())
        GATE_FILE.write_text(json.dumps(data, indent=2) + "\n")
        return data
    start = parse_iso(SPRINT_START_UTC)
    state = {
        "sprint_start_utc": iso_z(start),
        "unthrottled_until_utc": iso_z(start + dt.timedelta(seconds=SPRINT_DURATION_SECONDS)),
        "post_sprint_cooldown_seconds": POST_SPRINT_COOLDOWN_SECONDS,
        "last_grade_at_utc": None,
        "total_grade_runs": 0,
        "current_stage": int(Stage.CLI_CORE),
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
    stage = Stage(int(state.get("current_stage", 1)))
    return {
        "now_utc": iso_z(now),
        "mode": "sprint_unthrottled" if in_sprint else "throttled_3h_gate",
        "sprint_remaining_seconds": max(0, int((unthrottled_until - now).total_seconds())),
        "grade_allowed_now": allowed,
        "cooldown_wait_seconds": wait_seconds,
        "next_allowed_utc": next_allowed,
        "total_grade_runs": state.get("total_grade_runs", 0),
        "current_stage": int(stage),
        "current_stage_name": stage.name,
        "active_gates": [g.value for g in active_gates(stage)],
        "state_dir": str(STATE_DIR),
    }


def run_cmd(cmd: list[str], cwd: pathlib.Path = REPO_ROOT, timeout: int = 300) -> tuple[int, str, str]:
    env = os.environ.copy()
    env["PATH"] = f"/opt/homebrew/bin:/usr/local/bin:{pathlib.Path.home()}/.cargo/bin:{pathlib.Path.home()}/.local/bin:" + env.get("PATH", "")
    proc = subprocess.run(cmd, cwd=str(cwd), capture_output=True, text=True, timeout=timeout, env=env)
    return proc.returncode, proc.stdout, proc.stderr


def test_gate(package: str, *targets: str, filter: str | None = None, exact: bool = False) -> dict:
    cmd = ["cargo", "test", "-p", package]
    for target in targets:
        cmd.extend(["--test", target])
    if filter is not None:
        cmd.extend(["--", filter])
        if exact:
            cmd.append("--exact")
    rc, out, err = run_cmd(cmd)
    ran_test = not exact or f"test {filter} ... ok" in out
    return {"ok": rc == 0 and ran_test, "rc": rc, "tail": (out + "\n" + err).strip()[-1800:]}


def scan_rust_gates() -> dict:
    crates_dir = REPO_ROOT / "crates"
    if not crates_dir.exists():
        return {"sloc": 0, "no_comments": {"ok": False}, "no_panic_paths": {"ok": False}, "no_escape_hatches": {"ok": False}}
    comment_hits: list[str] = []
    panic_hits: list[str] = []
    escape_hits: list[str] = []
    sloc = 0
    comment_re = re.compile(r"(^|[^:])//|/\*")
    panic_re = re.compile(r"\.(unwrap|expect)\s*\(|panic!\s*\(")
    escape_re = re.compile(r"#\[allow\(|#\[ignore\]|todo!\s*\(|unimplemented!\s*\(|unreachable!\s*\(|\bunsafe\b|dbg!\s*\(")
    for path in sorted(crates_dir.rglob("*.rs")):
        rel = str(path.relative_to(REPO_ROOT))
        in_test_file = "tests" in path.relative_to(crates_dir).parts
        in_cfg_test = False
        for idx, line in enumerate(path.read_text().splitlines(), start=1):
            stripped = line.strip()
            if stripped:
                sloc += 1
            if comment_re.search(line):
                comment_hits.append(f"{rel}:{idx}: {stripped[:100]}")
            if stripped.startswith("#[cfg(test)]"):
                in_cfg_test = True
            if not in_test_file and not in_cfg_test and panic_re.search(line):
                panic_hits.append(f"{rel}:{idx}: {stripped[:100]}")
            if escape_re.search(line):
                escape_hits.append(f"{rel}:{idx}: {stripped[:100]}")
    return {
        "sloc": sloc,
        "no_comments": {"ok": len(comment_hits) == 0 and sloc > 0, "hits": comment_hits[:20]},
        "no_panic_paths": {"ok": len(panic_hits) == 0 and sloc > 0, "hits": panic_hits[:20]},
        "no_escape_hatches": {"ok": len(escape_hits) == 0 and sloc > 0, "hits": escape_hits[:20]},
    }


def run_cli_integrity_drills() -> tuple[dict, dict]:
    with tempfile.TemporaryDirectory(prefix="platenpus-drill-") as td:
        td_path = pathlib.Path(td)
        arch = td_path / "archive"
        f_a = td_path / "dir_a" / "scan.tif"
        f_b = td_path / "dir_b" / "scan.tif"
        f_a.parent.mkdir(parents=True, exist_ok=True)
        f_b.parent.mkdir(parents=True, exist_ok=True)
        f_a.write_bytes(b"II*\x00front_payload_alpha")
        f_b.write_bytes(b"II*\x00back_payload_beta")

        def cli(*args: str) -> tuple[int, str, str]:
            return run_cmd(["cargo", "run", "-q", "-p", "platenpus-cli", "--", *args])

        rc_init, out_init, _ = cli("--root", str(arch), "init")
        rc_i1, out_i1, _ = cli(
            "--root", str(arch), "ingest",
            "--source", str(f_a), "--capture-id", "cap_1", "--batch-id", "batch_1",
            "--side", "front",
        )
        rc_i2, out_i2, _ = cli(
            "--root", str(arch), "ingest",
            "--source", str(f_b), "--capture-id", "cap_2", "--batch-id", "batch_1",
            "--side", "back",
        )
        rc_dup, _, _ = cli(
            "--root", str(arch), "ingest",
            "--source", str(f_b), "--capture-id", "cap_1", "--batch-id", "batch_1",
            "--side", "front",
        )
        raw_before = set(p.name for p in (arch / "archive" / "raw").glob("*")) if (arch / "archive" / "raw").exists() else set()
        rc_bad_id, _, _ = cli(
            "--root", str(arch), "ingest",
            "--source", str(f_a), "--capture-id", " cap_bad_id", "--batch-id", "batch_1",
            "--side", "front",
        )
        raw_after = set(p.name for p in (arch / "archive" / "raw").glob("*")) if (arch / "archive" / "raw").exists() else set()
        no_orphan_on_bad_id = rc_bad_id != 0 and raw_before == raw_after

        rc_v_clean, out_v_clean, _ = cli("--root", str(arch), "verify")
        rc_d, out_d, _ = cli("density", "--transmittance", "0.08", "--base-transmittance", "0.8")

        json_ok = False
        density_ok = False
        try:
            json.loads(out_init)
            json.loads(out_i1)
            json.loads(out_i2)
            v_clean = json.loads(out_v_clean)
            d_obj = json.loads(out_d)
            density_ok = abs(float(d_obj.get("relative_optical_density", -999)) - 1.0) < 1e-6
            json_ok = bool(v_clean.get("ok")) and density_ok and rc_init == 0 and rc_i1 == 0 and rc_i2 == 0 and rc_v_clean == 0 and rc_d == 0
        except Exception:
            json_ok = False

        raw_files = sorted((arch / "archive" / "raw").glob("*")) if (arch / "archive" / "raw").exists() else []
        tamper_asset_caught = False
        if raw_files:
            orig_mode = raw_files[0].stat().st_mode
            orig = raw_files[0].read_bytes()
            os.chmod(raw_files[0], 0o644)
            raw_files[0].write_bytes(orig + b"X")
            rc_va, _, _ = cli("--root", str(arch), "verify")
            tamper_asset_caught = rc_va != 0
            raw_files[0].write_bytes(orig)
            os.chmod(raw_files[0], orig_mode)

        ledger = arch / "archive" / "ledger.jsonl"
        tamper_ledger_caught = False
        delete_line_caught = False
        if ledger.exists():
            orig_ledger = ledger.read_text()
            lines = orig_ledger.splitlines()
            if lines:
                ledger.write_text(orig_ledger.replace("batch_1", "batch_X", 1))
                rc_vl, _, _ = cli("--root", str(arch), "verify")
                tamper_ledger_caught = rc_vl != 0
                ledger.write_text("\n".join(lines[:-1]) + ("\n" if len(lines) > 1 else ""))
                rc_vd, _, _ = cli("--root", str(arch), "verify")
                delete_line_caught = rc_vd != 0
                ledger.write_text(orig_ledger)

        drills_ok = (
            rc_dup != 0
            and no_orphan_on_bad_id
            and tamper_asset_caught
            and tamper_ledger_caught
            and delete_line_caught
            and len(raw_files) >= 2
        )
        return (
            {"ok": json_ok, "density_exact_1_0": density_ok, "verify_clean_rc": rc_v_clean},
            {
                "ok": drills_ok,
                "same_basename_distinct_files": len(raw_files) >= 2,
                "duplicate_capture_id_rejected": rc_dup != 0,
                "no_orphan_on_bad_capture_id": no_orphan_on_bad_id,
                "asset_byte_tamper_caught": tamper_asset_caught,
                "ledger_edit_tamper_caught": tamper_ledger_caught,
                "ledger_line_delete_caught": delete_line_caught,
            },
        )


def run_tier1_check(require_clean_tree: bool = False) -> dict:
    state = load_gate_state()
    stage = Stage(int(state.get("current_stage", 1)))
    gates: dict[str, dict] = {}

    hygiene = scan_rust_gates()
    gates[Gate.NO_COMMENTS.value] = hygiene["no_comments"]
    gates[Gate.NO_PANIC_PATHS.value] = hygiene["no_panic_paths"]
    gates[Gate.NO_ESCAPE_HATCHES.value] = hygiene["no_escape_hatches"]

    for g, cmd in [
        (Gate.FMT, ["cargo", "fmt", "--all", "--", "--check"]),
        (Gate.CLIPPY, ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]),
        (Gate.TESTS, ["cargo", "test", "--workspace"]),
    ]:
        rc, out, err = run_cmd(cmd, timeout=1200 if g is Gate.TESTS else 300)
        gates[g.value] = {"ok": rc == 0, "rc": rc, "tail": (out + "\n" + err).strip()[-1800:]}

    if gates[Gate.TESTS.value]["ok"]:
        cli_json, drills = run_cli_integrity_drills()
        gates[Gate.CLI_JSON_CONTRACT.value] = cli_json
        gates[Gate.INTEGRITY_DRILLS.value] = drills
    else:
        gates[Gate.CLI_JSON_CONTRACT.value] = {"ok": False, "skipped": True}
        gates[Gate.INTEGRITY_DRILLS.value] = {"ok": False, "skipped": True}

    rc_st, st_out, _ = run_cmd(["git", "status", "--porcelain"])
    dirty_files = [ln for ln in st_out.splitlines() if ln.strip()]
    gates[Gate.CLEAN_TREE.value] = {
        "ok": (len(dirty_files) == 0) if require_clean_tree else True,
        "enforced": require_clean_tree,
        "dirty_count": len(dirty_files),
    }

    if stage >= Stage.ACQUISITION:
        gates[Gate.BACKS_PRESERVED.value] = test_gate(
            "platenpus-acquire", "pair", filter="pairing_preserves_every_back_and_pairs_blanks"
        )
        gates[Gate.PADDED_BIT_DEPTH_REJECTED.value] = test_gate("platenpus-acquire", "bitdepth")
        gates[Gate.VIRTUAL_SCANNER_MATRIX.value] = test_gate("platenpus-acquire", "escl", "sane")
        gates[Gate.BENCH_BUDGET.value] = test_gate(
            "platenpus-acquire", "bench", filter="four_print_deskew_stays_under_the_bench_budget"
        )

    if stage >= Stage.COLOR_RESTORATION:
        for g in (Gate.OUTSIDE_MASK_IDENTITY, Gate.DETERMINISTIC_RENDER, Gate.UNVALIDATED_IR_DISABLED):
            gates[g.value] = test_gate("platenpus-color", "restoration", filter=g.value, exact=True)

    if stage >= Stage.ENRICHMENT:
        for g in (Gate.OFFLINE_ENRICHMENT, Gate.MODEL_LICENSES, Gate.NO_AUTO_CONFIRM):
            gates[g.value] = test_gate("platenpus-enrich", "enrichment", filter=g.value, exact=True)

    if stage >= Stage.EXPORT:
        for g in (Gate.LOST_ACK_IDEMPOTENT, Gate.FIELD_ACCOUNTING, Gate.XMP_ROUND_TRIP):
            gates[g.value] = test_gate("platenpus-export", "export", filter=g.value, exact=True)

    for g in active_gates(stage):
        if g.value not in gates:
            gates[g.value] = {"ok": False, "error": "gate_not_implemented_for_stage"}

    all_ok = all(gates[g.value].get("ok", False) for g in active_gates(stage))
    rc_sha, sha_out, _ = run_cmd(["git", "rev-parse", "--short", "HEAD"])
    return {
        "ok": all_ok,
        "stage": int(stage),
        "stage_name": stage.name,
        "git_sha": sha_out.strip() if rc_sha == 0 else "unknown",
        "sloc": hygiene["sloc"],
        "gates": gates,
    }


def collect_code_snapshot(max_bytes: int = 750000) -> str:
    parts: list[str] = []
    used = 0
    crates_dir = REPO_ROOT / "crates"
    if crates_dir.exists():
        raw_files = list(crates_dir.rglob("Cargo.toml")) + list(crates_dir.rglob("*.rs"))
        files = sorted(raw_files, key=lambda p: (1 if "/tests/" in str(p) else 0, str(p)))
        manifest = "\n".join(str(p.relative_to(REPO_ROOT)) for p in files)
        parts.append(f"=== WORKSPACE FILES ({len(files)}) ===\n{manifest}\n")
        for path in files:
            rel = path.relative_to(REPO_ROOT)
            body = path.read_text()
            chunk = f"=== {rel} ===\n{body}\n"
            if used + len(chunk) > max_bytes:
                parts.append(f"=== {rel} (TRUNCATED AT {max_bytes} BYTES) ===\n")
                break
            parts.append(chunk)
            used += len(chunk)
    return "\n".join(parts)


def build_grader_prompt(tier1: dict, stage: Stage) -> str:
    rubric = category_rubric(stage)
    rubric_block = "\n".join(f"- {k.value}: {v}" for k, v in rubric.items())
    snapshot = collect_code_snapshot()
    return f"""You are an independent, blind, adversarial grader for Platenpus.

Overarching product goal:
"the best desktop app (macOS, Windows, and Linux) in the world for scanning old photos and using any scanner to do so, built sequentially piece by piece, CLI first, according to our coding principles."

Active Stage: Stage {int(stage)} ({stage.name})

Mandatory Coding Principles:
{CODING_PRINCIPLES}

Categories to grade (0.0 to 10.0 each):
{rubric_block}

Score Anchors:
{SCORE_ANCHORS}

Grader Rules:
{GRADER_RULES}

Do NOT call any tools, read files, or run commands — all workspace source files and Tier 1 check results are already provided inline below.
Return ONLY a single valid JSON object (no markdown fences, no prose outside JSON) with this exact schema:
{{
  "categories": {{
    "code_quality": {{"score": 0.0, "rationale": "concrete cited reason"}},
    "architecture_and_contracts": {{"score": 0.0, "rationale": "concrete cited reason"}},
    "test_rigor": {{"score": 0.0, "rationale": "concrete cited reason"}},
    "stage_product": {{"score": 0.0, "rationale": "concrete cited reason"}}
  }},
  "overall_verdict": "pass" | "request_changes",
  "blocking_findings": [
    {{
      "severity": "blocking" | "material",
      "category": "code_quality" | "architecture_and_contracts" | "test_rigor" | "stage_product",
      "location": "file:symbol",
      "issue": "exact concrete problem",
      "fix": "exact concrete minimal fix or code to delete"
    }}
  ],
  "highest_leverage_next_step": "one sentence"
}}

Tier 1 Deterministic Gate Results (already proven green):
{json.dumps(tier1, indent=2)}

Complete Rust Workspace Source & Tests Snapshot:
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


def run_dual_grade(images: list[str], force: bool = False) -> dict:
    state = load_gate_state()
    stage = Stage(int(state.get("current_stage", 1)))
    gstat = gate_status(state)
    if not gstat["grade_allowed_now"] and not force:
        return {"skipped": True, "reason": "cooldown_active", "gate": gstat}

    tier1 = run_tier1_check(require_clean_tree=True)
    if not tier1["ok"]:
        return {"skipped": True, "reason": "tier1_failed", "tier1": tier1, "gate": gstat}

    prompt_text = build_grader_prompt(tier1, stage)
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
            images,
        )
        r_opus = f_opus.result()
        r_neon = f_neon.result()

    now_str = iso_z(utc_now())
    if r_opus["ok"] or r_neon["ok"]:
        state["last_grade_at_utc"] = now_str
        state["total_grade_runs"] = int(state.get("total_grade_runs", 0)) + 1
        save_gate_state(state)

    cats = [c.value for c in Category]
    summary_scores: dict[str, dict[str, float]] = {}
    min_scores: dict[str, float] = {}
    all_findings: list[dict] = []
    stage_promoted = r_opus["ok"] and r_neon["ok"]

    for g in (r_opus, r_neon):
        if not g["ok"]:
            stage_promoted = False
            continue
        res = g["result"]
        g_scores: dict[str, float] = {}
        for c in cats:
            sc = float(res.get("categories", {}).get(c, {}).get("score", 0.0))
            g_scores[c] = sc
            min_scores[c] = min(min_scores.get(c, 10.0), sc)
            if sc < TARGET_SCORE:
                stage_promoted = False
        summary_scores[g["grader"]] = g_scores
        for f in res.get("blocking_findings", [])[:MAX_FINDINGS_PER_GRADER]:
            if f.get("severity") == Severity.BLOCKING.value:
                stage_promoted = False
            all_findings.append({"grader": g["grader"], **f})

    all_findings.sort(key=lambda x: (0 if x.get("severity") == "blocking" else 1, x.get("location", "")))
    overall_min = min(min_scores.values()) if min_scores else 0.0

    record = {
        "timestamp_utc": now_str,
        "stage": int(stage),
        "stage_name": stage.name,
        "git_sha": tier1["git_sha"],
        "sloc": tier1["sloc"],
        "gate_mode": gstat["mode"],
        "summary_scores": summary_scores,
        "category_mins": min_scores,
        "min_category_score": overall_min,
        "stage_promoted": stage_promoted,
        "opus": r_opus,
        "neon": r_neon,
    }
    with RUNS_FILE.open("a") as fh:
        fh.write(json.dumps(record) + "\n")

    brief_lines = [
        f"# Next DeepSeek Climb Brief — Stage {int(stage)} ({stage.name}) after {tier1['git_sha']} @ {now_str}",
        f"SLOC: {tier1['sloc']} | Min category score: {overall_min:.2f} | Category mins: {json.dumps(min_scores)}",
        "",
        "## Priority Findings (Sorted Blocking First, Both Graders)",
    ]
    for item in all_findings:
        brief_lines.append(
            f"- [{item.get('severity','?')}] ({item.get('grader','?')}/{item.get('category','?')}) {item.get('location','?')}: {item.get('issue','')} -> FIX: {item.get('fix','')}"
        )
    for g in (r_opus, r_neon):
        if g["ok"]:
            brief_lines.append(f"\nNext step ({g['grader']}): {g['result'].get('highest_leverage_next_step','')}")
    BRIEF_FILE.write_text("\n".join(brief_lines) + "\n")
    return record


def main() -> int:
    parser = argparse.ArgumentParser(prog="climb", description="Platenpus stateful climb & blind dual-grader CLI")
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("status")
    p_check = sub.add_parser("check")
    p_check.add_argument("--clean", action="store_true")
    p_grade = sub.add_parser("grade")
    p_grade.add_argument("--image", action="append", default=[])
    p_grade.add_argument("--force", action="store_true")

    args = parser.parse_args()
    if args.cmd == "status":
        print(json.dumps(gate_status(load_gate_state()), indent=2))
        return 0
    if args.cmd == "check":
        res = run_tier1_check(require_clean_tree=args.clean)
        print(json.dumps(res, indent=2))
        return 0 if res["ok"] else 1
    if args.cmd == "grade":
        res = run_dual_grade(args.image, args.force)
        print(json.dumps(res, indent=2))
        return 0 if not res.get("skipped") else 2
    return 1


if __name__ == "__main__":
    sys.exit(main())
