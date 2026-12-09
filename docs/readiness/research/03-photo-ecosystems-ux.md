# Photo-Library Integration, Metadata Standards, On-Device AI & Bulk Triage UX

> **Scope & Primary-Source Verification Note (December 2026):** Every API capability, OAuth scope, and metadata behavior below was checked directly against primary vendor documentation, source code, and formal specifications (Apple Developer PhotoKit/Vision JSON docs, Google Photos API & Cloud OAuth docs, Immich TypeScript/OpenAPI source, `osxphotos` Python source, ExifTool/MWG/IPTC/LOC EDTF specs, KDE digiKam C++ source, and Hugging Face/GitHub model cards). Items inferred or drawn from community/vendor search snippets where primary pages were JS-rendered or access-restricted (e.g., Adobe HelpX `403`, Synology KB, Mylio JS docs) are explicitly flagged.

---

## 1. Apple Photos Integration (macOS & iOS)

### 1.1 PhotoKit Capabilities (`PHPhotoLibrary`, `PHAssetCreationRequest`, `PHAssetChangeRequest`, `PHAssetCollectionChangeRequest`)

* **Importing Formats (`PHAssetCreationRequest`):**
  * Inside `PHPhotoLibrary.shared().performChanges(_:completionHandler:)`, `PHAssetCreationRequest.forAsset()` adds resources via `addResource(with:fileURL:options:)` or `addResource(with:data:options:)` ([PHAssetCreationRequest](https://developer.apple.com/documentation/photos/phassetcreationrequest), [addResource(with:fileURL:options:)](https://developer.apple.com/documentation/photos/phassetcreationrequest/addresource(with:fileurl:options:))).
  * `PHAssetResourceCreationOptions` supports `originalFilename`, `shouldMoveFile`, `uniformTypeIdentifier`, and `contentType` (`UTType`, introduced macOS/iOS 26.0) ([PHAssetResourceCreationOptions](https://developer.apple.com/documentation/photos/phassetresourcecreationoptions), [contentType](https://developer.apple.com/documentation/photos/phassetresourcecreationoptions/contenttype)). Using `fileURL` preserves embedded EXIF/IPTC/XMP container metadata on import for standard ImageIO/Photos formats: JPEG, HEIC, TIFF, PNG, and DNG/RAW.
  * Call `PHAssetCreationRequest.supportsAssetResourceTypes(_:)` to preflight resource combinations before executing a change block ([supportsAssetResourceTypes(_:)](https://developer.apple.com/documentation/photos/phassetcreationrequest/supportsassetresourcetypes(_:))).

* **Setting Asset Properties (`PHAssetChangeRequest` / `PHAssetCreationRequest`):**
  Because `PHAssetCreationRequest` inherits from `PHAssetChangeRequest`, an app can set metadata directly during creation or when modifying existing assets ([PHAssetChangeRequest](https://developer.apple.com/documentation/photos/phassetchangerequest)):
  * **Available since macOS 10.15 / iOS 8.0:**
    * `creationDate: Date?` ([creationDate](https://developer.apple.com/documentation/photos/phassetchangerequest/creationdate))
    * `location: CLLocation?` ([location](https://developer.apple.com/documentation/photos/phassetchangerequest/location))
    * `isFavorite: Bool` ([isFavorite](https://developer.apple.com/documentation/photos/phassetchangerequest/isfavorite))
    * `isHidden: Bool`
  * **Newly added in macOS 27 ("Golden Gate") / iOS 27 (2026):**
    * `caption: String?` (macOS/iOS 27.0) ([caption](https://developer.apple.com/documentation/photos/phassetchangerequest/caption))
    * `addKeyword(_:)` / `removeKeyword(_:)` (macOS/iOS 27.0) ([addKeyword(_:)](https://developer.apple.com/documentation/photos/phassetchangerequest/addkeyword(_:)))
    * `rating: PHAsset.Rating` (`unset`, `one`–`five`, macOS/iOS 27.0) ([PHAsset.Rating](https://developer.apple.com/documentation/photos/phasset/rating-swift.enum))
    * `timeZone: TimeZone?` (macOS/iOS 27.3) ([timeZone](https://developer.apple.com/documentation/photos/phassetchangerequest/timezone))
    * Readable via `PHAsset.extendedMetadata` (`PHAssetExtendedMetadata`: `caption`, `keywords`, `originalFilename`, `timeZone`, macOS/iOS 27.0) ([PHAssetExtendedMetadata](https://developer.apple.com/documentation/photos/phassetextendedmetadata)).
  * **Compatibility implication for a VueScan successor:** When targeting macOS 15/26 and earlier, `caption`, `keywords`, `rating`, and `timeZone` are **not** writable via public PhotoKit—they must be embedded in the file's EXIF/IPTC/XMP prior to import (or written post-import via `PhotoScript`/AppleScript for title/caption/keywords, as `osxphotos import` does in [`import_cli.py`](https://github.com/RhetTbull/osxphotos/blob/main/osxphotos/cli/import_cli.py)).

* **Albums (`PHAssetCollectionChangeRequest`):**
  * Create albums via `PHAssetCollectionChangeRequest.creationRequestForAssetCollection(withTitle:)`, and pass `placeholderForCreatedAsset` / `placeholderForCreatedAssetCollection` to `addAssets(_:)` or `insertAssets(_:at:)` within the same `performChanges` block ([PHAssetCollectionChangeRequest](https://developer.apple.com/documentation/photos/phassetcollectionchangerequest)).

* **Paired Assets (Original + Restored, Front + Back):**
  All public cases of `PHAssetResourceType` ([PHAssetResourceType](https://developer.apple.com/documentation/photos/phassetresourcetype)):
  * `.photo`, `.video`, `.audio`, `.alternatePhoto`, `.fullSizePhoto`, `.fullSizeVideo`, `.adjustmentData`, `.adjustmentBasePhoto`, `.pairedVideo`, `.fullSizePairedVideo`, `.adjustmentBaseVideo`, `.adjustmentBasePairedVideo`, `.photoProxy`.
  * **RAW + JPEG only for `.alternatePhoto`:** Apple's docs for `PHAssetCreationRequest.originalResourceChoice` (macOS 27.0) explicitly state: *"This property applies to RAW+JPEG assets only, where it selects whether the RAW or the compressed resource serves as the original. Setting it on assets that have only a single original resource is an error."* ([originalResourceChoice](https://developer.apple.com/documentation/photos/phassetcreationrequest/originalresourcechoice), [alternatePhoto](https://developer.apple.com/documentation/photos/phassetresourcetype/alternatephoto)).
  * **Original + Restored scan:** Can be modeled natively as a **non-destructive edit** using `.photo` (original scan) + `.fullSizePhoto` (restored image) + `.adjustmentData` (`PHAdjustmentData` describing the restoration pipeline, enabling "Revert to Original" in Photos.app) ([adjustmentData](https://developer.apple.com/documentation/photos/phassetresourcetype/adjustmentdata)). Alternatively, import both as separate `PHAsset`s so both are independently searchable/browsable.
  * **Front + Back of print:** PhotoKit has **no** "back of photo" `PHAssetResourceType` and **no** public stacking API. Front and back must be imported as **two separate `PHAsset`s** (linked via shared timestamp `+1s`, shared album/folder, and `XMP-xmpMM:DocumentID`/`DerivedFrom` or caption cross-reference), or the back scan stored locally in the archive bundle with its transcribed text injected into the front image's `caption`/`XMP:Description`.

---

### 1.2 Critical Check: Faces & People in Apple Photos

* **Can PhotoKit write face boxes or People names?**
  **No.** Public PhotoKit (`Photos` framework) exposes **no** `PHFace` or `PHPerson` classes and no API to read or write face bounding boxes or People & Pets album assignments ([Photos framework reference](https://developer.apple.com/documentation/photos)).
* **Does Apple Photos read `XMP-mwg-rs:RegionList`, `XMP:PersonInImage`, or `IPTC:Keywords` on import?**
  * **`XMP-mwg-rs:RegionList` & `XMP-iptcExt:PersonInImage`: Ignored for People & Pets.** Apple Photos does not import external face bounding boxes or person names into its internal People & Pets database; it runs its own on-device ML face detector/clusterer (`mediaanalysisd` / `photoanalysisd`) after import ([Find and name people and pets in Photos](https://support.apple.com/guide/photos/find-and-name-people-and-pets-phtad9d981ab/mac)).
  * Primary-source confirmation from **`osxphotos`**: [`exifwriter.py`](https://github.com/RhetTbull/osxphotos/blob/main/osxphotos/exifwriter.py#L380-L520) writes `XMP:PersonInImage` and `XMP-mwg-rs:RegionInfo` (`RegionList`) *out* of Photos on export, whereas [`import_cli.py`](https://github.com/RhetTbull/osxphotos/blob/main/osxphotos/cli/import_cli.py#L338-L341) explicitly documents a `{person}` template option (`--keyword "{person}"`) to copy `XMP:PersonInImage` into **Keywords** on import precisely because Photos will not ingest them as People.
  * **`IPTC:Keywords` & `XMP:Subject`: Read natively on import.** They populate Apple Photos Keywords and become searchable in Photos' search bar (alongside `IPTC:Caption-Abstract`/`XMP:Description` $\rightarrow$ Caption, and `XMP:Title`/`IPTC:ObjectName` $\rightarrow$ Title).
* **Practical consequence:** Always write `IPTC:Keywords` / `XMP:Subject` (or on macOS 27+, `addKeyword(_:)`) with person names (optionally prefixed or configurable) *in addition* to `XMP-mwg-rs:RegionList` and `XMP:PersonInImage` so users can immediately search `"Aunt Leyla"` in Apple Photos before Apple's own People scanner finishes clustering.

---

### 1.3 Critical Check: Dates & Locations in Apple Photos

* **EXIF/IPTC/XMP Tags Respected:**
  * **Date & Timezone:** `EXIF:DateTimeOriginal` + `EXIF:OffsetTimeOriginal` (and `EXIF:CreateDate` / `XMP-photoshop:DateCreated`). On macOS 27.3+, `PHAssetChangeRequest.timeZone` can also set/adjust timezone programmatically ([timeZone](https://developer.apple.com/documentation/photos/phassetchangerequest/timezone)).
  * **Location:** `EXIF:GPSLatitude`, `EXIF:GPSLatitudeRef`, `EXIF:GPSLongitude`, `EXIF:GPSLongitudeRef` (or `PHAssetChangeRequest.location`).
  * **Reverse-geocoding vs text location tags:** Apple Photos reverse-geocodes display place names (City, State, Country, POI) **from GPS coordinates**. Standalone IPTC text location tags (`IPTC:City`, `XMP-iptcExt:LocationShown`) are not reliably promoted to Apple Photos' map/location metadata without GPS coordinates (verified via `osxphotos` [`metadata_reader.py`](https://github.com/RhetTbull/osxphotos/blob/main/osxphotos/metadata_reader.py#L418-L445), which passes only `(lat, lon)` into Photos).
* **Pre-1970 and Pre-1900 Dates:**
  * Apple Photos stores asset creation dates in `Photos.sqlite` (`ZDATECREATED`) as floating-point seconds relative to the Core Data epoch (`2001-01-01 00:00:00 UTC`, offset `978307200` from Unix epoch) ([`osxphotos` `photosdb.py`](https://github.com/RhetTbull/osxphotos/blob/main/osxphotos/photosdb/photosdb.py#L2232)), and `Foundation.Date` represents arbitrary negative intervals prior to 1970.
  * **Critical Traps:**
    1. **Filesystem vs EXIF fallback:** HFS+ filesystem dates clamp at `1970-01-01`; if a file lacks `EXIF:DateTimeOriginal`, Photos falls back to filesystem creation/modification date (today's scan date). Always embed `EXIF:DateTimeOriginal` AND set `PHAssetCreationRequest.creationDate` explicitly.
    2. **Video 1904 epoch:** QuickTime `mvhd` (`QuickTime:CreateDate`) uses a `1904-01-01` unsigned epoch; for historical film transfers (e.g., 1900–1903), QuickTime `Keys:CreationDate` (`©day` / ISO string) must be used instead.
    3. **Pre-1903 / pre-1900 iCloud Photos sync quirk (community-reported, not documented in Apple API specs):** Apple Support Communities threads report that iCloud Photos / macOS-to-iOS sync has historically clamped or grouped pre-1903 dates around 1903; verify on target macOS/iOS release before promising exact 1880s timeline placement in iCloud Photos.

---

## 2. Google Photos Integration (2025–2026 Reality)

### 2.1 Post–March 31, 2025 API Landscape

Per Google's official updates page ([Updates to the Google Photos APIs](https://developers.google.com/photos/support/updates), last updated 2026-12-04) and ([Authorization scopes](https://developers.google.com/photos/overview/authorization)):

* **Permanently Removed Scopes (return `403 PERMISSION_DENIED` since March 31, 2025):**
  * `https://www.googleapis.com/auth/photoslibrary.readonly`
  * `https://www.googleapis.com/auth/photoslibrary.sharing`
  * `https://www.googleapis.com/auth/photoslibrary`
  * All shared-album endpoints (`albums.share`, `albums.unshare`, `sharedAlbums.get`, `join`, `leave`, `list`) are dead.
* **Surviving Library API Scopes (App-Created Data Only):**
  * `https://www.googleapis.com/auth/photoslibrary.appendonly` — **Still active.** Allows uploading bytes (`POST /v1/uploads`), creating media items (`mediaItems.batchCreate`), creating albums (`albums.create`), adding enrichments (`albums.addEnrichment`), and adding items to app-created albums (`albums.batchAddMediaItems`) ([Upload media](https://developers.google.com/photos/library/guides/upload-media), [Manage albums](https://developers.google.com/photos/library/guides/manage-albums)).
  * `https://www.googleapis.com/auth/photoslibrary.readonly.appcreateddata` — Read/list/search *only* media items and albums created by the same OAuth client ID.
  * `https://www.googleapis.com/auth/photoslibrary.edit.appcreateddata` — **Still active** (and added to `albums.addEnrichment`, `albums.batchAddMediaItems`, `albums.batchRemoveMediaItems`, plus `albums.patch` and `mediaItems.patch` for updating app-created album titles/covers and item descriptions) ([mediaItems.patch](https://developers.google.com/photos/library/reference/rest/v1/mediaItems/patch)).
  * **Critical constraint:** Resources created with one OAuth Client ID can **only** be accessed/modified by that same Client ID ([Configure your app](https://developers.google.com/photos/overview/configure-your-app)).
* **New Google Photos Picker API:**
  * Scope `https://www.googleapis.com/auth/photospicker.mediaitems.readonly` ([Picker API overview](https://developers.google.com/photos/picker/guides/get-started-picker)). Lets a user pick existing photos via Google's hosted UI (by creating a session, opening `pickerUri`, polling `mediaItemsSet`), useful only for pulling reference photos *from* Google Photos—not for uploading scans.

---

### 2.2 OAuth Verification, CASA Security Assessment & Quotas for an Open-Source Desktop App

| Requirement | Status for `photoslibrary.appendonly` / `edit.appcreateddata` | Primary Source |
| :--- | :--- | :--- |
| **Scope Classification** | **Sensitive** (NOT Restricted). Google Photos scopes are **not** listed on Google's Restricted Scopes page (which covers Gmail, Drive, Fit, etc.). | [Restricted Scopes](https://support.google.com/cloud/answer/13464325), [OAuth 2.0 Scopes](https://developers.google.com/identity/protocols/oauth2/scopes) |
| **CASA Annual Audit?** | **No** (for Photos scopes alone). CASA security assessments (App Defense Alliance Tier 2/3, ~$540–$800+ for lab-validated Tier 2 up to $3,000–$8,000+ for Tier 3) apply to **Restricted** scopes. *If you also add Google Drive backup (`drive`), CASA becomes mandatory annually.* | [Security Assessment FAQ](https://support.google.com/cloud/answer/13463817), [Annual Recertification](https://support.google.com/cloud/answer/13463816), [CASA Standard](https://www.appdefensealliance.org/standards/casa) |
| **OAuth App Verification** | **Required** (~10 business days) for a single shared OAuth Client ID serving >100 users. Requires: verified domain (Google Search Console), hosted Homepage + Privacy Policy disclosing Limited Use, English demo video showing consent + upload flow, and Google branding compliance. Unverified apps hit a **permanent lifetime 100-user cap** and an "Unverified app" warning; Testing-mode refresh tokens expire every 7 days. | [Verification Requirements](https://support.google.com/cloud/answer/13464321), [OAuth Verification FAQ](https://support.google.com/cloud/answer/13463817) |
| **Open-Source Escape Hatch** | Users using **Personal mode** (Google Cloud Personal mode) or their own self-registered GCP OAuth Client ID (<100 users / Personal mode) require **zero verification** and no warning screen. | [When verification is not needed](https://support.google.com/cloud/answer/13464323) |
| **Daily Quotas (Shared Project)** | **10,000 requests/project/day** for Library API (`75,000/day` for `baseUrl` byte fetches). `429` returned on breach. Increasing quota requires joining the **Google Photos Partner Program**. | [API limits and quotas](https://developers.google.com/photos/overview/api-limits-quotas) |
| **Upload Limits** | Max **200 MB** (recommended **< 50 MB** for performance), max **200 MP**, >256x256 px. Accepts JPG, PNG, GIF, WEBP, AVIF, HEIC, TIFF, BMP, some RAW. `mediaItems.batchCreate` max **50 items/call**, must be called serially per user. All API uploads are stored at **Original Quality** and count toward the user's Google storage. | [Upload media](https://developers.google.com/photos/library/guides/upload-media), [Google Photos Backup Help](https://support.google.com/photos/answer/6193313) |

> **Architectural Warning on Quotas:** Because the **10,000 requests/day** Library API quota is **per GCP project** (shared across all users of a distributed desktop binary), even with optimal batching (50 items per `batchCreate`), uploading 1,000 scans consumes `1,000` `/v1/uploads` + `20` `batchCreate` = **1,020 requests**—meaning **~10 users** uploading 1,000 scans on the same day exhausts a non-partner open-source app's global quota. **Recommendation:** Ship Google Photos export with a clean **"Bring Your Own OAuth Client ID" (Personal Mode)** option alongside (or instead of) a central Partner-Program client ID.

---

### 2.3 Google Photos Metadata Preservation vs. Stripping

* **`mediaItems.batchCreate` `description`:** Accepts up to **1,000 characters** (`NewMediaItem.description`), shown in the Google Photos Info pane. Policy explicitly states: *"Only include text written by users... Do not include any auto-generated strings such as filenames, tags, and other metadata."* ([batchCreate](https://developers.google.com/photos/library/reference/rest/v1/mediaItems/batchCreate)).
* **EXIF / XMP / IPTC on Upload:**
  * **Original Quality preservation:** API uploads are always Original Quality ([API limits and quotas](https://developers.google.com/photos/overview/api-limits-quotas)), retaining embedded EXIF/XMP/IPTC inside the stored original bytes.
  * **Timestamps & Timezone:** Google Photos reads `EXIF:DateTimeOriginal` + `OffsetTimeOriginal` (and `GPSDateStamp`/`GPSTimeStamp`, which can override local EXIF if mismatched!) into `MediaMetadata.creationTime` ([MediaItem reference](https://developers.google.com/photos/library/reference/rest/v1/mediaItems)).
  * **GPS:** `EXIF:GPSLatitude` / `GPSLongitude` populate Google Photos' map/location index. (Sharing links can strip geo per user settings.)
  * **Captions, Keywords & Faces:** Google Photos **ignores** `IPTC:Keywords`, `XMP:Subject`, and `XMP-mwg-rs:RegionList` for search/People (it runs its own server-side People clustering and vision search). Pass user captions explicitly in `NewMediaItem.description` (and also embed in `XMP:Description` / `IPTC:Caption-Abstract`), because embedded `IPTC:Caption-Abstract` / `XMP:Description` mapping to the UI Description field has historically been inconsistent across upload paths.
  * **In-app edits & Google Takeout:** Edits made inside Google Photos (date, location, description) are stored in Google's database and exported in Takeout as separate `.json` sidecars—not written back into the archived original file.
  * **Pre-1970 Dates (community/IssueTracker consensus, unverified in Google API spec):** Google Photos ingestion frequently clamps or mis-indexes `DateTimeOriginal` dates prior to `1970-01-01` (falling back to 1969/1970 or upload timestamp), even though manual date edits in the Google Photos web UI accept earlier years. Flag this in UI preflight before uploading pre-1970 scans.

---

## 3. Immich & Open/Pro Ecosystems

### 3.1 Immich REST API & Metadata Engine (Verified in Source Code)

Directly inspected in `immich-app/immich` ([`asset-media.controller.ts`](https://github.com/immich-app/immich/blob/main/server/src/controllers/asset-media.controller.ts), [`album.controller.ts`](https://github.com/immich-app/immich/blob/main/server/src/controllers/album.controller.ts), [`person.controller.ts`](https://github.com/immich-app/immich/blob/main/server/src/controllers/person.controller.ts), [`face.controller.ts`](https://github.com/immich-app/immich/blob/main/server/src/controllers/face.controller.ts), [`metadata.service.ts`](https://github.com/immich-app/immich/blob/main/server/src/services/metadata.service.ts), [`metadata.repository.ts`](https://github.com/immich-app/immich/blob/main/server/src/repositories/metadata.repository.ts), [`xmp-sidecars.md`](https://github.com/immich-app/immich/blob/main/docs/docs/features/xmp-sidecars.md)):

* **Upload & Albums:**
  * `POST /assets` (`multipart/form-data` with `assetData` + optional `sidecarData` `.xmp`, plus optional `x-immich-checksum` SHA-1 header for deduplication).
  * `POST /albums` to create an album; `PUT /albums/{id}/assets` or `PUT /albums/assets` to attach uploaded asset UUIDs.
* **EXIF/XMP Preservation & Sidecar Support:**
  * Immich runs `exiftool-vendored` with **`useMWG: true`**, `backfillTimezones: true`, `inferTimezoneFromDatestamps: true`, and `geo-tz` (deriving timezone from GPS coordinates when explicit offset is missing).
  * **Reads from embedded tags and `.xmp` sidecar** (preferring `<file>.<ext>.xmp` over `<file>.xmp`):
    * Dates (priority order in `EXIF_DATE_TAGS`): `SubSecDateTimeOriginal`, `SubSecCreateDate`, `DateTimeOriginal`, `CreationDate`, `CreateDate`, `MediaCreateDate`, `DateTimeCreated`, `GPSDateTime`, `DateTimeUTC`, `SonyDateTime2`, `SourceImageCreateTime`.
    * Description: `ImageDescription` / `Description`.
    * Tags/Keywords (priority order): `digiKam:TagsList` $\rightarrow$ `lr:HierarchicalSubject` (`|` converted to `/`) $\rightarrow$ `IPTC:Keywords`.
    * Location: `GPSLatitude`, `GPSLongitude` + internal reverse-geocoding (`country`, `state`, `city`). **Does NOT read `XMP-iptcExt:LocationShown`** (verified `False` in `immich-openapi-specs.json` and absent from `IMMICH_TAGS` in `metadata.repository.ts`).
* **Faces & People Import (`MWG-RS` + Direct REST API):**
  * **XMP Face Import:** When server setting `metadata.faces.import` is enabled, `applyTaggedFaces()` in `metadata.service.ts` (lines 900–1000) reads `RegionInfo.AppliedToDimensions` + `RegionInfo.RegionList`, transforms coordinates for EXIF `Orientation`, converts normalized `(X, Y, W, H)` center-based MWG coordinates to pixel bounding boxes, creates missing `Person` records, queues thumbnail generation, and saves faces with `sourceType: SourceType.Exif`. **Caveats:** (1) **Unnamed regions are skipped** (`if (!region.Name) continue;`); (2) **`XMP-iptcExt:PersonInImage` is NOT read**; (3) Immich's `SidecarWrite` job writes `Description`, `ImageDescription`, `DateTimeOriginal`, `GPSLatitude`, `GPSLongitude`, `Rating`, and `TagsList` back to `.xmp`, **not** `RegionInfo`.
  * **Direct Faces & People REST API (major advantage over Apple & Google!):**
    * `GET /people`, `POST /people`, `PUT /people/:id`, `POST /people/merge`
    * `POST /faces` (`AssetFaceCreateDto`) — programmatically create a face bounding box on an asset and bind it to a `personId`!
    * `GET /faces`, `PUT /faces/:id` (reassign face), `DELETE /faces/:id`
    * This means a desktop scanner can upload the scan via `POST /assets` (with embedded `MWG-RS` or `.xmp` sidecar) **and** reconcile/create `Person` entities directly via `/people` and `/faces` even if `metadata.faces.import` is off!

---

### 3.2 Ecosystem Support Matrix (`XMP-mwg-rs:RegionList` & `XMP-iptcExt:LocationShown`)

| Ecosystem | Reads `XMP-mwg-rs:RegionList`? | Writes `XMP-mwg-rs:RegionList`? | Reads/Writes `XMP-iptcExt:LocationShown`? | Primary Verification Status |
| :--- | :--- | :--- | :--- | :--- |
| **Apple Photos** | **No** (ignored on import) | **No** natively (`osxphotos` exports it) | **No** (reverse-geocodes from GPS only) | **Verified** (`osxphotos`, Apple PhotoKit/Support) |
| **Google Photos** | **No** (ignored; server AI only) | **No** (JSON sidecar in Takeout) | **No** (reverse-geocodes from GPS only) | **Verified** (Photos API docs & behavior) |
| **Immich** | **Yes** (if `metadata.faces.import = true` & `Name` present) | **No** (not in `SidecarWrite`; REST `/faces` available) | **No** (uses GPS + `geo-tz` + reverse-geocoding) | **Verified** (`immich-app/immich` source) |
| **Adobe Lightroom Classic** | **Yes** (MWG 2.0 compliant) | **Yes** (on Save Metadata / auto-XMP) | **Yes** (IPTC Extension `LocationShown` + Core `Sublocation`/`City`/`State`/`Country`) | **Inferred/Search** (`helpx.adobe.com` returned `403`; corroborated by ExifTool MWG spec) |
| **digiKam** | **Yes** (C++ `dmetadata_faces.cpp`) | **Yes** (when "Face Tags" write enabled) | **No** (`dmetadata_iptc.cpp` uses `Iptc.Application2.SubLocation` / `Xmp.iptc.Location`) | **Verified** (`KDE/digikam` source + [Metadata Settings](https://docs.digikam.org/en/setup_application/metadata_settings.html)) |
| **Mylio Photos** | **Yes** (MWG-compliant face regions) | **Yes** (XMP/embedded sync) | **Yes** ("Location Shown" + Saved Places + GPS) | **Search-verified** (`manual.mylio.com` is JS-rendered) |
| **Windows Photos** | **No** (legacy WLPG used proprietary `MP:RegionInfo`) | **No** | **No** | **Unverified against MS spec** (community consensus) |
| **Synology Photos (DSM 7)** | **No** (internal DB AI only; dropped Photo Station XMP support) | **No** | **No** | **Search-verified** (`kb.synology.com` is JS-rendered) |

**Metadata Strategy Takeaway:** Write **all** of:
1. `XMP-mwg-rs:RegionInfo` (`AppliedToDimensions` + `RegionList` normalized center/width/height + `Name` + `Type="Face"`) — feeds Immich, Lightroom, digiKam, Mylio.
2. `XMP-iptcExt:PersonInImage` + optional `IPTC:Keywords`/`XMP:Subject` — feeds Apple Photos search, `osxphotos`, archival DAMs.
3. `EXIF:GPSLatitude/Longitude` + IPTC Core (`City`, `Province-State`, `Country-PrimaryLocationName`, `Sub-location`) + `XMP-iptcExt:LocationShown` — ensures every map viewer (Apple, Google, Immich) and every IPTC/DAM tool displays the location.

---

## 4. On-Device AI Enrichment & Out-of-the-Box Facial Tagging

### 4.1 Local Face Detection, Embedding & Clustering Stack

* **Critical Apple `Vision` Reality Check:**
  Apple's public `Vision` framework provides `VNDetectFaceRectanglesRequest`, `VNDetectFaceLandmarksRequest`, `VNDetectFaceCaptureQualityRequest`, and `VNGenerateImageFeaturePrintRequest` (general-purpose image similarity print)—it does **not** expose a public face-recognition identity embedding API ([`VNDetectFaceRectanglesRequest`](https://developer.apple.com/documentation/vision/vndetectfacerectanglesrequest), [`VNFaceObservation`](https://developer.apple.com/documentation/vision/vnfaceobservation)).
* **Critical `InsightFace` Licensing Catch:**
  While `deepinsight/insightface` Python/C++ code is **MIT**, its default pretrained model packs (`buffalo_l`, `antelopev2`) are explicitly **non-commercial research only** ([InsightFace README](https://github.com/deepinsight/insightface/blob/master/README.md)): *"The training data containing the annotation (and the models trained with these data) are available for non-commercial research purposes only."* An open-source app with permissive MIT/Apache-2.0 distribution (or future paid Pro features / App Store distribution) should **avoid bundling `buffalo_l` weights**.

* **Recommended Permissively Licensed Local Stack (Apache 2.0 / MIT, ONNX Runtime + CoreML):**
  1. **Face Detection + 5-Point Landmarks:**
     * **macOS:** `VNDetectFaceRectanglesRequest` + `VNDetectFaceLandmarksRequest` + `VNDetectFaceCaptureQualityRequest` (zero model download, Apple Neural Engine) **or** cross-platform **OpenCV Zoo `YuNet`** (`face_detection_yunet_2026may.onnx`, **Apache 2.0**, detects faces down to `10x10` px with 5 landmarks for affine alignment) ([YuNet README](https://github.com/opencv/opencv_zoo/blob/main/models/face_detection_yunet/README.md), [OpenCV Zoo LICENSE](https://github.com/opencv/opencv_zoo/blob/main/LICENSE)).
  2. **Face Recognition Embedding (512-d L2-normalized):**
     * **High-accuracy tier:** **`fal/AuraFace-v1`** (ResNet100 ArcFace trained on commercially/publicly cleared data, **Apache 2.0**, ONNX compatible with `CoreMLExecutionProvider` / CPU / CUDA, drop-in InsightFace alignment) ([AuraFace-v1](https://huggingface.co/fal/AuraFace-v1)).
     * **Lightweight / ultra-fast tier:** **OpenCV Zoo `SFace`** (MobileFaceNet, **Apache 2.0**, 99.40% LFW, quantized INT8 variant available) ([SFace README](https://github.com/opencv/opencv_zoo/blob/main/models/face_recognition_sface/README.md)).
  3. **Batch Clustering UX (500 family scans):**
     * Align each detected face via 5-point similarity transform $\rightarrow$ compute 512-d embedding $\rightarrow$ gate low-resolution/blurry faces (`faceCaptureQuality` / min face box `>= 40px` after scan) into an "Unclustered/Low Confidence" bucket so they don't pollute clusters.
     * Run **Chinese Whispers** or **DBSCAN** on cosine similarity (Immich uses DBSCAN with `minFaces = 3` core points; for 500 scans, Chinese Whispers or hierarchical agglomerative clustering with threshold `cos_sim >= 0.45–0.55` works well even for people appearing only twice).
     * Show cluster strips ("Who is this? [14 faces]") so the user labels each person **once** $\rightarrow$ writes `MWG-RS:RegionList` + `PersonInImage` + optional `IPTC:Keywords`.
  4. **Cross-Session & Known-Reference Seeding:**
     * Persist labeled person centroid embeddings in a local SQLite vector table so subsequent scan batches auto-suggest names (`"Aunt Leyla (94%)"`).
     * Import known face references from: (a) local folders already tagged with `MWG-RS:RegionList`, (b) an Immich server (`GET /people` + `GET /people/:id/thumbnail`), or (c) user-selected reference portraits via PhotoKit/Picker (remember PhotoKit cannot export Apple's `People & Pets` names directly).

---

### 4.2 Local OCR & VLM Extraction (Handwriting, Quartz Date Stamps, Film Rebate Edges)

| Target Signal | Why Naive OCR Struggles | Recommended Local Pipeline & Licensing |
| :--- | :--- | :--- |
| **Back-of-photo handwriting** (cursive dates, names, places, captions) | Arbitrary rotation (`90°/180°/270°`), faded ink/pencil, cursive script, photo-lab ink stamps | **Primary (macOS/Cross-platform VLM):** **`Qwen3-VL-4B-Instruct`** (**Apache 2.0**; *avoid `Qwen2.5-VL-3B-Instruct`, which is `qwen-research` non-commercial!*) via **`mlx-vlm`** (**MIT**) on Apple Silicon or `llama.cpp`/ONNX elsewhere ([Qwen3-VL-4B](https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct), [mlx-vlm](https://github.com/Blaizzy/mlx-vlm)). Prompt for strict JSON: `{ transcription, inferred_date, date_precision, location_text, people_names }`. Fallback/fast pre-filter: Apple `VNRecognizeTextRequest` (`.accurate`) ([VNRecognizeTextRequest](https://developer.apple.com/documentation/vision/vnrecognizetextrequest)) or **`PaddleOCR` PP-OCRv5/v6** (**Apache 2.0**) ([PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR)). |
| **Front orange quartz date stamps** (`'94 12 25`, `1998 7 14`, `25 12 '89`) | 7-segment LED font, low contrast against bright backgrounds, ambiguous `YY MM DD` vs `DD MM YY` | **Crop bottom-right & rotated corners** $\rightarrow$ run color/edge-enhanced crop through **`Qwen3-VL-4B-Instruct`** (or **`Florence-2-large-ft`**, 0.77B **MIT**, [`Florence-2-large`](https://huggingface.co/microsoft/Florence-2-large)) to disambiguate `'94` vs `94` and return candidate date + confidence, with UI toggle for `YY/MM/DD` vs `DD/MM/YY` roll convention. |
| **Film rebate edge markings** (`KODAK GOLD 200-6`, `FUJI SUPERIA 400`, frame `24A`) | Tiny low-contrast orange/white mask text along sprockets outside the image frame | **Before auto-cropping the film frame**, strip-crop the top/bottom rebate borders, invert orange mask for negatives, run **`VNRecognizeTextRequest`** / **`PaddleOCR`** + regex/VLM lookup against a curated film-stock table (gives film stock + ASA/ISO + frame sequence order + approximate manufacture era). |

---

## 5. Best-in-Class Bulk Date & Location Picking UX (Competitor Study)

### 5.1 Competitor Strengths & Friction Points

| Tool | Best UX Patterns to Adopt | Friction / Gaps | Primary Source |
| :--- | :--- | :--- | :--- |
| **Mylio Photos** | **Fuzzy Date Picker** (Season & Year, Month & Year, Year, Decade, Date Range, Undated) integrated into a visual LifeCalendar; **Saved Places** (named pin + radius for 1-click stamping); `LocationShown` field. | Proprietary calendar/fuzzy extensions aren't understood by Apple/Google/Immich without EXIF projection. | [Mylio Fuzzy Dates / Saved Places](https://manual.mylio.com/en/articles/8351853-how-mylio-photos-handles-metadata) *(JS-rendered; details via `manual.mylio.com` index)* |
| **HoudahGeo** | Dedicated Mac **geocoding workbench**: map pin drop, **reference photo matching**, **favorite places**, live reverse-geocoding into IPTC City/State/Country, non-destructive sidecar/EXIF + optional Apple Photos sync. | Single-purpose tool (no scan ingestion, face clustering, or OCR). | [HoudahGeo](https://www.houdah.com/houdahGeo/) |
| **Photo Mechanic** | **Speed-first keyboard triage** & **Metadata (IPTC) Template** (`Cmd+I` / snapshots, variable substitution `{seqn}`, one-click "Apply Template to Selected", relative & absolute capture-date shifts). | Steep pro-journalist UI; weak map/fuzzy-date UX for family archives. | [Camera Bits Docs](https://docs.camerabits.com/) *(freshdesk links via `docs.camerabits.com`)* |
| **Lightroom Classic Map** | Drag-and-drop filmstrip thumbnails directly onto map pins; **Saved Locations** presets with radius circles; auto reverse-geocoding into `Sublocation`/`City`/`State`/`Country` + `LocationShown`. | Heavy catalog lock-in; no fuzzy date precision model. | *(Adobe HelpX `403`; corroborated by standard Lightroom Map workflow)* |
| **Tonfotos** | Clean family-archive timeline + face-clustering UI; **`F3` keyboard shortcut** for instant single/bulk date adjustment; family-tree relationship linking. | Lacks multi-tier fuzzy date semantics (maps everything to a single date); minimal geocoding UX. | [Tonfotos Docs](https://tonfotos.com/docs/) |
| **Photomyne** | Immediate post-scan capture flow prompting rough year/decade/album; **front + back scan pairing**; voice/auto-crop for album pages. | Cloud subscription lock-in; limited desktop/EXIF control. | [Photomyne FAQ](https://photomyne.com/faq) |
| **MemoryWeb** | Genealogy-first linking of People + Places + Approximate Dates + front/back prints. | Web/subscription model, not a local scanner/metadata pipeline. | *(DNS failed for `memoryweb.me` during fetch; summarized from search)* |
| **Apple Photos** | `Image > Adjust Date and Time` preserves **relative intervals** across multi-selection; `Image > Location > Copy/Assign Location`; simple pin drag. | Cannot model fuzzy precision ("Summer 1986"); ignores IPTC text-only locations without GPS. | [Apple Photos Date/Location Guide](https://support.apple.com/guide/photos/add-titles-captions-and-more-phta4e5a733f/mac) |

---

### 5.2 Recommended Data Model & UX Architecture for Scanned Archives

1. **Dual-Layer Fuzzy Date Representation (Lossless EDTF + Sortable EXIF/IPTC):**
   * **Canonical Precision Layer (EDTF — ISO 8601-2:2019):** Store exact user intent using Library of Congress **EDTF** strings ([LOC EDTF Spec](https://www.loc.gov/standards/datetime/)):
     * Exact day: `1994-12-25`
     * Month: `1994-12`
     * Season (EDTF Level 1): `1986-21` (Spring), `1986-22` (Summer), `1986-23` (Autumn), `1986-24` (Winter)
     * Approximate / Uncertain: `1972~` (circa 1972), `1986-06~`, `198X` (1980s decade)
     * Persist the raw EDTF string in a dedicated XMP property (and optionally `XMP-iptcExt:AOCircaDateCreated` / human note in caption if requested) so archival fidelity is never lost ([IPTC Photo Metadata Spec](https://www.iptc.org/std/photometadata/specification/IPTC-PhotoMetadata)).
   * **Ecosystem Sortable Projection (MWG 2.0 Compliant):** Because Apple Photos, Google Photos, and Immich require concrete `YYYY:MM:DD HH:MM:SS` strings to sort chronologically:
     * Project fuzzy dates to a deterministic midpoint/anchor in **`EXIF:DateTimeOriginal`**, **`XMP-photoshop:DateCreated`**, and **`IPTC:DateCreated`** (e.g., *"Summer 1986"* $\rightarrow$ `1986:07:01 12:00:00`, *"Circa 1972"* $\rightarrow$ `1972:06:15 12:00:00`), **keeping the scan date strictly in `EXIF:CreateDate` / `IPTC:DigitalCreationDate`** per MWG 2.0 ([ExifTool MWG Tags](https://exiftool.org/TagNames/MWG.html)).
     * Always pair with `EXIF:OffsetTimeOriginal` derived from the assigned location (via offline timezone polygon lookup like `geo-tz` or Apple `CLGeocoder`), preventing UTC-shift day-boundary bugs.

2. **Auto-Incrementing Sequential Timestamps per Roll / Album:**
   * When assigning a single fuzzy/event date ("Summer 1986", "Turkey Trip 1993") to a roll or batch of $N$ ordered scans, **automatically increment timestamps by `+60s` (configurable `+1s`/`+1m`)** in frame/scan order (`12:00:00`, `12:01:00`, `12:02:00`...).
   * **Why:** Apple Photos, Google Photos, and Immich break ties on identical `DateTimeOriginal` unpredictably (often by filename or upload completion order, scrambling film frame sequences).

3. **Sticky Location Presets + Interactive Map Pin Drop:**
   * **Sticky Presets Bar** (inspired by Mylio *Saved Places* + HoudahGeo): One-click/hotkey chips like `[1] Grandma's House — Ankara (39.9334, 32.8597)` storing lat/lon + radius + pre-resolved `City`, `Province-State`, `Country`, `Sub-location`, and timezone offset.
   * **Offline + Online Geocoding:** Ship an offline city/gazetteer + `geo-tz` database for instant zero-network lookup & timezone resolution, augmented by MapKit/Nominatim search and drag-onto-map pin drop.

4. **Keyboard-First Triage Flow:**
   * Natural-language date input parser (`"sum 86"` $\rightarrow$ `1986-22`, `"c. 1972"` $\rightarrow$ `1972~`, `"dec 94"` $\rightarrow$ `1994-12`) with `Tab` to accept VLM-extracted back-of-photo / quartz-stamp suggestions.
   * Single-key shortcuts for **Apply Sticky Location (`1–9`)**, **Copy/Paste Date+Location (`Cmd+Shift+C/V`)**, **Batch Sequence (`+1m`)**, **Confirm Face Cluster (`Enter`)**, and **Pair Front/Back (`B`)**—turning 500 raw scans into a fully indexed, multi-ecosystem archive in minutes rather than hours.
