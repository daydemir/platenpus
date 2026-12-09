# 06 — Distribution, Legal & Destination Decision Sheet

**Status:** Pre-build frozen compliance & destination specification  
**Purpose:** Eliminate license contamination, App Store/notarization surprises, non-commercial AI weight traps, and broken photo-library assumptions before creating the repository.

---

## 1. Pinned License Graph & Copyleft Isolation

| Layer / Component | License (Verified) | Boundary Rule |
|---|---|---|
| **`openscan-core` & `openscan` CLI & SwiftUI shell** | **`Apache-2.0` / `MIT` dual** | Clean permissive core; zero direct linking against `GPL-*` or `AGPL-*` libraries. |
| **Color & Image Libraries** (`LittleCMS2` MIT, `ort` MIT, `OpenCV` Apache-2.0, `libjxl` BSD-3-Clause, `libvips` LGPL-2.1+, `LibRaw` LGPL-2.1 / CDDL-1.0) | Permissive / Weak-Copyleft | Safe to link cleanly; verify dynamic linking & LGPL notice compliance for `libvips`/`LibRaw` in packaged releases. |
| **Local AI Stack (100% Commercial/OSS Clean):** `Apple Vision` (OS), `OpenCV YuNet` (`Apache-2.0`), `fal/AuraFace-v1` (`Apache-2.0`), `OpenCV SFace` (`Apache-2.0`), `MobileSAM` (`Apache-2.0`), `LaMa ONNX` (`Apache-2.0`), `BOPBTL UNet` (`MIT`), `fft-descreen` (`MIT`), `PaddleOCR` (`Apache-2.0`), `Qwen3-VL-4B-Instruct` (`Apache-2.0` via `mlx-vlm` MIT), `Florence-2-large-ft` (`MIT`) | **`Apache-2.0` / `MIT`** | **Explicitly BANNED:** `InsightFace buffalo_l/antelopev2` weights (non-commercial research), `Qwen2.5-VL-3B-Instruct` (`qwen-research`), `FastSAM` (`AGPL-3.0`), `deep-descreen` (`AGPL-3.0`), `IAM` dataset (non-commercial research). |
| **Optional `negaflow` / `digital-fauxice` Reference Reuse** | `habinsong/negaflow` (**Apache-2.0**); `rohanpandula/digital-fauxice` (**MIT**) | Evaluate `negaflow` honestly as both competitor and optional pinned-notice component reuse. Treat `digital-fauxice` as a narrow LS-5000 Normal baseline; verify provenance of every table, fixture, and weight before shipping. |
| **Copyleft External Tools (`sane-backends`, `ArgyllCMS`, `Exiv2` / `ExifTool`)** | `sane-backends` (`epson2`/`epsonds`/`coolscan3` = **`GPL-2.0-only`** without `SANE-exception`; `genesys` = `GPL-2.0+` without exception); `ArgyllCMS` = **`AGPL-3.0`**; `Exiv2` = **`GPL-2.0+`**; `NegPy` / `Darktable` / `pyopticfilm` = **`GPL-3.0`** | **Hard Boundary Rule:** **Do NOT** embed a private RPC that mirrors SANE library calls and shares internal structs (raises combined-work GPL taint questions). Instead, treat external tools as **independently useful standalone executables communicating via ordinary file/CLI interchange** (with notices, patches, and corresponding source offer if bundled), while writing MWG XMP/EXIF natively in Rust. Review final packaging against the exact distribution license before cutting a binary release. |

### Clean-Room Driver & SANE Adapter Rules
- **Private SANE IR Adapter:** Never require or install a patched system-wide SANE ABI. Keep any `SANE_FRAME_IR`/`RGBI` patch strictly inside an isolated, versioned helper executable and verify channel order, stride, endianness, multi-pass registration, and `last_frame` semantics per scanner model.
- **Clean-Room Driver Provenance (When Gate Admits a Family):** Maintain a two-team separation: (1) protocol specification + provenance log written from public docs/traces, (2) independent clean-room Rust implementation. **Publishable USB `.pcapng` traces must be recorded exclusively from printed synthetic test targets** (never family photos or unredacted hardware serials).
- **No Proprietary Blob Redistribution:** Never redistribute vendor firmware/plugins (`epjitsu` `.nal`, `epsonscan2-non-free-plugin`, `iscan-plugin-gt-x820`, `Minolta Dual IV` firmware).

---

## 2. macOS Distribution Strategy (v1)

- **Distribution Channel:** Ship a **signed, notarized direct `.dmg` build first** (NOT Mac App Store sandboxed), avoiding sandbox breakage with `ImageCaptureCore`, external ICC/CLI helpers, arbitrary user archive folders, and future local hardware adapters.
- **Minimum OS & Capability Gating:** Target **macOS 15+** baseline (`PhotoKit`, `ImageCaptureCore`, `Vision`), dynamically enabling native macOS 27+ `PHAssetChangeRequest` fields (`caption`, `addKeyword`, `rating`, `timeZone`) when available while embedding full EXIF/IPTC/XMP prior to import on macOS 15–26.
- **Clean-Machine Entitlement Verification:** Test Hardened Runtime + `NSPhotoLibraryUsageDescription` / `AddOnly` + USB entitlements on a **clean, unprivileged macOS machine** (not a developer workstation) before v1 sign-off.
- **Cross-Platform Sequencing:** Windows and Linux packaged CLI testing happens **physically on real Windows and Linux hosts** (verifying TWAIN 32/64-bit bitness, WIA prompts, distro udev/SANE permissions, and coexistence) before claiming support—Linux burst-box replays never prove Windows/macOS parity.

---

## 3. Destination Contracts & Failure Guarantees

### 3.1 Apple Photos (`PhotoKit`)
- **Primary Asset vs Linked Back:** Export the approved **front** print as the primary `PHAsset`. Keep the linked **back** safely in the local archival master folder and offer it optionally as a **separately labeled `PHAsset` or album item** (linked via caption reference + sequence/album). **Never** use `PHAssetResourceType.fullSizePhoto` for a print's back (`.fullSizePhoto` semantically means the edited rendering of the primary front photo and corrupts Photos' "Revert to Original" semantics).
- **Original + Restored Option:** Either export the user's chosen rendering or use genuine non-destructive edit semantics (`.photo` = untouched scan + `.fullSizePhoto` = restored render + `.adjustmentData` = `PHAdjustmentData`).
- **Faces / People Honesty:** Public `PhotoKit` has **no** `PHFace`/`PHPerson` write API, and Apple Photos ignores `XMP-mwg-rs:RegionList` & `PersonInImage` on import. **Policy:** Write `MWG-RS` + `PersonInImage` to archival files for ecosystem portability, and offer a clear opt-in toggle to mirror confirmed person names into `IPTC:Keywords` / `XMP:Subject` so people are immediately searchable in Apple Photos. **Promise native Apple Photos People-album population ONLY if an automated live read/write test proves it.**
- **Receipt & Search Verification:** Store a local receipt keyed by `(photos_library_id, logical_item_id, revision)` (`export_receipt.v1`). Test **Add-Only vs Read-Write** permissions, Photos library switching, duplicate retries, user edits inside Photos, and reverts. **Verify actual Photos search visibility separately from raw metadata readback.**

### 3.2 Google Photos (`photoslibrary.appendonly` + `edit.appcreateddata`)
- **Terms & Quota Reality (Audit Correction):**
  - Effective March 31, 2025, `photoslibrary.readonly` and `sharing` are dead; **`photoslibrary.appendonly`** and **`edit.appcreateddata`** remain active and are **Sensitive, NOT Restricted** (no annual CASA audit required for Photos-only scopes).
  - **BYO OAuth Client ID is REMOVED as a quota workaround:** Google's API Terms ([developers.google.com/terms](https://developers.google.com/terms/)) prohibit circumventing API rate limits/quotas.
  - **Required Path:** Complete official **Google OAuth Sensitive Scope Verification** (verified domain, privacy policy, homepage, demo video) and instrument exact **API requests per completed 40-print box** under real batching (`50` items per `mediaItems.batchCreate`, serialized per user). Apply for Google Photos Partner Program quota expansion if active user demand exceeds `10,000 req/day`.
- **Upload & Retry Contract:**
  - Retain the **exact submitted payload bytes & SHA-256** locally until `mediaItems.batchCreate` returns a confirmed `remote_id`, leveraging Google's identical-byte deduplication for safe lost-ack retries.
  - Respect `NewMediaItem.description` policy strictly (**user/confirmed transcription text only**—never auto-generated filenames, scan settings, or keyword dumps).
  - Empirically test **pre-1970 and pre-1903 dates** in Google Photos UI alongside modern control photos (treat date clamping as an empirically observed per-account/version behavior rather than guessing).
  - **Portable Fallback Always Enabled:** Standard archival folder + `.xmp` sidecar export works identically regardless of Google API quota or auth state.

### 3.3 Immich (`POST /assets`, `/albums`, `/people`, `/faces`)
- **Pinned Server Contract:** Pin and report tested Immich server versions in `export_receipt.v1`.
- **Single Face-Authority Rule:** Choose **strictly ONE face-import mechanism per export**:
  - Either rely on embedded/sidecar `MWG-RS:RegionList` with Immich `metadata.faces.import = true` (unnamed boxes are skipped by Immich!), OR
  - Disable XMP face auto-import for that flow and reconcile explicitly via `POST /people` + `POST /faces`.
  - **Never** mix both simultaneously (prevents duplicate face boxes or ambiguous ownership).
- **Post-Job Verification:** Poll until Immich's background metadata/thumbnail jobs complete, then verify fresh import, re-import deduplication (`x-immich-checksum`), person name collisions, EXIF orientation rotation, crop coordinate transforms, and visible People/Album membership.

### 3.4 Archival Folder + MWG 2.0 (`.xmp` Sidecars & Local Masters)
- Always available offline with zero network/API dependencies.
- Preserves untouched original raw capture bytes + lossless native RGB TIFF + separate grayscale IR TIFF + full MWG 2.0 `.xmp` sidecars (`EXIF`, `IPTC Core/Extension LocationShown`, `EDTF`, `MWG-RS` face regions, `DerivedFrom` front/back & original/restored provenance).

---

## 4. Session Durability & Crash Recovery Contract

Every archive workspace uses an **append-only / atomic-write state log**:
1. Original captured planes are written to temp files, `fsync`'d, SHA-256 hashed, and atomically renamed before acknowledging capture completion.
2. Disk-full, USB unplug, worker crash, process kill, and lost upload acknowledgments **never** corrupt prior revisions or leave an interrupted 40-print batch lost—completed items stay committed, and in-flight/lost-ack items enter the explicit **`uncertain_lost_ack` reconciliation state** for one-click safe retry or verification.
