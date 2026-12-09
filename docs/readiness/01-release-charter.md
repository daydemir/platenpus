# 01 — Release Charter

**Status:** Pre-build frozen specification (ready for repository initialization under `daydemir/`)  
**Scope Rule:** This document defines the v1 release target, platform wedge, competitive baselines, hardware expansion rules, and explicit stop/narrow criteria before writing implementation code.

---

## 1. Mission & Primary User Outcome

Deliver a **local-first, open-source photo and film scanning archive studio** that lets an ordinary user take a mixed physical shoebox of family prints and film, digitize both sides cleanly with original fidelity preserved, date and locate batches with minimal friction, organize people locally, and push searchable, recoverable memories into **Apple Photos**, **Google Photos**, **Immich**, or archival folders—without subscriptions, hardware lock-in, or fragile 1990s modal dialogs.

---

## 2. North-Star Release Test: The 40-Print Family Box Test

All seven `$climb` loops run in tandem on decoupled fixtures, **but v1 ships only when one real end-to-end integration path passes the 40-Print Family Box Test** (`capture -> pairing -> review -> destination export -> destination readback`):

### Workload Specification
- **40 physical family prints** drawn from a realistic household box containing:
  - Mixed print sizes (`3.5x5`, `4x6`, `5x7`, Polaroid/Instax, white-bordered and borderless prints, slightly curled or vintage deckled edges).
  - **Annotated backs** (handwritten cursive/pencil/ballpoint notes, lab date stamps, return addresses distinct from depicted locations) AND **intentionally blank backs**.
  - **Partial/approximate dates** (e.g., `"Summer 1986"`, `"circa 1972"`, `"Dec '94"`, plus conflicting front quartz stamp vs back note).
  - **Two similarly named places** (to catch false auto-geocoding or bulk-stamp collisions).
  - **Visually similar relatives** (e.g., siblings or parent/child across decades, plus unknown bystanders).
  - **One planted interrupted export** (simulated network/API interruption mid-upload requiring recovery without silent loss or duplication).

### Verification by a Second Person
After the operator completes archiving the box into the chosen destination (primary launch target: **Apple Photos** on macOS):
1. A **second person** (who did not scan the box) must independently **retrieve 5 pre-specified photos** in the destination library,
2. **Read the correct matching back inscription/image** for each retrieved print, and
3. **Identify which dates are approximate/fuzzy vs exact.**

### Release Acceptance Bar
- **Hands-on time:** **>= 25% lower median hands-on time** than the fastest eligible baseline on equivalent boxes (paired operator study, counterbalanced order, paired 95% confidence interval strictly excluding zero improvement).
- **Separate elapsed reporting:** Total wall-clock elapsed time (including background OCR/ML/upload queues) is reported separately so a system cannot game hands-on time by stalling the user in a multi-hour background queue.
- **Zero-defect archive gates:**
  - **5/5** successful second-person retrieval and verification.
  - **0** silent omissions (dropped prints, lost annotated backs, or unrecorded upload failures).
  - **0** wrong committed front-to-back pairs.
  - **0** source-file mutations (original captured bytes remain checksum-immutable).
- **Failure rule:** Timeouts and abandoned boxes count as failures, never excluded from denominators.

---

## 3. Direct Baselines

We measure honestly against real domain peers rather than cherry-picking weak targets:

| Workflow | Direct Baselines | Primary Sources |
|---|---|---|
| **Family Print Box (End-to-End)** | **FrontBack Scanner + Timeline Scan**, **Epson FastFoto (FF-680W)**, **ScanSpeeder**, **VueScan**, and **Native Capture + digiKam** | [FrontBack Scanner](https://timelinescan.com/frontback-scanner/), [Timeline Scan Help](https://timelinescan.com/help/), [FastFoto Settings](https://files.support.epson.com/docid/cpd5/cpd50895/source/scanners/source/scanning_software/reference/available_settings_fastfoto.html), [ScanSpeeder](https://scanspeeder.com/), [VueScan Manual](https://www.vuescan.com/vuescan/html/vuescan-manual.pdf#page=102), [digiKam Metadata](https://docs.digikam.org/en/setup_application/metadata_settings.html) |
| **Film Negatives & Slides** | **Negative Lab Pro** (Plugin + Desktop), **SilverFast 9** (NegaFix / iSRD), **VueScan Pro**, **negaflow** (`Apache-2.0`), **Darktable Negadoctor**, **NegPy** (`GPL-3.0`) | [Negative Lab Pro](https://www.negativelabpro.com/), [SilverFast 9](https://www.silverfast.com/en/), [negaflow](https://github.com/habinsong/negaflow), [Darktable Negadoctor](https://docs.darktable.org/usermanual/5.6/en/module-reference/processing-modules/negadoctor/), [NegPy](https://github.com/marcinz606/NegPy) |

*Rule:* A competitor that cannot perform a stage receives an explicit **capability-gap entry** rather than an invented quality score.

---

## 4. Launch Platform & Single-GUI Discipline

1. **One GUI first — macOS SwiftUI:** Build the first shipping desktop app in native **SwiftUI** on macOS targeting the primary **Apple Photos** + archival folder workflow.
2. **Portable CLI-first Rust Core (`openscan-core` / `openscan`):** All capture-independent processing (cropping, front/back pairing, densitometry/film inversion, IR/software restoration, OCR/face enrichment, MWG/EDTF archive semantics, export state machines, and `$climb` evaluators) lives in a **permissively licensed (`Apache-2.0` / `MIT`) Rust core** shared identically by the CLI and SwiftUI (via UniFFI).
3. **Explicit Deferrals (Cut from v1):**
   - **Defer Tauri v2 / Windows & Linux GUIs** until the macOS v1 box test wins and second-platform launch demand is validated (avoids maintaining two crop canvases, accessibility trees, and state recovery UIs before earning users).
   - **Defer custom Metal compute kernels** until CPU/SIMD (`Rayon` + `Accelerate` / Core Image / ONNX Runtime CoreML EP) exhibits a measured latency bottleneck on the `$climb` bench.

---

## 5. Initial Acquisition Wedge & Coexistence Invariant

### v1 Acquisition Paths (Verified First)
1. **macOS Direct:** Apple **`ImageCaptureCore`** (`ICScannerDevice`) for locally installed ICA/AirScan scanners, plus clean-room **eSCL** when needed without duplicating SANE.
2. **File & Watch-Folder Ingest (Print, Film & Camera Scanning):** Ordinary **TIFF, JPEG, PNG, 16-bit Linear RGB, 4-channel/dual-plane RGBI TIFF, and DNG/RAW** imports from existing vendor utilities (Epson Scan 2, VueScan Raw, SilverFast HDRi, or camera-scanning rigs).
   - *Camera scanning policy:* Treat camera scanning as **file ingest first** (recording camera, lens, illumination, orientation, and color profile). Add `libgphoto2` / `ICCameraDevice` tethering only after measured user demand. Camera model counts **never** inflate scanner compatibility totals.
3. **Linux & Windows CLI Validation:** On Linux, talk to **installed system SANE / `sane-airscan`** via an isolated, independently useful executable; on Windows, evaluate **installed WIA 2.0 / TWAIN** sources (including evaluating `NAPS2` worker architecture) on real Windows hosts before writing custom driver stacks.
4. **Publication Transparency:** Publish **Direct Acquisition**, **Vendor-Assisted Acquisition**, and **File-Only Processing** as strictly separate columns on every compatibility table.

### Coexistence Invariant (Hard Requirement)
Every consumer-supported acquisition path **must**:
- Run cleanly as an **unprivileged ordinary user**, and
- Leave the manufacturer's / Apple's / Windows' own scanning software **working identically** after scan completion, mid-scan cancellation, USB disconnect, and app close.
- **Banned in consumer flows:** Zadig WinUSB driver swaps, `sudo`/root escalation, `killall PTPCamera`/`ImageCaptureExtension`, or forced USB interface stealing. If a vendor daemon holds exclusive USB access (`kIOReturnExclusiveAccess`), report the holding owner and alternate acquisition routes cleanly.

---

## 6. Hardware Expansion Admission Gate (Replacing Blanket Driver Promises)

We **explicitly cancel** any blanket upfront commitment to write clean-room drivers across six scanner families (`Plustek GL128`, `Epson V600`, `FastFoto`, `Coolscan V/5000/9000`, `PIE`, `ScanSnap`). Instead, a new direct-driver family is admitted **one family at a time**, ranked by **additional households served per maintenance week**, and **only** when all 5 criteria are met:

1. **Measured unmet demand** (users blocked from the workflow by missing OS/ICA/WIA/SANE support or missing 16-bit/IR capabilities).
2. **Missing user-critical capability** not solvable via ordinary OS bridges or existing file ingest.
3. **Hardware verification capacity:** At least **two physical units** or **two independent physical operators** able to run cold-start, cancel, disconnect, and precision tests on real hardware.
4. **Clean redistributable path:** Proven clean-room protocol spec + permissive implementation without redistributing proprietary firmware or interpreter blobs.
5. **Named maintainer** committing to OS/hardware regression upkeep.

---

## 7. Explicit Stop / Narrow Criteria

Stop or narrow product scope immediately if baseline measurement demonstrates either of the following:
- **Market Parity Trigger:** If **FrontBack Scanner + Timeline Scan** (or Epson FastFoto + Apple Photos/digiKam) already beats or matches our 40-Print Family Box target (time, accuracy, second-person retrieval) across standard scanners with no material workflow gap, **narrow** immediately to the missing wedge (e.g., open-source multi-scanner film+IR+archive CLI) or halt UI buildout.
- **Driver ROI Trigger:** If reliable coexistence on a target OS requires kernel-level driver replacement (e.g., WinUSB/Zadig on Windows or removed FireWire on macOS 26+), classify that scanner as **vendor-assisted file ingest** or **Linux SANE host only** rather than promising unsupported native USB acquisition.
