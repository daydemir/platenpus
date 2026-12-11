use std::io::Read;
use std::net::TcpStream;

pub const CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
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
          <scan:DocumentFormat>image/tiff</scan:DocumentFormat>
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
          <scan:DocumentFormat>image/tiff</scan:DocumentFormat>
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
          <scan:DocumentFormat>image/tiff</scan:DocumentFormat>
          <scan:SupportedResolutions>
            <scan:DiscreteResolutions>
              <scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
            </scan:DiscreteResolutions>
          </scan:SupportedResolutions>
        </scan:SettingProfile>
      </scan:SettingProfiles>
      <scan:InputSource>Feeder</scan:InputSource>
    </scan:AdfDuplexInputCaps>
  </scan:Adf>
</scan:ScannerCapabilities>"#;

pub fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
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

pub fn response(status: u16, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut response = format!("HTTP/1.1 {status} OK\r\n").into_bytes();
    for header in headers {
        response.extend_from_slice(header.as_bytes());
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    response.extend_from_slice(body);
    response
}

pub fn text_response(status: u16, body: &[u8]) -> Vec<u8> {
    response(status, &["Content-Type: text/xml"], body)
}

pub fn binary_response(body: &[u8], content_type: &str) -> Vec<u8> {
    response(200, &[&format!("Content-Type: {content_type}")], body)
}
