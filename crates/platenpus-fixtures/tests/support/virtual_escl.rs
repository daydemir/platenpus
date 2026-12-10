use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;

const CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Platenpus Fixture 9000</pwg:MakeAndModel>
  <pwg:SerialNumber>FIXTURE-0001</pwg:SerialNumber>
  <scan:Platen>
    <scan:PlatenInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:SettingProfiles>
        <scan:SettingProfile>
          <scan:ColorModes>
            <scan:ColorMode>RGB24</scan:ColorMode>
            <scan:ColorMode>RGB48</scan:ColorMode>
          </scan:ColorModes>
          <scan:SupportedResolutions>
            <scan:DiscreteResolutions>
              <scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
            </scan:DiscreteResolutions>
          </scan:SupportedResolutions>
        </scan:SettingProfile>
      </scan:SettingProfiles>
      <scan:InputSource>Platen</scan:InputSource>
    </scan:PlatenInputCaps>
  </scan:Platen>
  <scan:Adf>
    <scan:AdfSimplexInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:SettingProfiles>
        <scan:SettingProfile>
          <scan:ColorModes>
            <scan:ColorMode>RGB24</scan:ColorMode>
            <scan:ColorMode>RGB48</scan:ColorMode>
          </scan:ColorModes>
          <scan:SupportedResolutions>
            <scan:DiscreteResolutions>
              <scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
            </scan:DiscreteResolutions>
          </scan:SupportedResolutions>
        </scan:SettingProfile>
      </scan:SettingProfiles>
      <scan:InputSource>Feeder</scan:InputSource>
    </scan:AdfSimplexInputCaps>
    <scan:AdfDuplexInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:SettingProfiles>
        <scan:SettingProfile>
          <scan:ColorModes>
            <scan:ColorMode>RGB24</scan:ColorMode>
            <scan:ColorMode>RGB48</scan:ColorMode>
          </scan:ColorModes>
          <scan:SupportedResolutions>
            <scan:DiscreteResolutions>
              <scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
            </scan:DiscreteResolutions>
          </scan:SupportedResolutions>
        </scan:SettingProfile>
      </scan:SettingProfiles>
      <scan:InputSource>ADFDuplex</scan:InputSource>
    </scan:AdfDuplexInputCaps>
  </scan:Adf>
</scan:ScannerCapabilities>"#;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let address_file = std::env::args()
        .skip(1)
        .find_map(|arg| arg.strip_prefix("--address-file=").map(str::to_owned))
        .ok_or_else(|| "missing --address-file".to_owned())?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|source| source.to_string())?;
    let address = listener.local_addr().map_err(|source| source.to_string())?;
    std::fs::write(&address_file, format!("http://{address}"))
        .map_err(|source| format!("address file failed: {source}"))?;
    let pages = Arc::new(Mutex::new(1usize));
    let served = Arc::new(Mutex::new(0usize));
    let job = Arc::new(Mutex::new(0usize));
    for incoming in listener.incoming() {
        let mut stream = incoming.map_err(|source| source.to_string())?;
        let pages = Arc::clone(&pages);
        let served = Arc::clone(&served);
        let job = Arc::clone(&job);
        thread::spawn(move || {
            let _ = serve(&mut stream, &pages, &served, &job);
        });
    }
    Ok(())
}

fn serve(
    stream: &mut TcpStream,
    pages: &Mutex<usize>,
    served: &Mutex<usize>,
    job: &Mutex<usize>,
) -> Result<(), String> {
    let (head, body) = read_request(stream).ok_or_else(|| "request failed".to_owned())?;
    let mut words = head.split_whitespace();
    let method = words.next().unwrap_or_default();
    let target = words.next().unwrap_or_default();
    let response = match (method, target) {
        ("GET", "/eSCL/ScannerCapabilities") => text_response(200, CAPABILITIES.as_bytes()),
        ("POST", "/eSCL/ScanJobs") => {
            let duplex = String::from_utf8_lossy(&body).contains("<scan:Duplex>true</scan:Duplex>");
            *pages.lock().expect("pages") = match duplex {
                true => 2,
                false => 1,
            };
            *served.lock().expect("served") = 0;
            *job.lock().expect("job") += 1;
            response(201, &["Location: /eSCL/ScanJobs/1"], b"")
        }
        ("GET", "/eSCL/ScanJobs/1/NextDocument") => {
            let index = {
                let mut served = served.lock().expect("served");
                let index = *served;
                *served += 1;
                index
            };
            let current_job = *job.lock().expect("job");
            match index < *pages.lock().expect("pages") {
                true => binary_response(&document(current_job * 16 + index)),
                false => response(404, &[], b""),
            }
        }
        ("DELETE", _) => text_response(200, b""),
        _ => text_response(404, b""),
    };
    stream
        .write_all(&response)
        .map_err(|source| source.to_string())
}

fn document(page: usize) -> Vec<u8> {
    let image = image::ImageBuffer::from_fn(160, 120, |x, y| {
        let value = 2000 + ((x * 811 + y * 1237 + page as u32 * 521) % 60_000) as u16;
        image::Rgb([value, value.wrapping_mul(3), value.wrapping_mul(5)])
    });
    platenpus_fixtures::encode_tiff_rgb16(&image, 300)
}

fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut collected = Vec::new();
    let mut buffer = [0u8; 1024];
    let end = loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        collected.extend_from_slice(&buffer[..read]);
        if let Some(end) = collected
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            break end;
        }
    };
    let head = String::from_utf8(collected[..end].to_vec()).ok()?;
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            match name.trim().eq_ignore_ascii_case("content-length") {
                true => value.trim().parse::<usize>().ok(),
                false => None,
            }
        })
        .unwrap_or(0);
    let mut body = collected[end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&buffer[..read]);
    }
    Some((head, body))
}

fn response(status: u16, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut response = format!("HTTP/1.1 {status} OK\r\n").into_bytes();
    for header in headers {
        response.extend_from_slice(header.as_bytes());
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    response.extend_from_slice(body);
    response
}

fn text_response(status: u16, body: &[u8]) -> Vec<u8> {
    response(status, &["Content-Type: text/xml"], body)
}

fn binary_response(body: &[u8]) -> Vec<u8> {
    response(200, &["Content-Type: image/tiff"], body)
}
