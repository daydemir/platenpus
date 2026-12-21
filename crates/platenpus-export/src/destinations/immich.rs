use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use platenpus_contracts::{ExportIntentAndReceipt, FieldProjectionPolicy, NonBlankText};
use platenpus_core::hash_bytes;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AssetId, exchange_id, lookup_json, media_name, remote_id, successful};
use crate::ExportError;
use crate::http::{ApiToken, Auth, Exchange, HttpEndpoint, Method, Response, percent, request};
use crate::pipeline::Payload;
use crate::xmp::{XmpMetadata, iso_date};

fn device_id(receipt: &ExportIntentAndReceipt, target: &NonBlankText) -> String {
    let hash = hash_bytes(receipt.logical_item_id.as_str().as_bytes());
    format!("{}-{}", target, hash.hex())
}

pub(super) fn immich_submit(
    endpoint: &HttpEndpoint,
    token: &ApiToken,
    target_id: &NonBlankText,
    receipt: &ExportIntentAndReceipt,
    payload: &Payload,
) -> Result<Exchange<NonBlankText>, ExportError> {
    let media = payload.primary()?;
    let mut boundary = format!("platenpus-{}", receipt.payload_sha256.hex());
    let device = device_id(receipt, target_id);
    let captured = media.captured_at.to_string();
    let fields = [
        ("deviceAssetId", receipt.attempt_id.as_str()),
        ("deviceId", device.as_str()),
        ("fileCreatedAt", captured.as_str()),
        ("fileModifiedAt", captured.as_str()),
    ];
    while media
        .bytes
        .windows(boundary.len())
        .any(|window| window == boundary.as_bytes())
        || fields.iter().any(|(_, value)| value.contains(&boundary))
    {
        boundary.push('a');
    }
    let mut body = Vec::new();
    for (name, value) in fields {
        write!(
            body,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )?;
    }
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"assetData\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
        media_name(receipt, payload)?,
        media.format.mime()
    )?;
    body.extend_from_slice(&media.bytes);
    write!(body, "\r\n--{boundary}--\r\n")?;
    token.check(&body)?;
    let content_type = format!("multipart/form-data; boundary={boundary}");
    let response = successful(request(
        endpoint,
        Method::Post,
        "/api/assets",
        Auth::Immich(token),
        &[("Content-Type", &content_type)],
        &body,
    )?)?;
    Ok(exchange_id(response, token))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImmichAsset {
    id: String,
    device_asset_id: String,
    device_id: String,
}

pub(super) fn immich_lookup(
    endpoint: &HttpEndpoint,
    token: &ApiToken,
    target_id: &NonBlankText,
    receipt: &ExportIntentAndReceipt,
) -> Result<Option<NonBlankText>, ExportError> {
    let device = device_id(receipt, target_id);
    let path = format!(
        "/api/assets?deviceAssetId={}&deviceId={}",
        percent(receipt.attempt_id.as_str()),
        percent(&device)
    );
    let response = request(endpoint, Method::Get, &path, Auth::Immich(token), &[], &[])?;
    let assets: Vec<ImmichAsset> = lookup_json(response)?;
    let mut matches = assets.iter().filter(|asset| {
        asset.device_asset_id == receipt.attempt_id.as_str() && asset.device_id == device
    });
    let result = matches
        .next()
        .map(|asset| remote_id(token, &asset.id))
        .transpose()?;
    if matches.next().is_some() {
        return Err(ExportError::ReconciliationUnavailable);
    }
    Ok(result)
}

fn json_request(
    endpoint: &HttpEndpoint,
    method: Method,
    path: &str,
    auth: Auth<'_>,
    data: &Value,
) -> Result<Exchange<Response>, ExportError> {
    let body = serde_json::to_vec(data).map_err(|_| ExportError::InvalidPayload)?;
    if let Auth::Immich(token) = auth {
        token.check(&body)?;
    }
    request(
        endpoint,
        method,
        path,
        auth,
        &[("Content-Type", "application/json")],
        &body,
    )
}

#[derive(Deserialize)]
struct Person {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct People {
    people: Vec<Person>,
    has_next_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignedFace {
    person: Option<AssetId>,
    bounding_box_x1: u32,
    bounding_box_y1: u32,
    bounding_box_x2: u32,
    bounding_box_y2: u32,
}

pub(super) fn immich_metadata(
    endpoint: &HttpEndpoint,
    token: &ApiToken,
    asset: &NonBlankText,
    metadata: &XmpMetadata,
    policy: &FieldProjectionPolicy,
) -> Result<bool, ExportError> {
    let auth = Auth::Immich(token);
    let mut values = BTreeMap::new();
    if let Some(caption) = &metadata.description {
        values.insert("description", json!(caption.as_str()));
    }
    if let Some(gps) = &metadata.gps {
        values.insert("latitude", json!(gps.lat.get()));
        values.insert("longitude", json!(gps.lon.get()));
    }
    if let Some(date) = policy
        .edtf_display_anchor_used
        .as_ref()
        .or(metadata.edtf.as_ref())
        .and_then(iso_date)
        .filter(|date| date.len() == 10)
    {
        values.insert("dateTimeOriginal", json!(date));
    }
    if !values.is_empty()
        && successful(json_request(
            endpoint,
            Method::Put,
            &format!("/api/assets/{}", percent(asset.as_str())),
            auth,
            &json!(values),
        )?)?
        .is_none()
    {
        return Ok(false);
    }
    if metadata.face_regions.is_empty() {
        return Ok(true);
    }
    let dimensions = metadata
        .face_dimensions
        .ok_or(ExportError::InvalidPayload)?;
    let faces: Vec<AssignedFace> = lookup_json(request(
        endpoint,
        Method::Get,
        &format!("/api/faces?id={}", percent(asset.as_str())),
        auth,
        &[],
        &[],
    )?)?;
    let mut by_name = BTreeMap::<_, NonBlankText>::new();
    let mut boxes = BTreeSet::new();
    for face in &metadata.face_regions {
        let person = if let Some(person) = by_name.get(&face.name) {
            person.clone()
        } else {
            let Some(person) = immich_person(endpoint, token, &face.name)? else {
                return Ok(false);
            };
            by_name.insert(face.name.clone(), person.clone());
            person
        };
        let pixel = |center: f64, extent: f64, dimension: u32, sign: f64| {
            ((center + sign * extent / 2.0) * f64::from(dimension)).round() as u32
        };
        let w = dimensions.width.get();
        let h = dimensions.height.get();
        let x1 = pixel(face.x.get(), face.width.get(), w, -1.0);
        let x2 = pixel(face.x.get(), face.width.get(), w, 1.0);
        let y1 = pixel(face.y.get(), face.height.get(), h, -1.0);
        let y2 = pixel(face.y.get(), face.height.get(), h, 1.0);
        if !boxes.insert((person.clone(), x1, y1, x2, y2))
            || faces.iter().any(|existing| {
                existing
                    .person
                    .as_ref()
                    .is_some_and(|id| id.id == person.as_str())
                    && [
                        existing.bounding_box_x1,
                        existing.bounding_box_y1,
                        existing.bounding_box_x2,
                        existing.bounding_box_y2,
                    ] == [x1, y1, x2, y2]
            })
        {
            continue;
        }
        if x1 >= x2 || y1 >= y2 {
            return Err(ExportError::InvalidProjection);
        }
        let data = json!({
            "assetId": asset, "personId": person,
            "imageWidth": w, "imageHeight": h, "x": x1, "y": y1,
            "width": x2 - x1, "height": y2 - y1,
        });
        if successful(json_request(
            endpoint,
            Method::Post,
            "/api/faces",
            auth,
            &data,
        )?)?
        .is_none()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn immich_person(
    endpoint: &HttpEndpoint,
    token: &ApiToken,
    name: &NonBlankText,
) -> Result<Option<NonBlankText>, ExportError> {
    let auth = Auth::Immich(token);
    let mut found = None;
    for page in 1..=100 {
        let people: People = lookup_json(request(
            endpoint,
            Method::Get,
            &format!("/api/people?page={page}"),
            auth,
            &[],
            &[],
        )?)?;
        for person in people
            .people
            .into_iter()
            .filter(|person| person.name == name.as_str())
        {
            if found.is_some() {
                return Err(ExportError::ReconciliationUnavailable);
            }
            found = Some(remote_id(token, &person.id)?);
        }
        if !people.has_next_page {
            return if found.is_some() {
                Ok(found)
            } else {
                let reply = successful(json_request(
                    endpoint,
                    Method::Post,
                    "/api/people",
                    auth,
                    &json!({"name": name}),
                )?)?;
                Ok(match exchange_id(reply, token) {
                    Exchange::Ack(id) => Some(id),
                    Exchange::LostAck => None,
                })
            };
        }
    }
    Err(ExportError::ReconciliationUnavailable)
}
