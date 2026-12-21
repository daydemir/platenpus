use std::io::{Read, Seek};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use platenpus_contracts::{
    AttemptId, ExportIntentAndReceipt, FieldProjectionPolicy, NonBlankText, Sha256Digest,
};
use serde::{Deserialize, Serialize};

use crate::ExportError;
use crate::pipeline::{Media, Payload, artifact_stem};
use crate::xmp::{XmpMetadata, display_iso_day};

const BRIDGE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE: u64 = 64 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AppleOperation {
    Submit,
    Reconcile,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Side {
    Front,
    Back,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum ResourceType {
    Photo,
}

#[derive(Serialize)]
struct BridgeAsset<'a> {
    id: &'a str,
    related_asset_id: Option<&'a str>,
    side: Side,
    resource_type: ResourceType,
    orientation: Option<u8>,
}

#[derive(Serialize)]
struct BridgeRequest<'a> {
    operation: AppleOperation,
    library_id: &'a NonBlankText,
    attempt_id: &'a AttemptId,
    export_id: &'a str,
    projection: &'a FieldProjectionPolicy,
    payload: BridgePayload<'a>,
    assets: Vec<BridgeAsset<'a>>,
    creation_day: Option<&'a str>,
}

#[derive(Serialize)]
struct BridgePayload<'a> {
    backend: &'a Sha256Digest,
    front: Option<&'a Media>,
    back: Option<&'a Media>,
    metadata: XmpMetadata,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum BridgeResponse {
    Found { remote_id: NonBlankText },
    Missing,
}

pub(super) fn apple(
    bridge: &Path,
    target: &NonBlankText,
    receipt: &ExportIntentAndReceipt,
    payload: &Payload,
    operation: AppleOperation,
) -> Result<Option<NonBlankText>, ExportError> {
    let submitting = matches!(operation, AppleOperation::Submit);
    let export_id = artifact_stem(receipt)?;
    let back_id = format!("{export_id}_back");
    let mut assets = Vec::new();
    if payload.front.is_some() {
        assets.push(BridgeAsset {
            id: &export_id,
            related_asset_id: payload.back.as_ref().map(|_| back_id.as_str()),
            side: Side::Front,
            resource_type: ResourceType::Photo,
            orientation: Some(1),
        });
    }
    if payload.back.is_some() {
        assets.push(BridgeAsset {
            id: &back_id,
            related_asset_id: payload.front.as_ref().map(|_| export_id.as_str()),
            side: Side::Back,
            resource_type: ResourceType::Photo,
            orientation: None,
        });
    }
    let policy = &receipt.field_projection_policy;
    let mut metadata = payload.metadata.clone();
    metadata.face_regions.clear();
    metadata.face_dimensions = None;
    if !policy.person_tags_to_keywords {
        metadata.keywords.clear();
    }
    let request = BridgeRequest {
        operation,
        library_id: target,
        attempt_id: &receipt.attempt_id,
        export_id: &export_id,
        projection: policy,
        payload: BridgePayload {
            backend: &payload.backend,
            front: payload.front.as_ref(),
            back: payload.back.as_ref(),
            metadata,
        },
        assets,
        creation_day: display_iso_day(
            payload.metadata.edtf.as_ref(),
            policy.edtf_display_anchor_used.as_ref(),
        ),
    };
    match run_bridge(bridge, &request, BRIDGE_TIMEOUT)? {
        Some(BridgeResponse::Found { remote_id }) => Ok(Some(remote_id)),
        Some(BridgeResponse::Missing) => Ok(None),
        None if submitting => Ok(None),
        None => Err(ExportError::ReconciliationUnavailable),
    }
}

fn run_bridge(
    bridge: &Path,
    request: &impl Serialize,
    timeout: Duration,
) -> Result<Option<BridgeResponse>, ExportError> {
    let mut input = tempfile::tempfile()?;
    serde_json::to_writer(&mut input, request).map_err(|_| ExportError::InvalidPayload)?;
    input.rewind()?;
    let mut output = tempfile::tempfile()?;
    let mut child = Command::new(bridge)
        .env_clear()
        .stdin(Stdio::from(input))
        .stdout(Stdio::from(output.try_clone()?))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ExportError::BackendUnavailable)?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Ok(None),
            Ok(None) if started.elapsed() < timeout => thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                child.wait()?;
                return result.map(|_| None).map_err(Into::into);
            }
        }
    }
    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(MAX_RESPONSE + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_RESPONSE)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hung_bridge_is_killed_at_the_deadline() -> Result<(), ExportError> {
        let bridge = platenpus_fixtures::built_binary("virtual-apple");
        let start = Instant::now();
        let response = run_bridge(
            &bridge,
            &serde_json::json!({"library_id": "hang"}),
            Duration::from_millis(300),
        )?;
        assert!(response.is_none());
        assert!(start.elapsed() < Duration::from_secs(10));
        Ok(())
    }
}
