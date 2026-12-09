# 04 — Six Frozen Contracts & Worked 3-Print Box Trace

**Status:** Pre-build frozen schemas  
**Purpose:** Keep all seven tandem `$climb` loops locked onto one shared, non-drifting data model so every algorithm, UI prototype, CLI subcommand, and destination exporter speaks identical semantics.

---

## 1. Global Engineering Invariants

1. **Contract Envelope:** Every record carries `schema_version`, stable `id` (ULID/UUIDv7), monotonic `revision` integer, explicit `input_refs` (previous IDs + revisions + plane SHA-256 hashes), and `producer_version` (`crate/cli/model semver + git_sha`).
2. **Immutable Checksummed Assets:** Raw image bytes never mutate in place. Every plane lives as an immutable file on disk addressed by `sha256` inside a session manifest.
3. **Pixel-Edge Coordinate System:**
   - All coordinates use **pixel-edge continuous coordinates** `[0.0, W] x [0.0, H]` in the declared `coordinate_space` (`source_raw` | `canonical_oriented` | `display_preview` | `exported`), with **top-left `(0.0, 0.0)` origin**, explicit `exif_orientation` (`1..8`), `dpi_x` / `dpi_y`, and explicit invertible 3x3 affine transform matrices connecting `source_raw -> canonical_oriented -> display_preview -> exported`.
   - Note: Normalized `MWG-RS` `(x_center, y_center, width, height)` in `[0.0, 1.0]` is computed strictly at export time in the exported image's oriented pixel space.
4. **Archival Master Format (Corrected per DNG Spec):**
   - Retain in v1 archival storage:
     1. **Immutable original capture bytes** (`.raw` / original vendor TIFF/DNG/JPEG bytes untouched),
     2. **Lossless native-precision RGB TIFF** (16-bit integer or 32-bit float),
     3. **Separate lossless grayscale IR TIFF** (16-bit, when IR hardware is available), and
     4. **Checksummed manifest JSON** binding planes, EXIF orientation, color profile, and RGB↔IR registration transform.
   - **Explicit Ban:** **Never** encode infrared (IR) into a DNG SubIFD with `NewSubfileType = 4`. Per [Adobe DNG Spec 1.4.0.0, p. 18](https://www.kronometric.org/phot/processing/DNG/dng_spec_1.4.0.0.pdf#page=18), `NewSubfileType = 4` denotes a **transparency mask**; conforming readers are entitled to interpret dust density as alpha transparency! Treat DNG and JPEG XL (`libjxl` extra channels) as **optional secondary outputs** promoted only after independent decode and target application round-trip tests pass.
5. **Relative Film-Density Equation (Corrected):**
   - Let $T \in (0, 1]$ be black-level and flat-field corrected **linear transmittance** in a given channel, and $T_b \in (0, 1]$ be the measured clear film-base transmittance in the same channel under the same calibration.
   - **Relative optical density:**
     $$D_{\text{rel}} = -\log_{10}\!\left(\frac{\max(T, \epsilon)}{T_b}\right)$$
   - Sanity check: A patch transmitting one-tenth as much light as the clear base ($T = 0.1 \cdot T_b$) yields $D_{\text{rel}} = -\log_{10}(0.1) = +1.0$. (Do **not** divide optical density `Dmin` by linear transmittance $T$.)
   - Freeze `black_level`, `white_level`, `polarity` (`negative | positive`), transform ordering (`linear_calibrate -> input_icc_or_matrix -> relative_density -> crosstalk_unmix -> paper_curve`), and noise-floor `epsilon` before comparing any inversion engines.
6. **Historical Uncertainty Invariant:**
   - Store the **literal transcription + region bounding box**, **EDTF (`ISO 8601-2:2019`)** string ([LOC EDTF Spec](https://www.loc.gov/standards/datetime/)), precision class, provenance (`ocr` / `vlm` / `user` / `exif`), conflicting assertions, and state (`suggested | confirmed | rejected`) with `superseded_revision`.
   - Strictly separate `exposure_date`, `lab_processing_date`, `digitization_time`, and `sequence_index`.
   - **Never** bake automatic `+60s` timestamp offsets or invented historical UTC timezone offsets into archival records. Only an explicit destination export policy may project a disclosed display anchor (e.g. `1986:07:01 12:00:00`) when Apple/Google Photos requires concrete `YYYY:MM:DD HH:MM:SS` for timeline sorting.
   - Store `place_label` and `uncertainty_radius_m` independently of any GPS coordinate pin.

---

## 2. The Six Frozen Versioned Contracts (JSON Schemas)

### Contract 1: `capture.v1` (`CaptureRecord`)
Produced by: Tier 1–3 drivers & File Ingest → Consumed by: `climb-crop`, `climb-color`, `climb-restore`
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "CaptureRecord",
  "type": "object",
  "required": [
    "schema_version", "id", "revision", "producer_version", "batch_id",
    "physical_side", "pass_index", "acquisition_kind", "device", "backend",
    "requested_settings", "actual_settings", "dimensions_px",
    "effective_bit_depth", "container_bit_depth", "channel_planes",
    "transfer_function", "completion_state", "captured_at_utc"
  ],
  "properties": {
    "schema_version": { "const": "capture.v1" },
    "id": { "type": "string" },
    "revision": { "type": "integer", "minimum": 1 },
    "producer_version": { "type": "string" },
    "batch_id": { "type": "string" },
    "physical_side": { "enum": ["front", "back", "duplex_front", "duplex_back", "film_strip", "unknown"] },
    "pass_index": { "type": "integer", "minimum": 1 },
    "acquisition_kind": { "enum": ["direct_os", "vendor_assisted", "file_ingest"] },
    "device": {
      "type": "object",
      "required": ["manufacturer", "model", "transport"],
      "properties": {
        "manufacturer": { "type": "string" },
        "model": { "type": "string" },
        "transport": { "enum": ["ica", "escl", "ipp_usb", "sane", "wia", "twain", "file", "camera_file"] },
        "serial_hash": { "type": ["string", "null"] }
      }
    },
    "backend": {
      "type": "object",
      "required": ["name", "version"],
      "properties": {
        "name": { "type": "string" },
        "version": { "type": "string" }
      }
    },
    "requested_settings": {
      "type": "object",
      "properties": {
        "dpi": { "type": "number" },
        "bit_depth_per_channel": { "type": "integer" },
        "media_source": { "enum": ["platen", "adf_simplex", "adf_duplex", "tpu_negative", "tpu_positive", "file"] },
        "request_ir": { "type": "boolean" },
        "exposure_ev": { "type": ["number", "null"] }
      }
    },
    "actual_settings": {
      "type": "object",
      "properties": {
        "dpi_x": { "type": "number" },
        "dpi_y": { "type": "number" },
        "bit_depth_per_channel": { "type": "integer" },
        "effective_bit_depth_verified": { "type": "boolean" },
        "has_ir_plane": { "type": "boolean" },
        "ir_verified_non_synthetic": { "type": "boolean" }
      }
    },
    "dimensions_px": {
      "type": "object",
      "required": ["width", "height", "exif_orientation"],
      "properties": {
        "width": { "type": "integer", "minimum": 1 },
        "height": { "type": "integer", "minimum": 1 },
        "exif_orientation": { "type": "integer", "minimum": 1, "maximum": 8 }
      }
    },
    "effective_bit_depth": { "type": "integer", "enum": [1, 8, 10, 12, 14, 16] },
    "container_bit_depth": { "type": "integer", "enum": [1, 8, 16, 32] },
    "transfer_function": { "enum": ["linear", "gamma_2_2", "srgb", "unknown"] },
    "icc_profile_ref": {
      "type": ["object", "null"],
      "required": ["path", "sha256"],
      "properties": {
        "path": { "type": "string" },
        "sha256": { "type": "string", "pattern": "^sha256:[0-9a-f]{64}$" }
      }
    },
    "black_level_ref": { "type": ["array", "null"], "items": { "type": "number" } },
    "white_level_ref": { "type": ["array", "null"], "items": { "type": "number" } },
    "channel_planes": {
      "type": "array",
      "minItems": 1,
      "items": {
        "type": "object",
        "required": ["role", "channel_order", "path", "sha256", "original_raw_sha256"],
        "properties": {
          "role": { "enum": ["rgb", "gray", "ir", "raw_original"] },
          "channel_order": { "type": "string" },
          "path": { "type": "string" },
          "sha256": { "type": "string", "pattern": "^sha256:[0-9a-f]{64}$" },
          "original_raw_sha256": { "type": "string", "pattern": "^sha256:[0-9a-f]{64}$" }
        }
      }
    },
    "completion_state": { "enum": ["completed", "partial_aborted", "hardware_error"] },
    "captured_at_utc": { "type": "string", "format": "date-time" }
  }
}
```

### Contract 2: `item_geometry.v1` (`ItemGeometryRecord`)
Produced by: `climb-crop` (Auto-split & Flip-pair) → Consumed by: `climb-color`, `climb-restore`, `climb-enrich`, `climb-design`
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "ItemGeometryRecord",
  "type": "object",
  "required": [
    "schema_version", "id", "revision", "producer_version", "logical_item_id",
    "item_kind", "sequence_index", "front_region", "back_association", "review_state"
  ],
  "properties": {
    "schema_version": { "const": "item_geometry.v1" },
    "id": { "type": "string" },
    "revision": { "type": "integer", "minimum": 1 },
    "producer_version": { "type": "string" },
    "logical_item_id": { "type": "string" },
    "item_kind": {
      "enum": ["print", "film_frame", "slide", "orphan_back"],
      "description": "orphan_back requires front_region to be null and a captured back with status unmatched or ambiguous; every other kind requires front_region and pairs exactly when it carries a capture."
    },
    "sequence_index": { "type": "integer", "minimum": 1 },
    "front_region": {
      "type": ["object", "null"],
      "required": ["capture_id", "capture_sha256", "coordinate_space", "polygon_px", "rotation_deg", "source_to_canonical_3x3", "retained_border_intent"],
      "properties": {
        "capture_id": { "type": "string" },
        "capture_sha256": { "type": "string" },
        "coordinate_space": { "const": "source_raw" },
        "polygon_px": {
          "type": "array",
          "minItems": 4,
          "items": { "type": "array", "minItems": 2, "maxItems": 2, "items": { "type": "number" } }
        },
        "rotation_deg": { "type": "number" },
        "source_to_canonical_3x3": { "type": "array", "minItems": 9, "maxItems": 9, "items": { "type": "number" } },
        "retained_border_intent": { "enum": ["tight_content", "keep_print_border", "keep_polaroid_mount", "keep_film_rebate", "deckled_preserve"] },
        "output_dimensions_px": { "type": "object", "required": ["width", "height"] }
      }
    },
    "back_association": {
      "type": "object",
      "required": ["status", "blank_back_detected", "preserved_in_archive"],
      "properties": {
        "status": {
          "enum": ["paired_auto", "paired_confirmed", "paired_blank", "unmatched", "ambiguous", "none_captured"],
          "description": "capture_id and capture_sha256 are present together. paired_* requires both, no other status may carry them on a non-orphan item, and orphan_back requires both with status unmatched or ambiguous."
        },
        "capture_id": { "type": ["string", "null"] },
        "capture_sha256": { "type": ["string", "null"] },
        "polygon_px": { "type": ["array", "null"] },
        "rotation_deg": { "type": ["number", "null"] },
        "pair_confidence": { "type": ["number", "null"] },
        "flip_model_used": { "enum": ["duplex", "sheet_horizontal", "sheet_vertical", "individual_in_place", "manual", "none"] },
        "blank_back_detected": { "type": "boolean" },
        "preserved_in_archive": { "const": true },
        "candidate_alternatives": { "type": "array", "items": { "type": "object" } }
      }
    },
    "review_state": { "enum": ["suggested", "confirmed", "user_adjusted"] }
  }
}
```

### Contract 3: `render_repair.v1` (`RenderRepairRecord`)
Produced by: `climb-color` & `climb-restore` → Consumed by: `climb-design`, `climb-export`
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "RenderRepairRecord",
  "type": "object",
  "required": [
    "schema_version", "id", "revision", "producer_version", "logical_item_id",
    "immutable_original_ref", "working_space", "operations", "repair_safety",
    "output_artifacts"
  ],
  "properties": {
    "schema_version": { "const": "render_repair.v1" },
    "id": { "type": "string" },
    "revision": { "type": "integer", "minimum": 1 },
    "producer_version": { "type": "string" },
    "logical_item_id": { "type": "string" },
    "immutable_original_ref": {
      "type": "object",
      "required": ["capture_id", "item_geometry_revision", "rgb_sha256"],
      "properties": {
        "capture_id": { "type": "string" },
        "item_geometry_revision": { "type": "integer" },
        "rgb_sha256": { "type": "string" },
        "ir_sha256": { "type": ["string", "null"] }
      }
    },
    "working_space": { "enum": ["linear_prophoto_rgb", "linear_adobe_rgb", "linear_srgb", "linear_display_p3"] },
    "film_physics": {
      "type": ["object", "null"],
      "properties": {
        "polarity": { "enum": ["negative", "positive"] },
        "stock_medium": { "enum": ["c41", "e6", "kodachrome", "silver_bw", "chromogenic_bw", "print_reflective", "unknown"] },
        "film_base_Tb": { "type": "array", "minItems": 3, "maxItems": 3, "items": { "type": "number" } },
        "density_formula": { "const": "-log10(T / T_b)" },
        "noise_floor_epsilon": { "type": "number" },
        "crosstalk_3x3": { "type": "array", "minItems": 9, "maxItems": 9, "items": { "type": "number" } }
      }
    },
    "ir_registration": {
      "type": ["object", "null"],
      "properties": {
        "applied": { "type": "boolean" },
        "bailout_reason": { "type": ["string", "null"] },
        "row_drift_px": { "type": "number" },
        "col_drift_px": { "type": "number" },
        "ghost_correlation": { "type": ["number", "null"] }
      }
    },
    "operations": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["op_name", "enabled", "params", "model_or_algo_hash"],
        "properties": {
          "op_name": { "type": "string" },
          "enabled": { "type": "boolean" },
          "params": { "type": "object" },
          "model_or_algo_hash": { "type": "string" }
        }
      }
    },
    "repair_safety": {
      "type": "object",
      "required": ["candidate_mask_sha256", "actual_changed_mask_sha256", "changed_fraction", "outside_mask_byte_identical"],
      "properties": {
        "candidate_mask_sha256": { "type": ["string", "null"] },
        "actual_changed_mask_sha256": { "type": ["string", "null"] },
        "changed_fraction": { "type": "number", "minimum": 0, "maximum": 1 },
        "outside_mask_byte_identical": { "const": true, "description": "Compile-time verified: no pixel outside the declared repair mask may change." },
        "user_protected_regions_px": { "type": "array" },
        "user_overrides": { "type": "array" }
      }
    },
    "output_artifacts": {
      "type": "object",
      "required": ["master_rgb_tiff_sha256", "master_icc_profile"],
      "properties": {
        "master_rgb_tiff_sha256": { "type": "string" },
        "master_ir_tiff_sha256": { "type": ["string", "null"] },
        "master_icc_profile": { "type": "string" },
        "preview_srgb_sha256": { "type": "string" }
      }
    }
  }
}
```

### Contract 4: `assertion.v1` (`AssertionRecord`)
Produced by: `climb-enrich` (OCR/VLM/Face Clustering) and user edits → Consumed by: `climb-design`, `climb-export`
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "AssertionRecord",
  "type": "object",
  "required": [
    "schema_version", "id", "revision", "producer_version", "logical_item_id",
    "subject_kind", "subject_key", "field_name", "value", "provenance", "state"
  ],
  "properties": {
    "schema_version": { "const": "assertion.v1" },
    "id": { "type": "string" },
    "revision": { "type": "integer", "minimum": 1 },
    "producer_version": { "type": "string" },
    "logical_item_id": { "type": "string" },
    "subject_kind": { "enum": ["item", "face_region"] },
    "subject_key": {
      "type": ["string", "null"],
      "description": "Stable face identity anchor (the face-cluster id). Required for face_region and forbidden for item. Supersede lineage for faces is keyed on this value, never on box_px."
    },
    "field_name": {
      "enum": [
        "exposure_date_edtf", "lab_processing_date_edtf", "depicted_place",
        "back_address_text", "caption_text", "person_identity", "film_stock_note"
      ],
      "description": "Each field_name owns exactly one subject_kind: person_identity is face_region; every other field is item."
    },
    "value": {
      "type": "object",
      "description": "Typed payload per field_name: EDTF string + precision, or {place_label, lat, lon, uncertainty_radius_m, iptc_hierarchy}, or {local_person_id, display_name, box_px, coordinate_space}."
    },
    "evidence": {
      "type": ["object", "null"],
      "properties": {
        "side": { "enum": ["front", "back"] },
        "capture_id": { "type": "string" },
        "literal_transcription": { "type": ["string", "null"] },
        "region_px": { "type": ["array", "null"], "minItems": 4, "maxItems": 4, "items": { "type": "number" } },
        "coordinate_space": { "const": "canonical_oriented" }
      }
    },
    "provenance": {
      "type": "object",
      "required": ["asserted_by", "confidence"],
      "properties": {
        "asserted_by": { "enum": ["user", "vlm_local", "ocr_local", "face_cluster", "exif_original", "rule_inference"] },
        "model_id": { "type": ["string", "null"] },
        "confidence": { "type": "number", "minimum": 0, "maximum": 1 }
      }
    },
    "state": { "enum": ["suggested", "confirmed", "rejected"] },
    "superseded_revision": { "type": ["integer", "null"] },
    "conflicts_with_assertion_ids": { "type": "array", "items": { "type": "string" } }
  }
}
```

### Contract 5: `export_receipt.v1` (`ExportIntentAndReceipt`)
Produced by: CLI / SwiftUI Export Engine → Consumed by: `climb-export`, UI Reconciliation Queue
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "ExportIntentAndReceipt",
  "type": "object",
  "required": [
    "schema_version", "id", "revision", "producer_version", "attempt_id",
    "destination", "logical_item_id", "item_revision_refs", "field_projection_policy",
    "side_selection", "payload_sha256", "status", "field_outcomes"
  ],
  "properties": {
    "schema_version": { "const": "export_receipt.v1" },
    "id": { "type": "string" },
    "revision": { "type": "integer", "minimum": 1 },
    "producer_version": { "type": "string" },
    "attempt_id": { "type": "string" },
    "destination": {
      "type": "object",
      "required": ["kind", "target_id", "contract_version"],
      "properties": {
        "kind": { "enum": ["apple_photos", "google_photos", "immich", "archival_folder"] },
        "target_id": { "type": "string" },
        "contract_version": { "type": "string" }
      }
    },
    "logical_item_id": { "type": "string" },
    "item_revision_refs": {
      "type": "object",
      "required": ["geometry_rev", "render_rev", "assertion_revs"],
      "properties": {
        "geometry_rev": { "type": "integer" },
        "render_rev": { "type": "integer" },
        "assertion_revs": { "type": "array", "items": { "type": "integer" } }
      }
    },
    "field_projection_policy": {
      "type": "object",
      "required": ["edtf_display_anchor_used", "person_tags_to_keywords", "back_handling", "tz_inference_rule"],
      "properties": {
        "edtf_display_anchor_used": { "type": ["string", "null"] },
        "person_tags_to_keywords": { "type": "boolean" },
        "back_handling": { "enum": ["archive_only_caption_ref", "separate_linked_asset", "multi_page_tiff_only"] },
        "tz_inference_rule": { "enum": ["exact_offset", "location_derived_disclosed", "floating_local_none"] }
      }
    },
    "side_selection": { "enum": ["front_primary", "back_secondary", "both_separate_assets"] },
    "payload_sha256": { "type": "string", "pattern": "^sha256:[0-9a-f]{64}$" },
    "retained_payload_path": { "type": ["string", "null"] },
    "status": { "enum": ["queued", "submitted", "succeeded", "uncertain_lost_ack", "failed_retryable", "failed_terminal", "reconciled"] },
    "remote_id": { "type": ["string", "null"] },
    "field_outcomes": {
      "type": "object",
      "description": "Explicit per-field verification: submitted | accepted | visible_searchable | recoverable | unsupported | normalized | dropped | unobservable"
    }
  }
}
```

### Contract 6: `evaluation_run.v1` (`EvaluationRunRecord`)
Produced by: Every `$climb` runner → Consumed by: Common Attempt Log & Promotion Gate
```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "EvaluationRunRecord",
  "type": "object",
  "required": [
    "schema_version", "id", "revision", "producer_version", "climb_name",
    "corpus_id", "split", "baseline_id", "candidate_git_sha", "hypothesis",
    "preregistered_primary_metric", "gates", "sample_unit", "scores",
    "missing_cells", "cost_and_time", "decision"
  ],
  "properties": {
    "schema_version": { "const": "evaluation_run.v1" },
    "id": { "type": "string" },
    "revision": { "type": "integer", "minimum": 1 },
    "producer_version": { "type": "string" },
    "climb_name": { "enum": ["climb-drivers", "climb-crop", "climb-color", "climb-restore", "climb-enrich", "climb-export", "climb-design", "family-box-e2e"] },
    "corpus_id": { "type": "string" },
    "split": { "enum": ["v0_dev", "v1_dev", "v1_eval_sealed", "live_hardware"] },
    "baseline_id": { "type": "string" },
    "candidate_git_sha": { "type": "string" },
    "hardware_and_os_env": { "type": "object" },
    "hypothesis": { "type": "string" },
    "preregistered_primary_metric": { "type": "string" },
    "gates": { "type": "object" },
    "missing_cells": { "type": "array", "items": { "type": "string" } },
    "random_seed": { "type": "integer" },
    "sample_unit": { "enum": ["bed", "roll", "frame", "household", "operator", "scenario"] },
    "scores": {
      "type": "object",
      "required": ["point_estimate", "ci95_low", "ci95_high"],
      "properties": {
        "point_estimate": { "type": "number" },
        "ci95_low": { "type": "number" },
        "ci95_high": { "type": "number" },
        "per_stratum": {
          "type": "object",
          "additionalProperties": {
            "type": "object",
            "required": ["point_estimate", "sample_count"],
            "properties": {
              "point_estimate": { "type": "number" },
              "sample_count": { "type": "integer", "minimum": 1 }
            }
          }
        }
      }
    },
    "cost_and_time": {
      "type": "object",
      "properties": {
        "wall_seconds": { "type": "number" },
        "council_tokens_cost_units": { "type": "number" }
      }
    },
    "decision": { "enum": ["keep_new_best", "reject_restore_best", "inconclusive_broken_measure", "milestone_promoted", "stop_budget_or_plateau"] }
  }
}
```

---

## 3. Worked End-to-End Trace: One 3-Print Box (`box_demo_003`)

This complete JSON sequence traces **3 physical prints (`P1`, `P2`, `P3`)** scanned on one flatbed bed through:
1. Front bed (`cap_front_01`) + flipped back bed (`cap_back_01`) where **`P2` shifted 14° during flipping** (`item_geometry`) and **`P3` has a blank back** (detected blank, still preserved in archive!).
2. Conflicting date evidence on `P1` (**handwritten `"Summer 1986, Bodrum"`** → EDTF `1986-22` vs **lab processing ink stamp `"SEP 04 86"`**).
3. A **rejected face identity suggestion** on `P2` (initial cluster suggestion `Uncle Mehmet` explicitly rejected by user → superseded cleanly without touching source pixels).
4. A **partially successful export** to Apple Photos (`succeeded`) and Google Photos (`P2` fails with lost HTTP acknowledgment → payload retained → reconciled idempotently without duplicating `P1` or `P3`).

```json
[
  {
    "schema_version": "capture.v1",
    "id": "cap_front_01",
    "revision": 1,
    "producer_version": "openscan-cli/0.1.0",
    "batch_id": "box_demo_003",
    "physical_side": "front",
    "pass_index": 1,
    "acquisition_kind": "direct_os",
    "device": { "manufacturer": "Epson", "model": "Perfection V850 Pro", "transport": "ica", "serial_hash": null },
    "backend": { "name": "imagecapturecore", "version": "macOS-15.4" },
    "requested_settings": { "dpi": 600, "bit_depth_per_channel": 16, "media_source": "platen", "request_ir": false, "exposure_ev": null },
    "actual_settings": { "dpi_x": 600, "dpi_y": 600, "bit_depth_per_channel": 16, "effective_bit_depth_verified": true, "has_ir_plane": false, "ir_verified_non_synthetic": false },
    "dimensions_px": { "width": 5100, "height": 7020, "exif_orientation": 1 },
    "effective_bit_depth": 16,
    "container_bit_depth": 16,
    "transfer_function": "linear",
    "icc_profile_ref": { "path": "archive/profiles/v850_reflective.icc", "sha256": "sha256:57100d93e9f70e7414d12e23fc1485ca14b25b11cf7017d2842d1cc5ecc86093" },
    "black_level_ref": [0, 0, 0],
    "white_level_ref": [65535, 65535, 65535],
    "channel_planes": [
      {
        "role": "rgb",
        "channel_order": "RGB",
        "path": "archive/raw/cap_front_01.tif",
        "sha256": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
        "original_raw_sha256": "sha256:1111111111111111111111111111111111111111111111111111111111111111"
      }
    ],
    "completion_state": "completed",
    "captured_at_utc": "2026-12-08T10:01:12Z"
  },
  {
    "schema_version": "capture.v1",
    "id": "cap_back_01",
    "revision": 1,
    "producer_version": "openscan-cli/0.1.0",
    "batch_id": "box_demo_003",
    "physical_side": "back",
    "pass_index": 2,
    "acquisition_kind": "direct_os",
    "device": { "manufacturer": "Epson", "model": "Perfection V850 Pro", "transport": "ica", "serial_hash": null },
    "backend": { "name": "imagecapturecore", "version": "macOS-15.4" },
    "requested_settings": { "dpi": 600, "bit_depth_per_channel": 16, "media_source": "platen", "request_ir": false, "exposure_ev": null },
    "actual_settings": { "dpi_x": 600, "dpi_y": 600, "bit_depth_per_channel": 16, "effective_bit_depth_verified": true, "has_ir_plane": false, "ir_verified_non_synthetic": false },
    "dimensions_px": { "width": 5100, "height": 7020, "exif_orientation": 1 },
    "effective_bit_depth": 16,
    "container_bit_depth": 16,
    "transfer_function": "linear",
    "icc_profile_ref": { "path": "archive/profiles/v850_reflective.icc", "sha256": "sha256:57100d93e9f70e7414d12e23fc1485ca14b25b11cf7017d2842d1cc5ecc86093" },
    "black_level_ref": [0, 0, 0],
    "white_level_ref": [65535, 65535, 65535],
    "channel_planes": [
      {
        "role": "rgb",
        "channel_order": "RGB",
        "path": "archive/raw/cap_back_01.tif",
        "sha256": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
        "original_raw_sha256": "sha256:2222222222222222222222222222222222222222222222222222222222222222"
      }
    ],
    "completion_state": "completed",
    "captured_at_utc": "2026-12-08T10:02:05Z"
  },
  {
    "schema_version": "item_geometry.v1",
    "id": "geom_p1_rev1",
    "revision": 1,
    "producer_version": "openscan-crop/0.1.0",
    "logical_item_id": "item_P1",
    "item_kind": "print",
    "sequence_index": 1,
    "front_region": {
      "capture_id": "cap_front_01",
      "capture_sha256": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
      "coordinate_space": "source_raw",
      "polygon_px": [[120.0, 140.0], [2520.0, 145.0], [2512.0, 3745.0], [112.0, 3740.0]],
      "rotation_deg": -0.15,
      "source_to_canonical_3x3": [1.0, 0.0026, -120.0, -0.0026, 1.0, -140.0, 0.0, 0.0, 1.0],
      "retained_border_intent": "keep_print_border",
      "output_dimensions_px": { "width": 2400, "height": 3600 }
    },
    "back_association": {
      "status": "paired_auto",
      "capture_id": "cap_back_01",
      "capture_sha256": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
      "polygon_px": [[2585.0, 138.0], [4985.0, 142.0], [4980.0, 3742.0], [2580.0, 3738.0]],
      "rotation_deg": 0.1,
      "pair_confidence": 0.99,
      "flip_model_used": "sheet_horizontal",
      "blank_back_detected": false,
      "preserved_in_archive": true,
      "candidate_alternatives": []
    },
    "review_state": "confirmed"
  },
  {
    "schema_version": "item_geometry.v1",
    "id": "geom_p2_rev1",
    "revision": 1,
    "producer_version": "openscan-crop/0.1.0",
    "logical_item_id": "item_P2",
    "item_kind": "print",
    "sequence_index": 2,
    "front_region": {
      "capture_id": "cap_front_01",
      "capture_sha256": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
      "coordinate_space": "source_raw",
      "polygon_px": [[2600.0, 180.0], [5000.0, 180.0], [5000.0, 3780.0], [2600.0, 3780.0]],
      "rotation_deg": 0.0,
      "source_to_canonical_3x3": [1.0, 0.0, -2600.0, 0.0, 1.0, -180.0, 0.0, 0.0, 1.0],
      "retained_border_intent": "tight_content",
      "output_dimensions_px": { "width": 2400, "height": 3600 }
    },
    "back_association": {
      "status": "ambiguous",
      "capture_id": "cap_back_01",
      "capture_sha256": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
      "polygon_px": [[290.0, 310.0], [2619.0, 891.0], [1748.0, 4384.0], [-581.0, 3803.0]],
      "rotation_deg": 14.0,
      "pair_confidence": 0.42,
      "flip_model_used": "sheet_horizontal",
      "blank_back_detected": false,
      "preserved_in_archive": true,
      "candidate_alternatives": [{ "capture_id": "cap_back_01", "reason": "centroid_shift_gt_25mm_after_flip" }]
    },
    "review_state": "suggested"
  },
  {
    "schema_version": "item_geometry.v1",
    "id": "geom_p2_rev2",
    "revision": 2,
    "producer_version": "openscan-ui/0.1.0",
    "logical_item_id": "item_P2",
    "item_kind": "print",
    "sequence_index": 2,
    "front_region": {
      "capture_id": "cap_front_01",
      "capture_sha256": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
      "coordinate_space": "source_raw",
      "polygon_px": [[2600.0, 180.0], [5000.0, 180.0], [5000.0, 3780.0], [2600.0, 3780.0]],
      "rotation_deg": 0.0,
      "source_to_canonical_3x3": [1.0, 0.0, -2600.0, 0.0, 1.0, -180.0, 0.0, 0.0, 1.0],
      "retained_border_intent": "tight_content",
      "output_dimensions_px": { "width": 2400, "height": 3600 }
    },
    "back_association": {
      "status": "paired_confirmed",
      "capture_id": "cap_back_01",
      "capture_sha256": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
      "polygon_px": [[290.0, 310.0], [2619.0, 891.0], [1748.0, 4384.0], [-581.0, 3803.0]],
      "rotation_deg": 14.0,
      "pair_confidence": 1.0,
      "flip_model_used": "manual",
      "blank_back_detected": false,
      "preserved_in_archive": true,
      "candidate_alternatives": []
    },
    "review_state": "user_adjusted"
  },
  {
    "schema_version": "item_geometry.v1",
    "id": "geom_p3_rev1",
    "revision": 1,
    "producer_version": "openscan-crop/0.1.0",
    "logical_item_id": "item_P3",
    "item_kind": "print",
    "sequence_index": 3,
    "front_region": {
      "capture_id": "cap_front_01",
      "capture_sha256": "sha256:1111111111111111111111111111111111111111111111111111111111111111",
      "coordinate_space": "source_raw",
      "polygon_px": [[140.0, 3920.0], [2540.0, 3920.0], [2540.0, 6900.0], [140.0, 6900.0]],
      "rotation_deg": 0.0,
      "source_to_canonical_3x3": [1.0, 0.0, -140.0, 0.0, 1.0, -3920.0, 0.0, 0.0, 1.0],
      "retained_border_intent": "keep_polaroid_mount",
      "output_dimensions_px": { "width": 2400, "height": 2980 }
    },
    "back_association": {
      "status": "paired_blank",
      "capture_id": "cap_back_01",
      "capture_sha256": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
      "polygon_px": [[2560.0, 3920.0], [4960.0, 3920.0], [4960.0, 6900.0], [2560.0, 6900.0]],
      "rotation_deg": 0.0,
      "pair_confidence": 0.98,
      "flip_model_used": "sheet_horizontal",
      "blank_back_detected": true,
      "preserved_in_archive": true,
      "candidate_alternatives": []
    },
    "review_state": "confirmed"
  },
  {
    "schema_version": "render_repair.v1",
    "id": "ren_p1_rev1",
    "revision": 1,
    "producer_version": "openscan-color/0.1.0",
    "logical_item_id": "item_P1",
    "immutable_original_ref": {
      "capture_id": "cap_front_01",
      "item_geometry_revision": 1,
      "rgb_sha256": "sha256:3333333333333333333333333333333333333333333333333333333333333333",
      "ir_sha256": null
    },
    "working_space": "linear_display_p3",
    "film_physics": {
      "polarity": "positive",
      "stock_medium": "print_reflective",
      "film_base_Tb": [0.96, 0.94, 0.87],
      "density_formula": "-log10(T / T_b)",
      "noise_floor_epsilon": 0.0001,
      "crosstalk_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
    },
    "ir_registration": { "applied": false, "bailout_reason": "no_ir_plane_on_reflective_print", "row_drift_px": 0.0, "col_drift_px": 0.0, "ghost_correlation": null },
    "operations": [
      { "op_name": "icc_transform_to_linear_p3", "enabled": true, "params": { "intent": "relative_colorimetric" }, "model_or_algo_hash": "lcms2:2.16" },
      { "op_name": "beer_lambert_cyan_fade_recovery", "enabled": true, "params": { "survival_rgb": [0.58, 0.91, 0.95] }, "model_or_algo_hash": "openscan-fade:0.1.0" }
    ],
    "repair_safety": {
      "candidate_mask_sha256": null,
      "actual_changed_mask_sha256": null,
      "changed_fraction": 1.0,
      "outside_mask_byte_identical": true,
      "user_protected_regions_px": [],
      "user_overrides": []
    },
    "output_artifacts": {
      "master_rgb_tiff_sha256": "sha256:4444444444444444444444444444444444444444444444444444444444444444",
      "master_ir_tiff_sha256": null,
      "master_icc_profile": "Display P3",
      "preview_srgb_sha256": "sha256:5555555555555555555555555555555555555555555555555555555555555555"
    }
  },
  {
    "schema_version": "assertion.v1",
    "id": "asrt_p1_date_handwriting",
    "revision": 1,
    "producer_version": "openscan-enrich/0.1.0",
    "logical_item_id": "item_P1",
    "subject_kind": "item",
    "field_name": "exposure_date_edtf",
    "value": { "edtf": "1986-22", "precision": "season", "human_label": "Summer 1986" },
    "evidence": {
      "side": "back",
      "capture_id": "cap_back_01",
      "literal_transcription": "Summer 1986, Bodrum - Grandpa & Deniz",
      "region_px": [340.0, 1210.0, 1620.0, 1480.0],
      "coordinate_space": "canonical_oriented"
    },
    "provenance": { "asserted_by": "vlm_local", "model_id": "qwen3-vl-4b-instruct-q4", "confidence": 0.93 },
    "state": "confirmed",
    "superseded_revision": null,
    "conflicts_with_assertion_ids": ["asrt_p1_date_labstamp"]
  },
  {
    "schema_version": "assertion.v1",
    "id": "asrt_p1_date_labstamp",
    "revision": 1,
    "producer_version": "openscan-enrich/0.1.0",
    "logical_item_id": "item_P1",
    "subject_kind": "item",
    "field_name": "lab_processing_date_edtf",
    "value": { "edtf": "1986-09-04", "precision": "day", "human_label": "1986-09-04 (Lab print stamp)" },
    "evidence": {
      "side": "back",
      "capture_id": "cap_back_01",
      "literal_transcription": "KODAK SEP 04 86",
      "region_px": [1850.0, 2900.0, 2240.0, 3040.0],
      "coordinate_space": "canonical_oriented"
    },
    "provenance": { "asserted_by": "ocr_local", "model_id": "apple-vision-accurate", "confidence": 0.96 },
    "state": "confirmed",
    "superseded_revision": null,
    "conflicts_with_assertion_ids": ["asrt_p1_date_handwriting"]
  },
  {
    "schema_version": "assertion.v1",
    "id": "asrt_p2_face_rev1",
    "revision": 1,
    "producer_version": "openscan-enrich/0.1.0",
    "logical_item_id": "item_P2",
    "subject_kind": "face_region",
    "subject_key": "face_mehmet_01",
    "field_name": "person_identity",
    "value": { "local_person_id": "person_mehmet", "display_name": "Mehmet Aydemir", "box_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" },
    "evidence": { "side": "front", "capture_id": "cap_front_01", "literal_transcription": null, "region_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" },
    "provenance": { "asserted_by": "face_cluster", "model_id": "aurafaces-v1-onnx", "confidence": 0.64 },
    "state": "suggested",
    "superseded_revision": null,
    "conflicts_with_assertion_ids": []
  },
  {
    "schema_version": "assertion.v1",
    "id": "asrt_p2_face_rev2_reject",
    "revision": 2,
    "producer_version": "openscan-ui/0.1.0",
    "logical_item_id": "item_P2",
    "subject_kind": "face_region",
    "subject_key": "face_mehmet_01",
    "field_name": "person_identity",
    "value": { "local_person_id": "person_mehmet", "display_name": "Mehmet Aydemir", "box_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" },
    "evidence": null,
    "provenance": { "asserted_by": "user", "model_id": null, "confidence": 1.0 },
    "state": "rejected",
    "superseded_revision": 1,
    "conflicts_with_assertion_ids": []
  },
  {
    "schema_version": "assertion.v1",
    "id": "asrt_p2_face_rev3_assign",
    "revision": 3,
    "producer_version": "openscan-ui/0.1.0",
    "logical_item_id": "item_P2",
    "subject_kind": "face_region",
    "subject_key": "face_mehmet_01",
    "field_name": "person_identity",
    "value": { "local_person_id": "person_ali", "display_name": "Ali Aydemir", "box_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" },
    "evidence": null,
    "provenance": { "asserted_by": "user", "model_id": null, "confidence": 1.0 },
    "state": "confirmed",
    "superseded_revision": 2,
    "conflicts_with_assertion_ids": []
  },
  {
    "schema_version": "export_receipt.v1",
    "id": "exp_gp_p2_attempt1",
    "revision": 1,
    "producer_version": "openscan-export/0.1.0",
    "attempt_id": "batch_exp_20261208_01",
    "destination": { "kind": "google_photos", "target_id": "album_bodrum_1986", "contract_version": "gphotos_v1_2026" },
    "logical_item_id": "item_P2",
    "item_revision_refs": { "geometry_rev": 2, "render_rev": 1, "assertion_revs": [3] },
    "field_projection_policy": {
      "edtf_display_anchor_used": null,
      "person_tags_to_keywords": false,
      "back_handling": "separate_linked_asset",
      "tz_inference_rule": "location_derived_disclosed"
    },
    "side_selection": "front_primary",
    "payload_sha256": "sha256:6666666666666666666666666666666666666666666666666666666666666666",
    "retained_payload_path": "archive/export_spool/exp_gp_p2_attempt1.jpg",
    "status": "uncertain_lost_ack",
    "remote_id": null,
    "field_outcomes": {
      "media_bytes": "submitted",
      "date": "unobservable",
      "gps": "unobservable",
      "mwg_faces": "unsupported"
    }
  },
  {
    "schema_version": "export_receipt.v1",
    "id": "exp_gp_p2_attempt2_reconciled",
    "revision": 2,
    "producer_version": "openscan-export/0.1.0",
    "attempt_id": "batch_exp_20261208_02",
    "destination": { "kind": "google_photos", "target_id": "album_bodrum_1986", "contract_version": "gphotos_v1_2026" },
    "logical_item_id": "item_P2",
    "item_revision_refs": { "geometry_rev": 2, "render_rev": 1, "assertion_revs": [3] },
    "field_projection_policy": {
      "edtf_display_anchor_used": null,
      "person_tags_to_keywords": false,
      "back_handling": "separate_linked_asset",
      "tz_inference_rule": "location_derived_disclosed"
    },
    "side_selection": "front_primary",
    "payload_sha256": "sha256:6666666666666666666666666666666666666666666666666666666666666666",
    "retained_payload_path": "archive/export_spool/exp_gp_p2_attempt1.jpg",
    "status": "reconciled",
    "remote_id": "GP_MEDIA_ITEM_987654",
    "field_outcomes": {
      "media_bytes": "accepted",
      "date": "visible_searchable",
      "gps": "visible_searchable",
      "description": "accepted",
      "mwg_faces": "unsupported"
    }
  }
]
```

> **Traceability Guarantee:** From the records above, any independent auditor can reconstruct:
> - Original immutable front & back captures (`cap_front_01`, `cap_back_01`),
> - Exact manual recovery of `P2`'s shifted back (`geom_p2_rev1 -> geom_p2_rev2`) while preserving `P3`'s blank back (`preserved_in_archive: true`),
> - Why `P1` retains seasonal EDTF `1986-22` alongside the September lab print stamp without overwriting either,
> - Why `P2`'s face was reassigned cleanly from `Mehmet` to `Ali` (`rev 1 -> 2 -> 3`), and
> - How `P2`'s lost Google Photos acknowledgment recovered using identical retained bytes (`sha256:6666...`) without duplicating `P1` or `P3`.
