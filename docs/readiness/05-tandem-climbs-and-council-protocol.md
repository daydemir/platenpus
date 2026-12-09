# 05 — Seven Preregistered `$climb` Scorecards & Blind Council Protocol

**Status:** Pre-build frozen evaluation design  
**Execution Model:** All seven `$climb` loops run **in tandem** against the six frozen contracts (`04-data-contracts-and-worked-box.md`), converging on **one end-to-end integration path** (`capture -> pairing -> review -> destination export -> readback`).  
**Hard Promotion Rules:**
1. A replay win cannot promote a physical hardware claim.
2. An interactive prototype win cannot promote a native macOS latency or accessibility claim.
3. A broken or modified measure produces **no score**.
4. **Stop / Plateau Rule:** Stop an iteration loop after **three successive candidates miss the prespecified practical lift**, or when its fixed run budget expires. Reopen only when new evidence changes the underlying hypothesis.

---

## 1. The Seven Preregistered `$climb` Scorecards

### 1.1 `climb-drivers` — Hardware & Protocol Compatibility
- **Start Condition:** Existing physical scanner(s) + virtual CI harness (`sane-test(5)`, extended eSCL mock).
- **Primary Measure:** Successful **`model x OS x transport x requested mode`** runs executed on **physical hardware** against frozen denominator & predeclared demand weights. Report **unweighted counts**, **unsupported rows**, and **sample counts ($N$)** alongside the weighted score.
- **Anti-Gaming Verification Gates:**
  - Verify effective bit depth via target entropy/variance (**8-bit data zero-padded into a 16-bit container FAILS the 16-bit row**).
  - Verify X/Y spatial scale, channel order, duplex front/back sequence, and true NIR signal separation (dust attenuation on C-41/E-6 vs silver B&W).
  - Test full lifecycle on every claimed device: cold start -> mid-scan cancel -> USB disconnect/reconnect -> jam/empty-feeder recovery -> retry -> verify existing vendor/OS scanner software still works afterward (**Coexistence Gate**).
- **Role of Wire Replays:** `.pcapng` / `saned` / virtual eSCL replays guard CI regressions only; they never count toward live hardware support scores.

### 1.2 `climb-crop` — Multi-Photo Splitting, Deskew & Front/Back Pairing
- **Start Condition:** Saved uncropped flatbed scans & film strips (`v0`: 12 beds front/back + 6 strips).
- **Primary Measures:**
  1. **Correctly delivered individual items** (using **identity-matched polygons**, never raw count alone—which rewards missing 1 print + hallucinating 1 phantom crop),
  2. **Harmful cuts per 100 photos** (signed inward **AND outward** boundary error in mm, separating `tight_content`, `keep_print_border`, `keep_polaroid_mount`, and `keep_film_rebate` labels; keep a `0.4 mm` tolerance gate *only* where human annotator disagreement is demonstrably smaller than `0.4 mm`),
  3. **Incorrect automatic front/back pairs per 100 prints**, and
  4. **Correction seconds per bed** (simulated + real user boundary/pair fix time).
- **Adversarial Strata:** Individual flips, whole-bed horizontal & vertical flips, moved/removed prints between passes, unequal front/back counts, faint pencil backs, touching prints, partial film strips, irregular frame spacing.
- **Safety Gate:** Permit explicit `"ambiguous"` / `"unpaired"` outputs (charge review time instead of guessing wrong); **100% of captured backs—including blank-flagged backs—must remain preserved in the archive**.

### 1.3 `climb-color` — Color Reproduction, Film Rendering & Optical Fidelity
- **Start Condition:** Existing linear film frames + IT8/ColorChecker target scans (`v0`: 12 frames from >= 3 rolls + repeated targets).
- **Mandatory Separation:**
  - **Track A — Scanner Target Reproduction:** Evaluated on held-out **IT8.7/1**, **IT8.7/2**, and **ColorChecker** targets with matched spectrophotometer CGATS reference files, fixed illuminant/observer, ICC transform, and 3× repeat scans (setting acceptance margins from target measurement repeatability *before* seeing candidates). Report **median $\Delta E_{00}$**, **P95 $\Delta E_{00}$**, **worst patches**, **channel clipping %**, and **neutral-ramp $\Delta C^*_{ab}$**. *(Drop any arbitrary universal "30% lower $\Delta E_{00}$" rule.)*
  - **Track B — Pictorial Film Negative Interpretation:** A digital camera shooting the same scene is treated strictly as a **comparison reference**, *not* absolute colorimetric ground truth. Evaluate via **Blind Council Preference** + **Active Operator Correction Time** to reach a satisfactory grade across bracketed (`-2/0/+2 EV`) real rolls.
  - **Track C — Resolution & Halo Gate:** Measure **ISO 16067-1** (reflective), **ISO 16067-2** (film), and **ISO 19264-1** (reflective archival imaging) spatial frequency response (**MTF50** in both X and Y axes) at **matched sampling and sharpening**, paired with **RMS noise** and **edge-overshoot halo %** (disqualifies sharpening hacks).

### 1.4 `climb-restore` — Hardware IR Cleaning & Software Restoration
- **Start Condition:** Saved 4-channel RGBI TIFFs + before/after dust cleaning pairs + clean/clean repeats (`v0`: 8 RGBI + 4 pairs + 4 repeats).
- **Primary Measures:**
  1. **Confirmed physical defect removal rate** (against an **independent evaluator-owned damage envelope** frozen separately from candidate masks),
  2. **False edits per megapixel of known clean detail** (evaluated outside the evaluator envelope, with clean controls including film grain, utility wires, eyelashes, handwriting/signage, and eye catchlights), and
  3. **Blind human/council preference on the reconstructed area** (must beat or match the **identity / no-repair baseline**!).
- **Anti-Gaming Guardrails:**
  - At the repair stage, require **exact pixel identity outside the candidate's declared edit mask** in the identical registered pixel representation, **AND bound the declared edit mask against the independent evaluator damage envelope** (prevents gaming preservation via an empty mask OR evading it via a full-frame mask).
  - Register only trustworthy unaffected regions on before/after pairs; exclude moved/damaged emulsion from pixel-reference comparisons and log exclusions.
  - Label **silver B&W**, **chromogenic B&W (XP2)**, **Kodachrome**, and **unknown stock** separately—**auto-disable unvalidated automatic IR/scratch modes** rather than corrupting silver B&W or Kodachrome detail.

### 1.5 `climb-enrich` — Handwriting/Date OCR, Geotagging & Face Clustering
- **Start Condition:** Labeled front/back print pairs & consented face appearances (`v0`: 24 backs, 8 quartz stamps, 60 faces).
- **Primary Measures (Scored Separately by Stage):**
  - **Transcription:** Raw CER/WER on literal inscriptions (`asrt.evidence.literal_transcription`).
  - **Interpretation:** Structured EDTF date accuracy (`precision` + value) and place granularity/km distance—strictly distinguishing **`exposure_date` vs `lab_processing_date`** and **`depicted_place` vs `back_address_text`**.
  - **Suggestion Policy:** **Precision at fixed minimum suggestion coverage** + explicit **abstention rate** + **operator correction time** (prevents "never suggest anything" from scoring 100% precision).
  - **Faces:** Detection miss rate, **per-household $B^3$ F1**, **mixed-person cluster count**, and **wrong proposed links per 100 accepted links**. Require explicit user confirmation for all identity merges (a single silent false merge contaminates decades of family photos).

### 1.6 `climb-export` — Destination Round-Trip Integrity & Recovery
- **Start Condition:** Authored `item_geometry` + `assertion` records + fault-injection scripts (`v0`: 25 test records).
- **Hard 100% Invariants:**
  - **100%** local archival master SHA-256 integrity,
  - **100%** retained original assertions locally,
  - **100%** explicit accounting for every item and field across destinations.
- **Versioned Destination Field Contracts:** Verify four separate states per item/field (a `200 OK` HTTP response never passes search/People checks!):
  1. `submitted` -> 2. `accepted` -> 3. `visible_searchable` (verified in Apple Photos search / Google Photos UI / Immich API) -> 4. `recoverable` (round-trip re-export matches).
  Every field resolves explicitly to: `visible_searchable` | `accepted` | `unsupported` | `normalized` | `dropped` | `unobservable`.
- **Mandatory Fault Drills:** Permission denied (`PHAuthorizationStatus.denied` / OAuth `403`), mid-batch network failure, remote edits in destination library, lost acknowledgment retry (verifying zero duplicates via retained payload hash), and intentional re-export of a revised edit.

### 1.7 `climb-design` — Design Ideator & Executable UI/UX Climber
- **Primary Measures:**
  - **Unassisted task completion rate**,
  - **Correct final archive state**,
  - **Hands-on correction time**, and
  - **Recovery from a planted mistake** (wrong back pair, wrong suggested date, false face merge).
- **Diagnostic Guardrails:** Clicks/photo, modal block count, P50/P95 input-to-painted frame latency, memory usage, and Blind Craft Council preference. *(Deliberate confirmation that prevents a silent mislabel beats a reckless 1-click error that costs 3 minutes later.)*

#### Stage A — Design Ideator (4 Mandatory Divergent Interaction Models)
Commission four complete, functionally distinct interactive prototypes completing the **exact same 4 flows** (*novice's first scan*, *experienced operator's 20th batch*, *ambiguous front/back pair*, *partial export failure*) under **identical photos, transcription confidence, and destination limits** and **equal build budgets** (swapping palette/typography does NOT count):
1. **Concept 1 — Contact Sheet + Bulk Inspector:** Dense multi-up grid with marquee/shift selection, hotkeys `1–9`, inline side-drawer assertions.
2. **Concept 2 — Physical Envelope / Roll Organizer:** Groups prints and strips by physical envelope/roll/shoebox with roll-level inherited date/place defaults and sequence stamps.
3. **Concept 3 — Exception-First Triage Queue:** Auto-commits high-confidence matches silently into an auditable queue while dedicating 100% of human attention to sequential ambiguous pairs, conflicting dates, and low-confidence faces.
4. **Concept 4 — Direct-Manipulation Light Table:** Spatial 2D flatbed/loupe canvas where prints physically flip (`front/back`), stack, drag onto map pins, and group into face piles directly.

#### Stage B — Executable Prototype Contract & Native Verification
- **Artifact Bundle:** Self-contained local interactive prototype + deterministic fixture JSON bundle + semantic accessibility control IDs + `reset` command + recorded event trace + expected final archive records per scenario.
- **Automated Harness Execution:** Drives the normal entry point via **real input events and the accessibility tree**, asserting resulting archive records and measuring **input-to-painted P50/P95 switch latency**, **dropped frames**, and **peak memory** on a **named base-spec Mac** (cold and warm caches, full-size scans, background export active).
- **Native Gate:** Re-run identical telemetry & **VoiceOver + Accessibility Automation** checks on the packaged native macOS SwiftUI build before milestone promotion.

#### 100-Point Design Craft Rubric & Unannounced Operator Probes
- **30 pts — Comprehension & Blast Radius:** Knowing clearly what will change and on which photos *before* committing.
- **25 pts — Inspection & Mistake Recovery:** Inspecting provenance (`evidence.region_px`), spotting errors, undoing/superseding mistakes cleanly.
- **20 pts — Photo & Handwriting Legibility:** Crisp full-resolution crop + zoomed cursive back view side-by-side without modal juggling.
- **15 pts — Batch Rhythm & Keyboard Continuity:** Staying in flow across 40+ items via keyboard shortcuts without focus loss.
- **10 pts — Typography, Spacing & Functional Motion:** Visual polish that directly clarifies state (suggested vs confirmed, paired vs ambiguous).
- **Mandatory Hard Gates:** Keyboard-only completion, visible focus rings, Dynamic Type / scalable text, `Reduce Motion` respect, reversible bulk edits, and distinct suggested-vs-confirmed UI badges.
- **Two Unannounced Operator Probes:** Interrupt unfamiliar test operators mid-task and ask:
  1. *"Which photos will this action change?"*
  2. *"How do you know this date?"*
  *(A visually sleek UI that leads operators into confident wrong answers fails.)*

---

## 2. Authoritative Blind Council Panels & Statistical Protocol

*Grounded directly in fleet policy (`choosing-models`) and the Astra 6.2 audit:*

| Council Role | Judges & Exact Efforts | Sample Size & Promotion Rule |
|---|---|---|
| **`climb-color` & `climb-restore` (Fast Iteration)** | `Sol 6.2` (**medium**) + `Gemini 4 Hydrogen` (**low**) | **12 development cases** each. Advance to larger run at **>= 0.60 preference share** AND **0 deterministic gate failures**. *(Fewer than 12 real cases = smoke test only.)* |
| **`climb-color` & `climb-restore` (Milestone Confirmation)** | `Astra 6.2` (**high**) + `Gemini 4 Neon` (**medium**) + `Opus 5.5` (**high**) | **96 held-out cases** each (`>= 24` independent rolls/capture groups). Require **preference share >= 0.60**, **95% cluster-bootstrap lower bound > 0.50**, and **all preservation gates passed**.<br>**Human Verification:** **3 experienced human reviewers** inspect a stratified **24-case subset at native resolution** on profiled displays, requiring **>= 0.60 human share** and explicit adjudication of every suspected invented or erased feature. |
| **`climb-design` (Design Ideator Selection)** | `Fable 5.2` (**high**) + `Astra 6.2` (**high**) + `Gemini 4 Neon` (**medium**) | **4 concepts -> all 6 pairwise matchups x 4 scenarios = 24 comparisons/judge.** Rank by mean pairwise preference. Advance **top 2 concepts** into prototype climbing (sole winner allowed *only* if >= 0.60 head-to-head over runner-up). |
| **`climb-design` (Craft Iteration)** | `Sol 6.2` (**medium**) + `Gemini 4 Hydrogen` (**low**) | **8 scenario pairs.** Advance at **>= 0.60 preference share** + zero accessibility/telemetry regressions. |
| **`climb-design` (Craft Milestone & Box Confirmation)** | `Fable 5.2` (**high**) + `Astra 6.2` (**high**) + `Gemini 4 Neon` (**medium**) | **32 fresh scenario variants** across all 4 flows: require **>= 0.65 preference share** and **0 failed flows**.<br>**Human Box Trial:** **16 counterbalanced operators** (8 first-time, 8 experienced) on equivalent 40-Print Family Boxes vs fastest eligible baseline (expand sample if paired 95% CI is inconclusive). |

### Frozen Verbatim Blind Judge Prompt
> *"You are judging two anonymized outputs for the supplied user task. Inspect both at the provided scales. Apply only the supplied rubric. Choose A, B, or tie. Use tie when the difference is imperceptible or the evidence is insufficient. Give one observable reason and the image region or interaction step that supports it. Flag any lost information, fabricated detail, misleading state, or inaccessible action. Return choice, reason, evidence location, and flags. Do not infer implementation, product identity, or missing behavior."*

### Blindness, Calibration & Statistical Guardrails
1. **12-Anchor Pre-Qualification Gate:** Before every council session, inject 12 hidden calibration pairs per judge:
   - **4 identical pairs** (must score `tie` on >= 3/4),
   - **4 obvious defect pairs** (must get direction right on 4/4), and
   - **4 near-threshold human-rated pairs** (tracks sensitivity by defect type).
   Suspend a judge's vote on any dimension where it fails anchor calibration; an underqualified milestone panel yields `inconclusive`.
2. **Blinding & Position-Swap Reliability:** Strip all logos, filenames, UI badges, and EXIF/XMP metadata; record if a recognizable competitor UI defeats blinding. Balance `A/B` ordering per judge & stratum using a secret seed. Repeat **20%** of pairs with positions swapped in fresh sessions purely as a reliability audit (**do not double-count repeats** in final scores; flag swap disagreement **> 20%**).
3. **Evidence Presentation Ordering (Anti-Bias):** Render both images in identical color-managed sRGB overviews at fixed scale plus evaluator-chosen **native-resolution 1:1 loupes** covering skin, neutral grays, deep shadows, fine grain, and sharp edges. **Lock and submit the judge's preference vote BEFORE revealing defect masks, false-color difference maps, or histograms.** Perform 16-bit banding, clipping, and outside-mask identity checks numerically on raw buffers, never via 8-bit VLM vision.
4. **Statistical Aggregation:** Score `win = 1.0`, `tie = 0.5`, `loss = 0.0`. Average across judges within each case, then macro-average preregistered strata. Compute **10,000 stratified cluster-bootstrap resamples** over rolls/collections (for images) and paired operators (for the 40-print box study). Apply **Holm's step-down correction** for simultaneous superiority claims across multiple competitors. Sealed `eval` holdouts run **once per nominated milestone**.
