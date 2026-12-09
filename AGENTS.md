# Platenpus — Agent Instructions

Platenpus is an open-source, CLI-first photo and film scanning studio targeting macOS, Windows, and Linux.

## Goal

Build the best desktop app in the world for scanning old photos and film using any scanner, built strictly according to our coding principles, sequentially piece by piece:

1. **Stage 1 — CLI Core, Information Architecture & Contracts:** Clean, lean, compile-time type-safe Rust CLI (`platenpus`) implementing all six versioned contracts (`docs/readiness/04-data-contracts-and-worked-box.md`), immutable archival store, and deterministic Tier 1 verifier.
2. **Stage 2 — Acquisition, Multi-Photo Crop & Flip-Batch Pairing:** File/watch-folder ingest, OS bridges (`ImageCaptureCore`, WIA/TWAIN, standalone SANE CLI), flatbed multi-photo splitting, edge-only deskew, and front/back pairing (always preserving captured backs).
3. **Stage 3 — Color, Film Physics & Safe Restoration:** Relative optical density `-log10(max(T, eps) / T_b)`, 3x3 dye crosstalk, H&D print curves, Beer-Lambert faded-print recovery, RGB-to-IR drift registration, silver B&W/Kodachrome bailout, and byte-exact outside-mask repair invariance.
4. **Stage 4 — Local AI Enrichment & Historical Metadata:** EDTF (`ISO 8601-2:2019`) fuzzy dates without invented `+60s` or UTC offsets, bulk location presets, local OCR/VLM back-of-photo transcription, and local face clustering (`YuNet` + `fal/AuraFace-v1`, Apache-2.0 only).
5. **Stage 5 — Ecosystem Export & Receipts:** MWG 2.0 `.xmp` + EXIF/IPTC archival folder, Apple `PhotoKit` (never `.fullSizePhoto` for backs), verified Google Photos `appendonly` (no BYO OAuth circumvention), Immich single-authority face import, and lost-ack idempotent reconciliation.
6. **Stage 6 — Cross-Platform Desktop UI (macOS + Windows + Linux):** Thin reactive UI built strictly on top of the proven CLI/core.

## Coding Principles (Non-Negotiable)

- **DRY, functional, lean, clean, simple.**
- **No comments in source code.** Express intent through clear types, enums, module boundaries, and small pure functions.
- **Removing code beats adding code.** Less code, while maintaining readability, is always better. Changes must simplify, not complicate.
- **Hard cuts, not band-aids.** No fallbacks unless explicitly asked. Fail fast.
- **Compile-time type safe.** Strict type-safe enums for all choices. No loose strings for states, roles, modes, or field names.
- **CLI-driven.** Core logic lives in the Rust library + `platenpus` CLI and is proven end-to-end with tests before building any UI.
- **Minimize global mutable state, side effects, nil checks, and unwraps.** Zero `.unwrap()` / `.expect()` in production library code (`#![deny(clippy::unwrap_used, clippy::expect_used)]`).
- **Root out bugs and waste where they live** instead of stepping around them.

## License & Archival Guardrails

- Core workspace is dual-licensed `Apache-2.0 OR MIT`.
- Never link `GPL` (`sane-backends`, `Exiv2`) or `AGPL` (`ArgyllCMS`, `FastSAM`) libraries into core; invoke them only as independently useful standalone executables via ordinary file/CLI interchange.
- Never bundle non-commercial weights/datasets (`InsightFace buffalo_l`, `Qwen2.5-VL-3B`, `IAM`).
- Never encode IR into DNG `NewSubfileType=4` (transparency mask per Adobe DNG 1.4.0.0). Archival v1 master = immutable original capture bytes + lossless RGB TIFF + separate grayscale IR TIFF + checksummed JSON manifest.

## Verification

- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `python3 tools/climb/climb.py check`
