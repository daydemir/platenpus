<p align="center">
  <img src="assets/mascot/platenpus-haring-pop.png" alt="Platenpus mascot" width="220" />
</p>

# Platenpus

An open-source, CLI-first photo and film scanning studio for **macOS, Windows, and Linux**—built to scan old prints and film across any scanner, pair fronts with handwritten backs, restore safely without hallucinated detail, preserve historical uncertainty (EDTF), and export cleanly to Apple Photos, Google Photos, Immich, or archival folders.

## Architecture & Stage Plan

Platenpus is built **CLI-first** in Rust (`Apache-2.0 OR MIT`), proving each stage end-to-end before layering the cross-platform desktop UI on top:

1. **Stage 1 — CLI Core & Contracts:** Immutable checksummed archival store, six versioned JSON contracts, and deterministic verification harness.
2. **Stage 2 — Acquisition, Crop & Flip-Batch Pairing:** File ingest + OS scanner bridges + multi-photo flatbed splitting + mirrored front/back pairing.
3. **Stage 3 — Color, Film Physics & Safe Restoration:** Relative optical density (`-log10(max(T, eps) / T_b)`), dye crosstalk, faded print recovery, and hardware IR dust removal.
4. **Stage 4 — Local Enrichment:** EDTF fuzzy dating, bulk location presets, back-of-photo handwriting OCR, and local face clustering.
5. **Stage 5 — Ecosystem Exporters:** Archival MWG 2.0 folders, Apple Photos, Google Photos, and Immich with crash-safe receipts.
6. **Stage 6 — Cross-Platform Desktop UI:** Thin macOS / Windows / Linux app over the proven CLI/core.

## CLI

```console
platenpus --root <DIR> init
platenpus --root <DIR> ingest --source <FILE> --capture-id <ID> --batch-id <ID> --side <SIDE> --captured-at <RFC3339>
platenpus --root <DIR> split --capture-id <ID> [--cut <x:NN|y:NN>] [--dry-run]
platenpus --root <DIR> pair --front <ID> --back <ID> [--flip-model <MODEL>] [--back-cut <x:NN|y:NN>]
platenpus --root <DIR> confirm-pair --item-id <ID> --geometry-revision <REV> --back-capture-id <ID> --back-sha256 <SHA256>
platenpus --root <DIR> render --item-id <ID> --stock <STOCK> --polarity <POLARITY>
platenpus --root <DIR> enrich <COMMAND>
platenpus --root <DIR> export <COMMAND>
platenpus --root <DIR> status
platenpus --root <DIR> log
platenpus --root <DIR> verify [--anchor <SHA256>]
platenpus --root <DIR> append --record <FILE> [--attach <preview|export_spool>=<FILE>]...
platenpus --root <DIR> repair-manifest [--anchor <SHA256>]
platenpus density --transmittance <T> --base-transmittance <T_b> [--epsilon <EPS>]
```

Pairing requires distinct single-flip-batch front and back captures with compatible physical sides and a real flip model; auto-paired backs are suggestions until `confirm-pair` approves the exact current geometry revision and back digest. Back projection and back-sourced metadata require that confirmation, and confirmation supersedes the geometry so the item must be rendered again before export. `--cut x:NN` or `--cut y:NN` splits one touching foreground before the column or row using lowercase x/y and unsigned ASCII digits, and `split --dry-run` previews regions only without committing records; `pair --back-cut x:NN` (or `y:NN`) applies that explicit cut in the actual scanned back sheet and requires both new halves to pair uniquely with fresh, unpaired fronts before anything is appended.

`verify` reports every integrity failure as structured JSON and exits non-zero. `--anchor <SHA256>` pins an externally remembered ledger head, so a rollback that also rewrites `manifest.json` still fails with `anchor_missing`. Every `verify` report also carries a `quarantine_inventory` of the files already set aside, each with its measured `sha256`, so quarantined bytes are accounted for instead of silently skipped. `append --attach <preview|export_spool>=<FILE>` stages every sidecar and seals its record under one archive lock: the bytes are hashed once, installed read-only at their bare content address (`profiles/<sha256-hex>`, `preview/<sha256-hex>`, `export_spool/<sha256-hex>`, never `raw/`), and committed with the record, so there is no orphan window between staging and appending. Every staged destination is preflighted before any is installed, so a squatted later destination aborts with no partially installed assets. `repair-manifest` recovers a torn or unterminated ledger tail, rebuilds `manifest.json`, and quarantines unreferenced archive files without ever touching a referenced sidecar; each quarantined file is reported with its measured `sha256`. Because a missing or corrupt `manifest.json` can no longer vouch for the ledger's length, repairing one requires `--anchor <SHA256>` with a hash you already trust: anything else is refused as `anchor_required`, and an anchor absent from the surviving valid chain is refused as `anchor_missing` before a single byte changes. A terminated line with a tampered hash is always `chain_mismatch`, never a truncatable torn tail. Read-only archival media is first-class: `verify` and `status` take a shared `.lock` only when it already exists, so a `chmod 0555` archive verifies cleanly without ever creating or mutating a lock. `log` prints every verified ledger entry, so machine callers read the head hash from `platenpus` itself rather than the raw ledger file.

## Documentation

- [Master Blueprint](docs/blueprint.html)
- [01 — Release Charter](docs/readiness/01-release-charter.md)
- [02 — Hardware & Baseline Ledger](docs/readiness/02-hardware-and-baseline-ledger.md)
- [03 — Corpus Manifest & Access Ledger](docs/readiness/03-corpus-manifest-and-access-ledger.md)
- [04 — Data Contracts & Worked Box](docs/readiness/04-data-contracts-and-worked-box.md)
- [05 — Tandem Climbs & Council Protocol](docs/readiness/05-tandem-climbs-and-council-protocol.md)
- [06 — Distribution, Legal & Destinations](docs/readiness/06-distribution-legal-and-destinations.md)
