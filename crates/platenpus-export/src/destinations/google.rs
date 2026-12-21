use std::collections::BTreeSet;

use platenpus_contracts::{ExportIntentAndReceipt, NonBlankText};
use serde::Deserialize;
use serde_json::json;

use super::{AssetId, lookup_json, media_name, remote_id, successful};
use crate::ExportError;
use crate::http::{ApiToken, Auth, Exchange, HttpEndpoint, Method, percent, request};
use crate::pipeline::Payload;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleResults {
    new_media_item_results: Vec<GoogleResult>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleResult {
    media_item: Option<AssetId>,
    status: Option<GoogleStatus>,
}

#[derive(Deserialize)]
struct GoogleStatus {
    #[serde(default)]
    code: i32,
}

pub(super) fn google_submit(
    endpoint: &HttpEndpoint,
    token: &ApiToken,
    target: &NonBlankText,
    receipt: &ExportIntentAndReceipt,
    payload: &Payload,
) -> Result<Exchange<NonBlankText>, ExportError> {
    let auth = Auth::Google(token);
    let media = payload.primary()?;
    let name = media_name(receipt, payload)?;
    let client_id = percent(receipt.attempt_id.as_str());
    let headers = [
        ("Content-Type", "application/octet-stream"),
        ("X-Goog-Upload-Content-Type", media.format.mime()),
        ("X-Goog-Upload-Protocol", "raw"),
        ("X-Platenpus-Client-Id", client_id.as_str()),
    ];
    let response = successful(request(
        endpoint,
        Method::Post,
        "/v1/uploads",
        auth,
        &headers,
        &media.bytes,
    )?)?;
    let Some(response) = response else {
        return Ok(Exchange::LostAck);
    };
    let Ok(upload_token) = std::str::from_utf8(&response.body) else {
        return Ok(Exchange::LostAck);
    };
    let upload_token = upload_token.trim();
    if upload_token.is_empty() || upload_token.chars().any(char::is_control) {
        return Ok(Exchange::LostAck);
    }
    let Ok(upload_credential) = ApiToken::new(upload_token) else {
        return Ok(Exchange::LostAck);
    };
    let mut item = json!({"simpleMediaItem": {"uploadToken": upload_token, "fileName": name}});
    if let Some(description) = &payload.metadata.description {
        item["description"] = json!(description);
    }
    let data = json!({"albumId": target, "newMediaItems": [item]});
    let bytes = serde_json::to_vec(&data).map_err(|_| ExportError::InvalidPayload)?;
    let reply = successful(request(
        endpoint,
        Method::Post,
        "/v1/mediaItems:batchCreate",
        auth,
        &[
            ("Content-Type", "application/json"),
            ("X-Platenpus-Client-Id", &client_id),
        ],
        &bytes,
    )?)?;
    let Some(results) = reply.and_then(|reply| reply.json::<GoogleResults>()) else {
        return Ok(Exchange::LostAck);
    };
    let [result] = results.new_media_item_results.as_slice() else {
        return Ok(Exchange::LostAck);
    };
    if result
        .status
        .as_ref()
        .is_some_and(|status| status.code != 0)
    {
        return Err(ExportError::ReconciliationUnavailable);
    }
    Ok(
        match result
            .media_item
            .as_ref()
            .filter(|asset| upload_credential.check(asset.id.as_bytes()).is_ok())
            .and_then(|asset| remote_id(token, &asset.id).ok())
        {
            Some(id) => Exchange::Ack(id),
            None => Exchange::LostAck,
        },
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GooglePage {
    media_items: Vec<GoogleAsset>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct GoogleAsset {
    id: String,
    filename: String,
}

pub(super) fn google_lookup(
    endpoint: &HttpEndpoint,
    token: &ApiToken,
    receipt: &ExportIntentAndReceipt,
    payload: &Payload,
) -> Result<Option<NonBlankText>, ExportError> {
    let filename = media_name(receipt, payload)?;
    let client_id = percent(receipt.attempt_id.as_str());
    let headers = [("X-Platenpus-Client-Id", client_id.as_str())];
    let mut path = format!("/v1/mediaItems?pageSize=100&client_id={client_id}");
    let mut pages = BTreeSet::new();
    for _ in 0..100 {
        let page: GooglePage = lookup_json(request(
            endpoint,
            Method::Get,
            &path,
            Auth::Google(token),
            &headers,
            &[],
        )?)?;
        if let Some(asset) = page
            .media_items
            .into_iter()
            .find(|asset| asset.filename == filename)
        {
            return Ok(Some(remote_id(token, &asset.id)?));
        }
        let Some(next) = page.next_page_token else {
            return Ok(None);
        };
        if !pages.insert(next.clone()) {
            break;
        }
        path = format!(
            "/v1/mediaItems?pageSize=100&client_id={client_id}&pageToken={}",
            percent(&next)
        );
    }
    Err(ExportError::ReconciliationUnavailable)
}
