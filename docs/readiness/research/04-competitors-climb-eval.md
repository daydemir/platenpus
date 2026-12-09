# Scanning Software Competitive Landscape, Architecture Trade-offs & `$climb` Benchmark Design

*Primary-source research report prepared for the scanning software project.*  
*Verification policy: every claim is anchored to official documentation, source repositories, standards bodies, or verified user/community issue reports; items that could not be directly verified from a primary source (e.g., behind dynamic stores or WAFs) are explicitly flagged.*

---

## Executive Summary

The consumer and enthusiast scanning market is split across four disconnected silos—each leaving major gaps for anyone digitizing physical photo archives, film negatives, and documents:

1. **Legacy universal driver suites** (**VueScan**, **SilverFast 9**) solve hardware compatibility (up to 8,000 scanners in VueScan) and infrared (IR) capture, but trap users in 1990s modal tab UIs, erratic exposure/film-base locks, per-scanner serial lock-in (SilverFast), recurring subscription creep (VueScan), and zero photo-archive workflows (no GPS picker, face clustering, back-of-photo OCR, or Apple/Google Photos export).
2. **Hardware-locked or vendor utilities** (**Epson Scan 2 / FastFoto FF-680W**) ship brittle macOS drivers that repeatedly break across macOS upgrades, tie fast batch print feeding to ~$530–$630 proprietary hardware, and omit film, advanced metadata, and modern library sync.
3. **Film-only inverters** (**Negative Lab Pro**, **Darktable Negadoctor**, **NegPy**) deliver strong negative color science—and NegPy (`marcinz606/NegPy`, Rust + Python + WebGPU) even drives Plustek/Coolscan/SANE scanners with IR dust removal—but none handle flatbed reflective multi-photo print batches, white-on-white print separation, back-of-photo handwriting OCR, or Apple Photos / Google Photos round-trip archiving.
4. **Open-source document scanners** (**NAPS2**, **Skanpage**, **gscan2pdf / scantpaper**, **MacScannerX**) focus on PDF/ADF document capture and Tesseract OCR; none implement 48/64-bit RGB+IR capture, film inversion, IT8 calibration, or photo-archive metadata/AI enrichment.

**Architectural recommendation:** A **Rust core CLI + library** (`Apache-2.0` / `MIT`, wrapping `sane`, `eSCL/AirScan`, Windows `WIA/TWAIN`, `lcms2`, `ort` ONNX Runtime, and `ExifTool`/MWG metadata) exposed via **UniFFI / C ABI** to a **native SwiftUI shell on macOS** (unlocking first-class `ImageCaptureCore`, `PhotoKit` / `PHAssetCreationRequest`, and `Vision.framework` OCR/face detection) and **Tauri v2** (or Slint) on Windows/Linux. Invoking `ArgyllCMS` only as an isolated external CLI subprocess avoids `AGPL-3.0` contamination while keeping the core permissively licensed.

---

## 1. Competitive Matrix & Real User Pain Points

### 1.1 Comprehensive Matrix

| Product | Primary Domain | OS Support | License / Pricing (Verified) | Hardware / Protocol Support | Film / IR / IT8 | Archive & AI Features (Multi-Crop, Back OCR, Faces, GPS, Cloud Export) | Top User Pain Points |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **VueScan** ([hamrick.com](https://www.hamrick.com/)) | Universal driver & film/doc/photo scanner | Win, macOS, Linux | Proprietary. **Standard:** $9.95/mo, $39.95/yr, or $99.95 one-time ($89.95 sale); **Pro:** $19.95/mo, $79.95/yr, or $199.95 one-time ($179.95 sale; 1 yr updates on one-time) ([reg.html](https://www.hamrick.com/reg.html)) | Built-in drivers for **8,000+ scanners** ([hamrick.com](https://www.hamrick.com/)) + raw file re-scan | Pro only: film/slides, **IR dust clean**, **IT8 calibration**, ICC, RAW/DNG ([editions](https://www.hamrick.com/support/frequently-asked-questions/vuescan-options-by-edition.html)) | Basic flatbed **Multi Crop** (Standard+); Tesseract OCR; **no** GPS picker, face tagging, back-of-photo pairing, or Apple/Google Photos export | Dated tab/dropdown UI; confusing *Lock Exposure / Lock Film Base / Lock Image Color* state interactions; erratic multi-crop bounding & double-scanning bugs; subscription push & 1-yr update cap on one-time licenses |
| **SilverFast 9** ([silverfast.com](https://www.silverfast.com/en/)) | High-end photo & film scanner suite | Win, macOS | Proprietary, **per-scanner serial-locked**. Dynamic store pricing by model ([buyonline](https://www.silverfast.com/buyonline/en.html)); secondary/press pricing ~$49 SE, ~$99 SE Plus, ~$249 Ai Studio, ~$399–$498 Archive Suite (*exact per-SKU USD unverified directly due to dynamic selector*) | Custom per-model drivers (Plustek, Epson, Nikon, Reflecta, etc.) ([supported](https://www.silverfast.com/product/SilverFast+9/892/en.html)) | **NegaFix**, **iSRD** (IR) / **SRDx**, Multi-Exposure, **Auto IT8** (Ai Studio / Archive Suite) ([Ai Studio](https://www.silverfast.com/products-overview-products-company-lasersoft-imaging/silverfast-scanner-software/silverfast-ai-studio/), [Archive Suite](https://www.silverfast.com/silverfast-archive-suite/)) | Frame detection & JobManager batching; **no** GPS picker, face clustering, handwriting OCR, or Apple/Google Photos export | Strict **single-scanner hardware lock-in** (secondhand buyers blocked by "already registered" serials); frequent macOS upgrade crashes (`EXC_BAD_ACCESS`), Apple Silicon batch freezes, fullscreen Retina crashes |
| **NAPS2** ([cyanfish/naps2](https://github.com/cyanfish/naps2)) | Document & PDF scanner + `.NET` SDK | Win, macOS, Linux | **GPL-2.0-or-later** (application & `NAPS2.Sdk`); `NAPS2.Escl.*` & `NAPS2.Images.*` additionally **LGPL-2.1-or-later** ([LICENSE](https://raw.githubusercontent.com/cyanfish/naps2/master/LICENSE), [README](https://raw.githubusercontent.com/cyanfish/naps2/master/README.md)) | WIA, TWAIN, SANE, eSCL, Apple `ImageCaptureCore` | **None** (no negative inversion, no IR channel, no IT8/ICC film workflow) | Tesseract OCR, PDF/TIFF/JPEG/PNG export; **no** multi-photo crop/deskew, no photo-back linking, no face/GPS/Photos export | Zero film or photo-archiving features; GPL-2.0 copyleft on `NAPS2.Sdk`; document-centric UI |
| **Epson Scan 2 / FastFoto (FF-680W)** | Vendor flatbed & high-speed photo ADF | Win, macOS | Bundled proprietary software; FF-680W hardware **$629.99 MSRP** (~$529.99 street/sale) | Epson hardware only (FF-680W: 600 DPI optical, 1200 DPI interpolated, ~1s/photo @ 300 DPI) | Epson Scan 2 supports flatbed film holders; FastFoto FF-680W is **print-only** (no film, no IR) | FastFoto scans print front+back in one ADF pass, basic auto-crop/rotate/fade-restore; **no** back handwriting OCR, face tagging, or Apple Photos `PHAsset` metadata sync | **Hardware lock-in** ($530–$630); macOS update breakages & "scanner busy/offline" dropouts; dumbed-down macOS Epson Scan 2 UI; historical FF shadow "checkerboard" noise; brittle prints jam without carrier sheet |
| **Photomyne** ([photomyne.com](https://www.photomyne.com/pricing)) | Mobile camera photo/slide/neg scanner | iOS, Android, Web | Proprietary SaaS: **$19.99/mo**, **$59.99/yr** (3-day trial), or **$119.99 / 3 yrs**; AI tools require separate **AI credits** ([pricing](https://www.photomyne.com/pricing)) | Smartphone camera only (no USB/SANE/eSCL scanners) | Basic negative/slide phone-screen backlight mode; **no** IR or IT8 | Multi-photo camera crop, front/back linking, cloud backup, basic tagging/share | Aggressive **paywall trap** & constant upsells; phone **glare/reflections** on glossy prints; multi-photo shots drop to ~2–4 MP compressed JPEGs (vs 8–9 MP single); weak cursive back-OCR |
| **Negative Lab Pro** ([negativelabpro.com](https://www.negativelabpro.com/)) | Film negative conversion (LrC plugin + Desktop app) | Win/macOS (Plugin); Apple Silicon macOS 15+ (Desktop, Win/Linux/Intel coming) | Proprietary. **Plugin:** $99 (requires Lightroom 6/Classic). **Desktop:** **$287** perpetual V1, **$587** Founder, or **$12/mo ($144/yr)** sub; up to $99 plugin credit ([forum announcement](https://forums.negativelabpro.com/desktop)) | **None** (file-based: camera RAWs, VueScan/SilverFast DNGs, TIFFs) | Best-in-class C-41/B&W inversion; Desktop promises future dust removal & tethering | Roll metadata/library inside NLP Desktop; **no** flatbed print multi-crop, back-of-photo OCR, face clustering, or Google/Apple Photos sync | Plugin locks users into **Adobe Lightroom subscription**; Desktop currently Apple-Silicon-only & $287–$587; still requires separate capture software (VueScan/SilverFast/camera) |
| **Darktable Negadoctor** ([darktable.org](https://docs.darktable.org/usermanual/5.6/en/module-reference/processing-modules/negadoctor/)) | Film negative inversion module inside RAW developer | Win, macOS, Linux | **GPL-3.0-or-later** ([negadoctor.c](https://raw.githubusercontent.com/darktable-org/darktable/master/src/iop/negadoctor.c)) | **None** (gPhoto2 camera tethering only; no flatbed/film scanner drivers) | Kodak Cineon / darkroom-inspired sensitometry, D-min orange-mask picker, paper black/grade | Lighttable DAM, tags, XMP sidecars; **no** scanner capture, multi-photo print split, IR clean, or cloud photo export | Steep learning curve & strict pixelpipe module ordering; manual per-roll/frame tuning; no hardware scanner acquisition |
| **NegPy** ([marcinz606/NegPy](https://github.com/marcinz606/NegPy)) | Open-source film lab & scanner suite | Win, macOS, Linux | **GPL-3.0-only** ([Cargo.toml](https://raw.githubusercontent.com/marcinz606/NegPy/main/negpy_core/Cargo.toml)) | **Direct USB**: Plustek OpticFilm (7600i–8300i), Nikon Coolscan, Reflecta, Pacific Image, **SANE**, camera tether | H&D density-space print model, Kodak/Fuji/Ilford/Foma paper profiles, **IR dust removal**, ICC, trichrome | Roll library, half-frame split, SQLite/`.negpy` sidecars, EXIF/XMP gear metadata | **GPL-3.0** copyleft; film-only (no reflective flatbed print multi-crop, back-of-photo OCR, face clustering, or Apple/Google Photos export); PyQt6 UI under rapid churn & unsigned macOS builds |
| **MacScannerX** ([HassanNiazi/MacScannerX](https://github.com/HassanNiazi/MacScannerX)) | Native macOS document/photo scanner | macOS 14+ | **Apache-2.0** (4 GitHub stars as of check) ([README](https://raw.githubusercontent.com/HassanNiazi/MacScannerX/main/README.md)) | USB, AirScan/eSCL, Apple `ImageCaptureCore` (fixes stubborn HP DeskJet macOS issues) | **None** (basic scan + single crop rectangle) | Basic macOS UI; **no** multi-crop, film, IR, OCR, faces, GPS, or Photos sync | Very early project (4 stars), unsigned/un-notarized `.dmg` Gatekeeper warning, macOS-only, no photo-archive or film features |
| **Skanpage** ([KDE/skanpage](https://invent.kde.org/utilities/skanpage)) | KDE multi-page document scanner | Linux (KDE Frameworks 6.9 / Qt 6.5) | **GPL-2.0-only OR GPL-3.0-only** ([README](https://invent.kde.org/utilities/skanpage/-/raw/master/README.md)) | SANE (via `KSaneCore`) | **None** | Multi-page PDF reorder/rotate, Tesseract OCR | Linux/KDE-only, SANE quirks (missing paper sizes), UI resize/processing lag reports, zero photo/film features |
| **gscan2pdf / scantpaper** ([gscan2pdf.sf.net](https://gscan2pdf.sourceforge.net/), [scantpaper](https://github.com/carygravel/scantpaper)) | Linux document-to-PDF/DjVu scanner | Linux / Unix (GTK3 Perl / GTK4 Python rewrite) | **GPL-3.0-only** ([scantpaper README](https://raw.githubusercontent.com/carygravel/scantpaper/master/README.md)) | SANE | **None** | `unpaper` deskew/clean, Tesseract/OCRopus PDF/DjVu, filename metadata templates | Dated complex UI, fragile external Perl/CLI dependency chain (`gscan2pdf`), zero film/photo-archive features |

### 1.2 Detailed User Pain-Point Synthesis

* **VueScan:** Users repeatedly cite the overwhelming Windows-95-era tab/option maze (`Input`, `Crop`, `Filter`, `Color`, `Output`, `Prefs`), hidden dependencies between `Lock Exposure`, `Lock Film Base Color`, and `Lock Image Color` (e.g., previews shifting unpredictably between frames or `Multi Crop` conflicting with `Lock Image Color`), imprecise strip multi-crop that clips edges or grabs white light-box margins (corrupting auto-exposure), and occasional batch bugs that scan the same frame twice ([r/AnalogCommunity](https://www.reddit.com/r/AnalogCommunity/), [hamrick.com raw guide](https://www.hamrick.com/vuescan/html/vuesc15.htm)). On pricing, long-time buyers complain about the shift toward promoting recurring subscriptions ($79.95/yr Pro) and limiting one-time purchases ($199.95 list) to 1 year of updates ([hamrick.com/reg.html](https://www.hamrick.com/reg.html)).
* **SilverFast 9:** Two dominant complaints dominate `r/AnalogCommunity` and Photrio: (1) **Per-scanner serial lock-in**—buying a second scanner requires buying SilverFast all over again, and buying a used scanner often bricks bundled software with "already registered" errors requiring slow manual support intervention; (2) **macOS instability**—repeated `EXC_BAD_ACCESS` crashes on macOS upgrades (Catalina through Sequoia), Apple Silicon batch freezes, and Retina fullscreen crashes.
* **Epson FastFoto FF-680W & Epson Scan 2:** FastFoto excels at raw physical print throughput (~1 sec/photo at 300 DPI, 600 DPI optical, duplex front+back capture), but locks users into **$530–$630** hardware ([B&H](https://www.bhphotovideo.com/), [Epson](https://www.epson.com/)). Users complain that macOS updates routinely break Epson Scan 2 / FastFoto connectivity ("scanner busy/offline"), the macOS Epson Scan 2 UI strips controls compared to Windows, curled/brittle photos jam without carrier sheets, early firmware suffered dark-shadow checkerboard noise, and the software provides no handwriting OCR, face tagging, or native Apple Photos `PHAsset` library sync.
* **Photomyne:** App Store, Trustpilot, and Reddit reviews highlight an aggressive **paywall trap** (allowing scanning in-app, then demanding $59.99/yr or $119.99/3-yr to export/sync full archives, plus extra paid "AI credits" for colorize/sharpen) ([photomyne.com/pricing](https://www.photomyne.com/pricing)). Physically, phone capture suffers from overhead glare/reflections, perspective warp, lossy JPEG compression, and low resolution (~2–4 MP per photo in multi-photo mode).
* **Negative Lab Pro / Darktable Negadoctor / NegPy:** NLP's LrC plugin ($99) locks users into an Adobe Creative Cloud subscription, while NLP Desktop ($287 perpetual / $12/mo) is currently Apple-Silicon-only and still lacks scanner acquisition ([forums.negativelabpro.com/desktop](https://forums.negativelabpro.com/desktop)). Darktable Negadoctor is mathematically rigorous but requires mastering Darktable's complex pixelpipe order (`white balance` → `negadoctor`) and has zero scanner support ([darktable 5.6 manual](https://docs.darktable.org/usermanual/5.6/en/module-reference/processing-modules/negadoctor/)). NegPy (`GPL-3.0`) is the strongest open-source film challenger—uniquely bundling Rust `negpy_core`, WebGPU, direct Plustek/Coolscan USB drivers, SANE, and IR dust clean—but remains strictly a film-roll tool with zero print multi-crop, back-of-photo OCR, face clustering, or consumer photo-cloud export.

---

## 2. Open-Source Building Blocks & Architecture Trade-offs

### 2.1 Candidate Stack Comparison

| Architecture | Binary Size (Est.) | macOS `PhotoKit` & `Vision.framework` | Windows `WIA` / `TWAIN` | Linux `SANE` | License Compatibility | Contributor Appeal & Velocity |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **1. Rust Core CLI + Lib (`Apache-2.0`/`MIT`) + SwiftUI (macOS) + Tauri v2 (Win/Linux)** *(Recommended)* | ~10–25 MB (core + SwiftUI); ~15–30 MB (Tauri v2, excl. ONNX models) | **First-class native:** direct Swift calls to `ImageCaptureCore`, `PHAssetCreationRequest`, `VNRecognizeTextRequest`, `VNDetectFaceRectanglesRequest` via UniFFI | **Direct:** `windows` crate COM bindings for WIA 2.0; C FFI `dlopen` for `twaindsm.dll` | **Direct:** `libusb`/`rusb` + `sane-sys` (`libsane` dlopen) + pure-Rust eSCL/mDNS (`reqwest`/`mdns-sd`) | **Clean MIT/Apache-2.0 core** (see 2.2 on `ArgyllCMS` & `Exiv2` isolation) | **Very high:** Rust CLI attracts systems/imaging hackers; SwiftUI attracts Mac devs; TypeScript/React in Tauri attracts UI contributors |
| **2. Rust Core + Cross-Platform UI (`Tauri v2` everywhere, or `Slint` / `egui`)** | ~10–25 MB (`Slint`/`egui` ~10–15 MB; `Tauri` ~15–30 MB) | Needs thin Swift/Obj-C FFI shim (`objc2` or Swift `cdylib`) for `PhotoKit` & `Vision.framework` | Direct via Rust core | Direct via Rust core | `Tauri v2`: MIT/Apache-2.0 ([README](https://raw.githubusercontent.com/tauri-apps/tauri/dev/README.md)); `egui`: MIT/Apache-2.0; `Slint`: **GPLv3 or Royalty-free Desktop** ([LICENSE.md](https://raw.githubusercontent.com/slint-ui/slint/master/LICENSE.md)) | `Tauri` high; `egui` immediate-mode looks utilitarian for complex loupe/filmstrip UX; `Slint` smaller community |
| **3. C# / .NET extending `NAPS2.Sdk`** | ~60–110 MB self-contained .NET runtime | Supported via `NAPS2.Images.Mac` / `.NET macOS` (`ImageCaptureCore` already wrapped), but `PhotoKit`/`Vision` need MAUI/Xamarin bindings | **Mature out-of-box** (WIA + TWAIN battle-tested) | Mature SANE + `NAPS2.Escl` | **Locked to `GPL-2.0-or-later`** ([NAPS2 LICENSE](https://raw.githubusercontent.com/cyanfish/naps2/master/LICENSE)); `NAPS2.Escl` is LGPL-2.1+ | Moderate; C#/.NET less common among Mac photo/AI/imaging contributors; weak SIMD/GPU raw imaging ecosystem vs Rust/C++ |
| **4. C++ / Qt (like `Skanpage` / `RawTherapee`)** | ~40–90 MB (Qt libs) | Awkward Objective-C++ (`*.mm`) bridges for `PhotoKit`/`Vision`; non-native macOS feel | Direct Win32/COM | Direct `libsane` / `KSaneCore` | Qt open-source is **LGPLv3/GPLv3**; heavy MOC/CMake build | Lower contributor velocity; high memory-safety & cross-compile friction |

### 2.2 License Audit of Essential Open-Source Building Blocks

| Component | Purpose | Verified License | Integration Strategy & Pitfalls |
| :--- | :--- | :--- | :--- |
| **LittleCMS (`lcms2`)** | ICC profile transforms, soft-proofing, 16-bit/float color conversion | **MIT** ([Little-CMS LICENSE](https://raw.githubusercontent.com/mm2/Little-CMS/master/LICENSE)) | Link directly in Rust via `lcms2` crate. Zero copyleft risk. |
| **ONNX Runtime (`ort` crate)** | Local ML inference (auto-crop segmentation, dust/scratch inpainting, HTR/OCR, face embeddings) | **MIT** ([ort LICENSE-MIT](https://raw.githubusercontent.com/pykeio/ort/main/LICENSE-MIT)) | Link directly; bundle CoreML (macOS), DirectML (Win), OpenVINO/CPU (Linux) execution providers. |
| **OpenCV / `libvips` / `LibRaw`** | Fast 16-bit image ops, tiled TIFF/DNG decode, connected components | OpenCV: **Apache-2.0**; `libvips`: **LGPL-2.1-or-later** ([LICENSE](https://raw.githubusercontent.com/libvips/libvips/master/LICENSE)); `LibRaw`: **LGPL-2.1 / CDDL-1.0** ([COPYRIGHT](https://raw.githubusercontent.com/LibRaw/LibRaw/master/COPYRIGHT)) | Safe to link dynamically (LGPL) or statically (Apache-2.0). Pure-Rust `image`, `tiff`, `zune-jpeg`, `rawler` can replace much of OpenCV for smaller binaries. |
| **`sane-airscan` / `NAPS2.Escl`** | Reference eSCL/AirScan protocol client/server | `sane-airscan`: **GPL-2.0+ WITH SANE-exception** ([LICENSE](https://raw.githubusercontent.com/alexpevzner/sane-airscan/master/LICENSE)); `NAPS2.Escl`: **LGPL-2.1+** ([LICENSE](https://raw.githubusercontent.com/cyanfish/naps2/master/NAPS2.Escl.Server/LICENSE)) | Implement eSCL client natively in Rust against the [Mopria eSCL Technical Specification](https://mopria.org/MopriaeSCLSpecDownload.php) to keep core MIT/Apache-2.0; use `NAPS2.Escl.Server` (or a Rust mock) in test harnesses. |
| **ArgyllCMS (`scanin`, `colprof`)** | Gold-standard IT8.7/1 & IT8.7/2 ICC profile generation | **AGPL-3.0** ([argyllcms.com](https://www.argyllcms.com/)) | **DO NOT link `icclib`/Argyll into core** (`AGPL-3.0` is viral over network/API). Either invoke external `scanin`/`colprof` CLI binaries as optional user-installed tools or implement clean-room Rust/LittleCMS matrix+LUT profiling. |
| **`Exiv2` vs `ExifTool`** | Reading/writing EXIF, IPTC, XMP, MWG regions | `Exiv2`: **GPL-2.0-or-later** ([COPYING](https://raw.githubusercontent.com/Exiv2/exiv2/main/COPYING)); `ExifTool`: **Artistic/GPL-1.0+** (Perl) | Keep core MIT/Apache-2.0 by writing XMP/EXIF in pure Rust (`kamadak-exif` / `quick-xml` for MWG XMP) and invoking `exiftool` as an optional CLI / CI verification oracle. |
| **`NegPy` USB drivers (`negpy_core`)** | Direct Plustek/Coolscan USB control | **GPL-3.0-only** ([Cargo.toml](https://raw.githubusercontent.com/marcinz606/NegPy/main/negpy_core/Cargo.toml)) | **Cannot copy code** into an Apache-2.0/MIT project; study public USB protocol docs/SANE backends (`genesys`, `coolscan3`, `pie`) or run SANE over process boundary. |

### 2.3 CLI-First Core Design Pattern

Keeping **100% of scanning, cropping, ICC profiling, inversion, IR cleaning, OCR, face embedding, and metadata injection in a headless Rust CLI/library** (`scanctl` / `libscan`) guarantees:
1. Every `$climb` benchmark runs deterministically in CI against raw input images, virtual scanners, and recorded hardware fixtures without UI automation flakiness.
2. Users can script batch shoebox/roll pipelines headlessly (`scanctl batch --preset c41-portra --export apple-photos`).
3. macOS SwiftUI and cross-platform Tauri UIs stay thin reactive shells over the exact same JSON/IPC job pipeline.

---

## 3. Quantifiable `$climb` Criteria & Automated Evaluation Harness

To avoid Goodhart's Law ("gaming the benchmark"), every pillar pairs a **primary task accuracy metric** with an **anti-gaming / preservation guardrail** and locks a **held-out test split** that optimization loops never read during parameter tuning.

### Pillar 1 — Scanner & Protocol Compatibility Score

**Goal:** Prove broad driver, protocol, and error-recovery parity with VueScan without owning 7,000 physical scanners.

1. **Three-Tier Automated Virtual Harness (runs in CI on every commit):**
   * **Tier A — SANE Virtual Torture Suite (`sane-test`):** Drive `sane-backends` [`sane-test(5)`](https://manpages.debian.org/unstable/libsane-common/sane-test.5.en.html) across its full matrix: 1-bit/8-bit/16-bit depth, grayscale/color, three-pass mode, hand-scanner mode (`0` height), test picture modes (`Solid black/white`, `Color pattern`, `Grid`), ADF paper-jam / out-of-paper status codes, and mid-scan `SANE_STATUS_CANCELLED`.
   * **Tier B — Virtual eSCL / AirScan Mock Server:** Use an embedded mock eSCL server (modeled on [`NAPS2.Escl.Server`](https://github.com/cyanfish/naps2/tree/master/NAPS2.Escl.Server) `FakeEsclScanJob.cs` + mDNS `_uscan._tcp` advertisement, extended to serve 16-bit TIFF/PNG/JPEG, duplex ADF streams, HTTP 503 busy retries, and TLS self-signed certs per [Mopria eSCL Spec](https://mopria.org/MopriaeSCLSpecDownload.php)).
   * **Tier C — Deterministic USB / `saned` Protocol Replay Fixtures:** Record real Wireshark/USBPcap & `saned` wire traces from representative legacy photo/film scanners (e.g., Epson Perfection V600/V850, Plustek OpticFilm 8200i with IR pass, CanoScan LiDE, Nikon Coolscan) and replay them through a mock `libusb` / TCP shim to verify byte-exact frame assembly, calibration strip parsing, and 64-bit RGB+IR interleaving without physical hardware attached.
2. **Weighted Real-Hardware Compatibility Matrix:**
   * Score = $\sum_i w_i \cdot \text{Pass}_i$, where $w_i$ weights active enthusiast/archive scanner tiers (e.g., 30% eSCL/AirScan MFPs, 25% Epson V600/V850 & FastFoto FF-680W, 20% Plustek OpticFilm 8100/8200i/135i & Reflecta, 15% Nikon Coolscan IV/V/5000/9000, 10% Canon LiDE/9000F & Fujitsu ScanSnap) using pass/fail checks across: *Discovery → Capabilities Enumeration → Preview → 16-bit RGB Scan → 16-bit IR Scan (if supported) → ADF Duplex (if supported) → Cancel/Recovery*.
   * **Target `$climb` Gate:** 100% pass on Tiers A/B/C virtual conformance + ≥90% weighted score on Top-20 archive hardware matrix.

### Pillar 2 — Image & Color Fidelity Score

**Goal:** Measure colorimetric accuracy, film negative inversion fidelity, and optical sharpness preservation using international imaging standards.

1. **Print & Slide Color Accuracy ($\Delta E_{00}$):**
   * **Targets:** Reflective **IT8.7/2** (ISO 12641-2, e.g., Wolf Faust `targets.coloraid.de` reflective targets), transmissive **IT8.7/1** (ISO 12641-1, Kodak/Fuji/Wolf Faust slide targets), and **X-Rite/Calibrite ColorChecker Classic (24-patch)** / **Digital SG (140-patch)** scanned raw (16-bit linear) on reference hardware.
   * **Metric:** **CIEDE2000 ($\Delta E_{00}$)** per [CIE 142-2001 / ISO/CIE 11664-6](https://cie.co.at/) against the target's spectrophotometer CGATS reference file, reporting **mean $\Delta E_{00}$**, **95th-percentile $\Delta E_{00}$**, and **neutral-axis chroma error ($\Delta C^*_{ab}$)** on gray ramps.
   * **Baseline Comparison:** Run identical raw scans through VueScan Pro (IT8 calibrated), SilverFast Ai Studio (Auto IT8), and Epson Scan 2. **Target:** Mean $\Delta E_{00} \le 1.5$ and P95 $\Delta E_{00} \le 3.0$ (beating or matching SilverFast Ai Studio).
2. **Film Negative Inversion Accuracy (Paired Ground-Truth Benchmark):**
   * *Note:* No large public paired 35mm-film-vs-digital-reference ColorChecker benchmark was found in primary literature; build and version-control a **paired ground-truth corpus**:
   * **Capture Protocol:** Photograph a **ColorChecker Classic** + diverse natural scenes (skin tones, tungsten indoor, harsh sunset, foliage, deep shadow, specular highlight) **simultaneously** on a calibrated digital reference camera (DNG, ColorChecker-profiled) and 4 flagship 35mm stocks (**Kodak Gold 200**, **Kodak Portra 400**, **Kodak Ultramax 400**, **Ilford HP5 Plus**), bracketing $-2 / 0 / +2\text{ EV}$. Scan negatives as unclipped 16-bit linear RGB/DNG.
   * **Quantitative Metrics:** (a) **CIEDE2000** on ColorChecker patches (mean & P95); (b) **Tonal Linearity ($R^2$ and RMSE)** on the 6-step gray ramp in $L^*$ space; (c) **Highlight/Shadow Clipping Rate** (% pixels pegged at 0 or 65535 vs reference dynamic range); (d) **Roll Consistency** ($\sigma(\Delta E_{00})$ across $-2/0/+2\text{ EV}$ frames without manual per-frame tweaks).
   * **Qualitative Check:** Blind randomized A/B/C/D council scoring (3 human/VLM raters, outputs stripped of EXIF) against VueScan Pro, SilverFast NegaFix, and Negative Lab Pro.
3. **Resolution & Sharpness Preservation (ISO 16067 & MTF50):**
   * **Standards:** **ISO 16067-1** (reflective scanners) and **ISO 16067-2** (film scanners) slanted-edge Spatial Frequency Response (e-SFR), computed automatically via open-source [**MTF Mapper**](https://sourceforge.net/projects/mtfmapper/) or Peter Burns's [`sfrmat4` / `sfrmat5`](http://burnsdigitalimaging.com/software/spatial-frequency-response-sfr-sfrmat/).
   * **Metric & Anti-Gaming Guardrail:** **MTF50** (cycles/mm or lp/mm) and **overshoot/undershoot ringing %** at the edge transition. This prevents "gaming" sharpness via aggressive USM sharpening halos—penalizing any pipeline whose edge overshoot exceeds raw sensor optical capture by >5%.

### Pillar 3 — Multi-Photo Auto-Crop & Deskew Score

**Goal:** Beat VueScan's notoriously brittle Multi-Crop and Photomyne's low-res phone cropping on messy flatbed platters.

* **Benchmark Dataset:** Curate an open, versioned dataset of **150+ full-platter flatbed scans (600 DPI 16-bit PNG/TIFF)** across 6 adversarial buckets (with held-out test split):
  1. 2–8 standard glossy/matte prints with generous margins;
  2. **White-on-white** borderless or white-bordered prints against a white scanner lid;
  3. **Polaroids / Instax** (asymmetric thick white bottom chin);
  4. **Tilted & touching/slightly overlapping** prints;
  5. **Deckled / scalloped / torn vintage 1940s–1970s borders**;
  6. Dark night/silhouette prints reaching the edge (where naive thresholding eats shadows).
* **Ground Truth:** Oriented bounding boxes / 4-corner polygons annotated per photo (`COCO-OBB` / GeoJSON).
* **Metrics (compared directly against VueScan Multi-Crop & Epson Scan 2 / FastFoto):**
  * **Count Accuracy:** Exact-count match rate (zero missed prints, zero merged prints, zero phantom background crops). Target: **≥99.0%**.
  * **Oriented mIoU:** Mean Intersection-over-Union of predicted rotated rectangles vs ground-truth polygons. Target: **≥0.985**.
  * **Rotation Error:** Mean absolute angular error ($^\circ$). Target: **$\le 0.25^\circ$**.
  * **Edge-Clipping Error:** Maximum inward boundary intrusion in **millimeters** (computed from scan DPI), heavily weighted because clipping a person's forehead or Polaroid frame is catastrophic. Target: **P95 $\le 0.4\text{ mm}$**.

### Pillar 4 — Dust / Scratch Removal & Restoration Score

**Goal:** Match or beat SilverFast iSRD and VueScan IR Clean while strictly preventing AI hallucination or film-grain destruction.

* **Dataset Construction (noting public data gap):** Per Microsoft's [`Bringing-Old-Photos-Back-to-Life`](https://github.com/microsoft/Bringing-Old-Photos-Back-to-Life) (Wan et al., CVPR 2020), the authors did **not** release their labeled real scratch training dataset (only a small `test_images/` sample). Therefore, build a two-part benchmark:
  1. **Real Paired Hardware Set:** Clean a reference set of 30 slides/negatives/prints, scan them pristine (RGB + IR 64-bit), then introduce controlled real dust/fibers and scan again at identical alignment (or align via sub-pixel homography).
  2. **Synthetic Physical Defect Set:** Overlay physically modeled dust specks, hairs, and emulsion scratches onto clean high-res film/print scans (with both paired RGB+IR masks and RGB-only variants).
* **Metrics & Anti-Hallucination Guardrails:**
  * **Defect Detection F1:** Pixel/region F1 of detected dust/scratch mask against ground-truth defect mask (reported separately for **64-bit RGB+IR** and **RGB-only**).
  * **Unblemished-Region Preservation (Anti-Gaming Gate):** **PSNR**, **SSIM**, and **LPIPS** (perceptual distance) computed *exclusively on pixels outside a 3-px dilation of the defect mask*. Any algorithm that blurs film grain, smears faces, or hallucinates textures globally is immediately disqualified regardless of defect F1.
  * **Defect Inpainting Quality:** LPIPS and $\Delta E_{00}$ inside the repaired defect mask against the clean paired scan.
  * **Blind Council Check:** 3-rater blind preference score vs VueScan IR Clean (Light/Med/Heavy) and SilverFast iSRD.

### Pillar 5 — AI Enrichment, OCR & Metadata Interop Score

**Goal:** Automate everything legacy scanners force humans to type by hand, and prove metadata survives real-world photo libraries intact.

1. **Back-of-Photo Handwriting & Front Date-Stamp OCR:**
   * **Benchmarks:** Pre-screen HTR engine on [**IAM Handwriting Database**](https://fki.tic.heia-fr.ch/databases/iam-handwriting-database) line split, then evaluate on a curated **100-image real print-back corpus** (cursive pencil/ballpoint dates, addresses, family names, lab stamps) + **50 front orange/red 7-segment quartz date-stamps** (`'94 7 18`, `1988.12.25`).
   * **Metrics:** **CER** (Character Error Rate) & **WER** (Word Error Rate), plus **Structured Extraction Exact-Match F1** for parsed ISO date (`DateTimeOriginal` precision: exact day / month-year / year) and geocoded location (`GPSLatitude`/`GPSLongitude` within 10 km / city match).
2. **Cross-Age Face Clustering:**
   * **Benchmarks:** Public cross-age benchmark (e.g., **AgeDB** / **FG-NET** subsets) plus a consented family-archive longitudinal set spanning childhood-to-adulthood scans.
   * **Metrics:** **B-cubed ($B^3$) F1** (precision & recall at item level), **Adjusted Rand Index (ARI)**, and **False-Merge Rate** (merging two distinct relatives is penalized 3× higher than splitting one person into two clusters, because user merges are 1-click while un-merging is tedious).
3. **100% Automated Round-Trip Metadata Survival Suite:**
   * **Standards Target:** [**Metadata Working Group (MWG) 2.0**](https://exiftool.org/TagNames/MWG.html) synchronization across `EXIF`, `IPTC IIM`, and `XMP` (including `OffsetTimeOriginal` to prevent timezone shifts and `mwg-rs:Regions` for face boxes).
   * **Automated Verification Pipeline (`ExifTool` Oracle):**
     * **Local / Lightroom Classic / Immich:** Export scan + `.xmp` sidecar → verify via `exiftool -json -G1 -struct` that `DateTimeOriginal`, `OffsetTimeOriginal`, `ImageDescription`/`dc:description`, `GPSLatitude`/`GPSLongitude`, `Keywords`/`lr:HierarchicalSubject`, and `mwg-rs:Regions` survive 100% ([Immich XMP docs](https://docs.immich.app/features/xmp-sidecars/)).
     * **Apple Photos (macOS):** Import via `PhotoKit` (`PHAssetCreationRequest`) → inspect via [`osxphotos`](https://github.com/RhetTbull/osxphotos) (`MIT`) / `PHAsset` query and export-original check that capture date, timezone, title/caption, GPS, and keywords survived without date-shift or truncation.
     * **Google Photos (Critical API Constraint):** Note that effective **March 31 / April 1, 2025**, Google removed broad Library API read/library scopes (`photoslibrary`, `photoslibrary.readonly`, `photoslibrary.sharing`), leaving only `photoslibrary.appendonly`, `photoslibrary.readonly.appcreateddata`, and `photoslibrary.edit.appcreateddata` plus the user-driven **Picker API** ([Google Photos Authorization Scopes](https://developers.google.com/photos/overview/authorization)). Therefore, our Google Photos exporter uses `appendonly` for direct upload (with baked-in MWG EXIF/IPTC/XMP, since Google ignores `.xmp` sidecars and strips edits on web download unless Takeout JSON is merged) and validates upload success + `appcreateddata` metadata round-trip via API.

### Pillar 6 — End-to-End Human Efficiency & Blind Council Quality Score

**Goal:** Prove end-to-end superiority in real human time, click count, and visual quality—not just isolated micro-benchmarks.

* **Standardized Benchmark — "The Shoebox Test":**
  * **Workload:** **24 physical prints** (mixed 4×6, 5×7, Polaroids, tilted batches, 12 with handwritten backs + 4 with front quartz date-stamps) **+ 1 full roll of 36 frames of 35mm C-41 color negative film** (6 strips × 6 frames, mixed indoor/outdoor/underexposed, with real dust).
  * **Baseline Competitor Workflows:**
    1. *VueScan Pro* (Multi-Crop + IR Clean + Lock Exposure/Film Base) + manual Finder/ExifTool/Apple Photos import;
    2. *Epson Scan 2 / FastFoto* (for prints) + *VueScan RAW DNG → Negative Lab Pro* (for film) + manual date/geo/face entry.
  * **Measured Metrics:**
    1. **Total Wall-Clock Minutes** (first scan trigger → all 60 photos cropped, dusted, inverted, dated, geotagged, face-clustered, and live in Apple Photos + Google Photos/Immich).
    2. **User Interactions per Photo** (total clicks + keystrokes + modal/window switches ÷ 60, instrumented via CLI/UI telemetry & accessibility logger). Target: **≥5× reduction** in interactions/photo vs VueScan + manual tooling.
    3. **Blind Multi-Model + Human Preference Win-Rate:** Export final 60 images at matched display profiles, randomize order and strip metadata, and run pairwise preference judging across a multi-model VLM council + human photographer raters on color naturalness, highlight/shadow retention, dust cleanliness, and crop framing. Target: **≥75% win-rate** vs VueScan Pro alone and **≥55% parity/win-rate** vs VueScan+NLP on film.

---

## 4. Anti-Gaming & Verification Guardrails Summary

1. **Sealed Holdout Sets:** All optimization (`$climb` tuning) runs only on `dev` splits; promotion gates evaluate on a sealed `eval` split (separate film rolls, unseen print backs, unseen flatbed platters).
2. **Paired Preservation Guardrails:** Sharpness (MTF50) is gated by edge-ringing overshoot; dust removal is gated by unblemished-region PSNR/SSIM/LPIPS; auto-crop is gated by P95 inward clipping (mm).
3. **Zero Silent Failures in Metadata:** Every round-trip test runs `exiftool -validate -warning -error` and asserts exact round-trip equality on timestamps (including timezone offset), GPS coordinates (within $10^{-5}$ deg), and UTF-8 captions.
4. **Hardware-Truth Priority:** Virtual SANE/eSCL/USB replay catches regressions on every commit, while periodic physical scanner runs on Epson/Plustek/FastFoto hardware validate optical/IR/driver truth.

---

## Primary Sources & Verified References

* VueScan Pricing & Editions: https://www.hamrick.com/reg.html | https://www.hamrick.com/support/frequently-asked-questions/vuescan-options-by-edition.html | https://www.hamrick.com/vuescan/html/vuesc15.htm | https://www.hamrick.com/
* SilverFast 9 Official Site & Products: https://www.silverfast.com/en/ | https://www.silverfast.com/silverfast-archive-suite/ | https://www.silverfast.com/products-overview-products-company-lasersoft-imaging/silverfast-scanner-software/silverfast-ai-studio/ | https://www.silverfast.com/product/SilverFast+9/892/en.html
* NAPS2 & `NAPS2.Sdk` / `NAPS2.Escl.Server`: https://github.com/cyanfish/naps2 | https://raw.githubusercontent.com/cyanfish/naps2/master/LICENSE | https://raw.githubusercontent.com/cyanfish/naps2/master/NAPS2.Sdk/README.md | https://raw.githubusercontent.com/cyanfish/naps2/master/NAPS2.Escl.Server/FakeEsclScanJob.cs
* Negative Lab Pro & Desktop Announcement: https://www.negativelabpro.com/ | https://www.negativelabpro.com/download/ | https://forums.negativelabpro.com/desktop
* Darktable Negadoctor: https://docs.darktable.org/usermanual/5.6/en/module-reference/processing-modules/negadoctor/ | https://github.com/darktable-org/darktable/blob/master/src/iop/negadoctor.c
* NegPy: https://github.com/marcinz606/NegPy | https://raw.githubusercontent.com/marcinz606/NegPy/main/negpy_core/Cargo.toml
* MacScannerX: https://github.com/HassanNiazi/MacScannerX
* Skanpage: https://invent.kde.org/utilities/skanpage | https://invent.kde.org/utilities/skanpage/-/raw/master/README.md
* gscan2pdf / scantpaper: https://gscan2pdf.sourceforge.net/ | https://github.com/carygravel/scantpaper
* Photomyne Pricing: https://www.photomyne.com/pricing
* Standards & Metrology: `sane-test(5)` (https://manpages.debian.org/unstable/libsane-common/sane-test.5.en.html), Mopria eSCL Spec (https://mopria.org/MopriaeSCLSpecDownload.php), `sane-airscan` (https://github.com/alexpevzner/sane-airscan), LittleCMS (https://github.com/mm2/Little-CMS), ArgyllCMS (https://www.argyllcms.com/), `ort` (https://github.com/pykeio/ort), `libvips` (https://github.com/libvips/libvips), `LibRaw` (https://github.com/LibRaw/LibRaw), `Exiv2` (https://github.com/Exiv2/exiv2), Slint (https://github.com/slint-ui/slint), Tauri (https://github.com/tauri-apps/tauri), `egui` (https://github.com/emilk/egui), MTF Mapper (https://sourceforge.net/projects/mtfmapper/), `sfrmat` (http://burnsdigitalimaging.com/software/spatial-frequency-response-sfr-sfrmat/), Wolf Faust IT8 (https://www.coloraid.de/), CIE / ISO 11664-6 (https://cie.co.at/), Bringing Old Photos Back to Life (https://github.com/microsoft/Bringing-Old-Photos-Back-to-Life).
* Metadata & Photo Libraries: ExifTool MWG Tags (https://exiftool.org/TagNames/MWG.html), Immich XMP Sidecars (https://docs.immich.app/features/xmp-sidecars/), Google Photos API Scopes (https://developers.google.com/photos/overview/authorization), `osxphotos` (https://github.com/RhetTbull/osxphotos).
