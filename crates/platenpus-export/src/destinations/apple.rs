use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use platenpus_contracts::{ExportIntentAndReceipt, FieldProjectionPolicy, NonBlankText};
use serde::{Deserialize, Serialize};

use crate::ExportError;
use crate::pipeline::{Payload, artifact_stem};

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AppleOperation {
    Submit,
    Reconcile,
}

#[derive(Serialize)]
struct BridgeRequest<'a> {
    operation: AppleOperation,
    library_id: &'a NonBlankText,
    attempt_id: &'a platenpus_contracts::AttemptId,
    export_id: &'a str,
    projection: &'a FieldProjectionPolicy,
    payload: &'a Payload,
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
    let data = serde_json::to_vec(&BridgeRequest {
        operation,
        library_id: target,
        attempt_id: &receipt.attempt_id,
        export_id: &artifact_stem(receipt)?,
        projection: &receipt.field_projection_policy,
        payload,
    })
    .map_err(|_| ExportError::InvalidPayload)?;
    let mut child = Command::new(bridge)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ExportError::BackendUnavailable)?;
    let write = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(&data).is_ok());
    if !write {
        let _ = child.kill();
    }
    let output = child.wait_with_output()?;
    if write
        && output.status.success()
        && let Ok(response) = serde_json::from_slice::<BridgeResponse>(&output.stdout)
    {
        return Ok(match response {
            BridgeResponse::Found { remote_id } => Some(remote_id),
            BridgeResponse::Missing => None,
        });
    }
    if submitting {
        Ok(None)
    } else {
        Err(ExportError::ReconciliationUnavailable)
    }
}
