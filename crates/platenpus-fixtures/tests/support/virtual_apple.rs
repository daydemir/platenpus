use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut request: Value = serde_json::from_reader(io::stdin().lock())?;
    if request["library_id"] == "hang" {
        thread::sleep(Duration::from_secs(60));
        return Ok(());
    }
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid bridge request");
    let [front, back] = request["assets"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(invalid)?
    else {
        return Err(invalid().into());
    };
    if front["side"] != "front"
        || back["side"] != "back"
        || front["resource_type"] != "photo"
        || back["resource_type"] != "photo"
        || front["id"] == back["id"]
        || front["related_asset_id"] != back["id"]
        || back["related_asset_id"] != front["id"]
        || request["payload"]["front"]["bytes"]
            .as_array()
            .is_none_or(Vec::is_empty)
        || request["payload"]["back"]["bytes"]
            .as_array()
            .is_none_or(Vec::is_empty)
    {
        return Err(invalid().into());
    }
    let state = std::env::current_exe()?.with_extension("submission.json");
    match request["operation"].as_str() {
        Some("submit") => {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(state)?;
            serde_json::to_writer(&mut file, &request)?;
            file.sync_all()?;
            if request["library_id"] == "lost_ack" {
                return Ok(());
            }
        }
        Some("reconcile") => {
            let submitted: Value = serde_json::from_slice(&fs::read(state)?)?;
            request["operation"] = json!("submit");
            if submitted != request {
                return Err(invalid().into());
            }
        }
        _ => return Err(invalid().into()),
    }
    io::stdout().write_all(br#"{"status":"found","remote_id":"apple_front"}"#)?;
    Ok(())
}
