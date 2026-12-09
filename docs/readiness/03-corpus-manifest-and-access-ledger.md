# 03 — Corpus Manifest & Access Ledger (v0 Bootstrap -> v1 Gold)

**Status:** Pre-build frozen specification  
**Goal:** Start every `$climb` loop cleanly within **two working days** using real physical captures without stalling for months—while preventing split leakage, license contamination, or private-photo leaks.

---

## 1. Two-Day Bootstrapping Protocol

1. **Timebox `v0` collection to two working days:**
   - Source **existing** uncropped flatbed scans, linear film captures, and 4-channel 16-bit RGBI TIFFs (e.g., VueScan 4-channel 16-bit TIFF per [VueScan raw formats](https://www.hamrick.com/vuescan/html/vuesc24.htm)) from participating scanner owners or a local scanning lab, complete with capture settings and explicit written permission for the intended evaluation tier.
   - Where specific v0 strata are missing (e.g., disturbed flip beds, expendable before/after dust cleaning pairs), run **one short capture session** using **expendable/replaceable physical material** (thrift-store prints, public-domain/self-shot test rolls, printed synthetic targets).
2. **Strict Role of Synthetic Data:**
   - Synthetic fixtures are permitted **immediately** for unit math (optical density, coordinate transforms, Hungarian matching, EDTF date projection) and API/hardware fault injection (`sane-test`, virtual eSCL, dropped acks).
   - Seeded synthetic dust/scratch overlays may be tracked **only as a separately reported stratum** in `climb-restore`, never mixed into real hardware dust scores.
3. **Missing Stratum Rule:**
   - If a real physical stratum is unavailable at kick-off, mark its cell `UNAVAILABLE` in the manifest and skip only the score depending on it—**do not block the other tandem climbs**.

---

## 2. Frozen `v0 Starter` vs `v1 Gold` Specification

| Climb Corpus | Frozen `v0` Starter (Directional Work, Day 1–2) | `v1` Gold (Confirmation & Publication, Progressive) | Mandatory Strata & Grouping Keys |
|---|---|---|---|
| **`climb-crop`** (Split & Pair) | **12 physical bed layouts** (2–5 prints each, **every layout scanned front & back**) + **6 uncut film strips**.<br>Includes 1 of each flip convention (individual flip, horizontal sheet flip, vertical sheet flip) and **2 deliberately disturbed beds** (shifted/removed print between front & back).<br>Dual-annotated by **2 operators** for corners, retained edges, item IDs, pair IDs, and ambiguous cases. | **150 physical beds + 50 uncut film strips** across **>= 5 flatbed models** and **>= 10 independent operators/collections**. | Stratify by border type (borderless, white-on-white, Polaroid/Instax, deckled/torn), print texture, lid color, contrast, touching/overlapping prints, film holder type, medium (35mm/half-frame/120), and orientation.<br>**Grouping key:** `physical_item_id` + `session_id`. |
| **`climb-color`** (Targets & Film) | **12 real linear negative frames** from **>= 3 distinct rolls** (must include skin tones, saturated objects, mixed artificial/daylight, and underexposure) + **1 reflective target (IT8.7/2 or ColorChecker)** + **1 transparency target (IT8.7/1)** with matched reference CGATS files if available (each target scanned **3x repeats** for repeatability).<br>Freeze raw input, ICC, exposure, and comparator recipe. | **96 distinct pictorial frames** from **>= 24 rolls**, **>= 4 film stocks**, **>= 3 acquisition chains** + **independent target lots** for calibration vs held-out evaluation + controlled chart photographed on film + bracketed (`-2/0/+2 EV`) exposures + difficult real scenes + **held-out generalization stock/device combination**. | Strictly separate **Target Reproduction** (CGATS ΔE₀₀ + ISO 16067-1/16067-2 / ISO 19264-1 resolution/noise/halo) from **Pictorial Negative Rendering** (blind preference + active correction time).<br>**Grouping key:** `roll_id` + `device_chain_id`. |
| **`climb-restore`** (IR & Safe Repair) | **8 real RGBI frames** (including clean fine detail + dusty clear film) + **4 fixed-settings before/after physical cleaning pairs** on expendable film + **4 clean/clean repeat scans** (to measure scanner registration drift & baseline noise).<br>Independently annotate confirmed defects and verified clean regions. Seeded synthetic defects kept in a separate stratum. | **96 distinct real frames** from **>= 24 rolls** across **>= 3 RGBI scanner devices**:<br>• **32** before/after physical cleaning pairs<br>• **32** difficult natural defects (dense shadows, across hair/eyes/wires)<br>• **32** clean or contraindicated controls (silver B&W, chromogenic B&W, Kodachrome, unknown stock). | Register only trustworthy unaffected regions; exclude moved/damaged emulsion from pixel-reference math and log all exclusions explicitly.<br>**Grouping key:** `roll_id` + `frame_id`. |
| **`climb-enrich`** (OCR, Geo & Faces) | **24 genuine print backs** from **>= 4 distinct writers** + **8 front quartz date-stamps** + **60 consented face appearances** from **>= 2 households**.<br>Must include blank backs, illegible marks, conflicting front/back dates, unknown people, siblings, and repeated appearances.<br>Owners adjudicate true identities & historical facts, explicitly retaining `"unknown"`. | **300 genuine backs** (`>= 30` writers) + **100 front quartz stamps** + **1,200 consented face appearances** across **>= 30 households**, including longitudinal cross-age photos.<br>Freeze writer-, household-, and identity-disjoint splits; allocate related individuals spanning collections carefully; publish slice coverage. | **Licensing Ban:** Do **not** bundle the [IAM Handwriting Database](https://fki.tic.heia-fr.ch/databases/iam-handwriting-database) in any redistributable starter corpus (restricted to non-commercial research).<br>**Grouping key:** `writer_id`, `household_id`, `person_id`. |
| **`climb-export`** (Authored Records) | **25 authored archival items** covering exact dates, fuzzy EDTF dates, pre-1970 & pre-1903 dates, GPS + text places, UTF-8 multi-line captions, rejected vs confirmed faces, paired front+back, restored+original, and 5 fault-injection scenarios. | **100+ authored archival items** re-tested per versioned destination schema (Apple Photos macOS versions, Google Photos API, Immich pinned releases, Lightroom/digiKam XMP round-trip). | Every item carries exact source SHA-256 + expected field-by-field destination contract.<br>**Grouping key:** `export_batch_id`. |

---

## 3. Split Hygiene, Statistical Realism & Access Ledger

### Anti-Leakage & Split Rules
1. **Evaluator Ownership:** Publish rights-cleared `v0` starter fixtures and manifest openly; keep `v1` gold labels, sealed holdout membership, and newly contributed challenge strata under an **independent evaluator** inaccessible to climb agents during parameter optimization.
2. **Group-First Splitting:** Always group by **`physical_item_id`**, **`roll_id`**, **`writer_id`**, **`household_id`**, and **`capture_session_id`** *before* partitioning `dev` vs `eval`.
   - **Zero tolerance** for adjacent frames from the same roll, rescans, crops, or augmented copies appearing in both `dev` and `eval`.
3. **Statistical Honesty:** Remember the small-$N$ rule of thumb: **0 errors in 50 independent trials still permits a ~5.8% true error rate at a one-sided 95% confidence bound**—and repeated frames from one film roll give far less independent evidence (`effective_n = number of rolls/collections`, not frame count). Report cluster-bootstrap confidence intervals across independent rolls/households/operators.

### Three-Tier Rights & Privacy Ledger (Template)

Every corpus entry in `manifest.jsonl` must declare three independent rights booleans—never conflating them:

| Field | Meaning | Default Rule for Private Family Material |
|---|---|---|
| `rights.publication` (`public_cc0` \| `public_cc_by` \| `private_only`) | Whether raw images/annotations may live in a public GitHub dataset repo. | `private_only` unless written model/owner release exists. |
| `rights.private_eval` (`true` \| `false`) | Whether the asset may run locally on encrypted developer/burst test boxes for internal `$climb` scoring. | Required `true` for eval inclusion; private assets stay strictly on authorized machines. |
| `rights.external_model_judge` (`true` \| `false` \| `named_providers`) | Whether anonymized crops/scans may be transmitted to external cloud VLM judges (Astra/Neon/Opus/Fable) during blind councils. | **`false` by default** for private family scans unless owner explicitly consents for the named judging providers. Use public/self-consented subjects for external AI councils! |

### Access & Provenance Ledger Schema (Per Fixture Bundle)
```json
{
  "bundle_id": "v0-crop-2026-001",
  "target_climbs": ["climb-crop", "climb-enrich"],
  "source_owner": "TBD_CONTRIBUTOR",
  "capture_device": "Epson Perfection V850 Pro",
  "capture_software": "Image Capture 26.x / VueScan 9.8.60 linear",
  "grouping_keys": {
    "session_id": "sess_001",
    "physical_item_ids": ["print_001", "print_002"],
    "household_id": "hh_01"
  },
  "split": "dev | eval_holdout",
  "rights": {
    "publication": "private_only",
    "private_eval": true,
    "external_model_judge": false,
    "usb_trace_scrubbed_of_serials": true
  },
  "sha256_manifest": "sha256:...",
  "missing_strata_notes": []
}
```

> **Note on USB Traces:** Never publish raw USBPcap/Wireshark captures of family photos—device serial numbers and full pixel streams of private photographs sit directly inside bulk USB packets. Generate all publishable `.pcapng` regression traces exclusively using **printed synthetic test targets**.
