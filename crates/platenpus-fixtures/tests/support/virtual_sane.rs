use std::io::Write;
use std::process::ExitCode;

const DEVICE_LINES: &str =
    "padded|Platenpus|Padded Flatbed|flatbed\nvirtual|Platenpus|Virtual Flatbed|flatbed";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "{message}");
            ExitCode::FAILURE
        }
    }
}

fn run(mut args: Vec<String>) -> Result<(), String> {
    if args
        .iter()
        .any(|arg| arg.starts_with("--formatted-device-list"))
    {
        return writeln!(std::io::stdout(), "{DEVICE_LINES}")
            .map_err(|source| format!("stdout failed: {source}"));
    }
    let stall = args.iter().position(|arg| arg.starts_with("--stall-once="));
    if let Some(index) = stall {
        let arg = args.remove(index);
        let path = arg
            .strip_prefix("--stall-once=")
            .ok_or("missing stall path")?;
        stall_once(path)?;
    }
    let scan = parse_scan(&args)?;
    if let Some(pattern) = &scan.batch {
        if !matches!(scan.source.as_str(), "ADF" | "ADF Duplex") || !pattern.contains("%04d") {
            return Err("unsupported batch request".to_owned());
        }
        for page in 1..=2 {
            let path = pattern.replace("%04d", &format!("{page:04}"));
            std::fs::write(&path, render(&scan, page))
                .map_err(|source| format!("batch write failed: {source}"))?;
        }
        return Ok(());
    }
    let bytes = render(&scan, 0);
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(&bytes)
        .and_then(|()| lock.flush())
        .map_err(|source| format!("stdout failed: {source}"))
}

fn stall_once(path: &str) -> Result<(), String> {
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    loop {
        file.write_all(b".")
            .and_then(|()| file.flush())
            .map_err(|error| error.to_string())?;
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

struct ScanRequest {
    device: String,
    resolution: u32,
    width: u32,
    height: u32,
    depth: u16,
    source: String,
    batch: Option<String>,
}

fn parse_scan(args: &[String]) -> Result<ScanRequest, String> {
    let mut device = String::new();
    let mut depth = 8u16;
    let mut source = String::new();
    let mut batch = None;
    let mut resolution = 300u32;
    let mut width = 300u32;
    let mut height = 200u32;
    for arg in args {
        let (name, value) = arg
            .split_once('=')
            .ok_or_else(|| format!("unknown argument {arg}"))?;
        match name {
            "--device-name" => device = value.to_owned(),
            "--format" => match value {
                "tiff" => {}
                _ => return Err(format!("unsupported --format value {value}")),
            },
            "--resolution" => {
                resolution = value
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --resolution value {value}"))?;
            }
            "--source" => {
                if !matches!(value, "Flatbed" | "ADF" | "ADF Duplex") {
                    return Err(format!("unsupported {name} value {value}"));
                }
                source = value.to_owned();
            }
            "--batch" => batch = Some(value.to_owned()),
            "--mode" => {
                if !matches!(value, "Color" | "Gray") {
                    return Err(format!("unsupported {name} value {value}"));
                }
            }
            "--depth" => {
                depth = value
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --depth value {value}"))?;
            }
            "--width" => {
                width = value
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --width value {value}"))?;
            }
            "--height" => {
                height = value
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --height value {value}"))?;
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if device.is_empty() {
        return Err("missing --device-name".to_owned());
    }
    if !matches!(depth, 8 | 16) {
        return Err(format!("unsupported --depth value {depth}"));
    }
    if width == 0 || height == 0 {
        return Err("scan dimensions must be positive".to_owned());
    }
    Ok(ScanRequest {
        device,
        resolution,
        width,
        height,
        depth,
        source,
        batch,
    })
}

fn render(request: &ScanRequest, page: u32) -> Vec<u8> {
    match (request.depth, request.device.as_str()) {
        (16, "padded") => {
            platenpus_fixtures::encode_tiff_rgb16(&render_padded(request, page), request.resolution)
        }
        (16, _) => {
            platenpus_fixtures::encode_tiff_rgb16(&render_16(request, page), request.resolution)
        }
        _ => platenpus_fixtures::encode_tiff_rgb8(&render_8(request, page), request.resolution),
    }
}

fn render_8(request: &ScanRequest, page: u32) -> image::RgbImage {
    image::RgbImage::from_fn(request.width, request.height, |x, y| {
        let inside = inside_rect(request, x, y);
        let value = match inside {
            true => 20 + ((x * 7 + y * 3 + page * 11) % 160) as u8,
            false => 236 - ((x + y) % 12) as u8,
        };
        image::Rgb([value, value.saturating_sub(4), value.saturating_sub(8)])
    })
}

fn render_16(request: &ScanRequest, page: u32) -> image::ImageBuffer<image::Rgb<u16>, Vec<u16>> {
    image::ImageBuffer::from_fn(request.width, request.height, |x, y| {
        let inside = inside_rect(request, x, y);
        let value = match inside {
            true => 900 + (((x * 131 + y * 977 + page * 163) % 30_000) as u16),
            false => 60_000 - (((x * 3 + y * 5) % 900) as u16),
        };
        let low = ((x * 257 + y * 131) % 256) as u16;
        image::Rgb([value | low, value | (low >> 1), value | (low >> 2)])
    })
}

fn render_padded(
    request: &ScanRequest,
    page: u32,
) -> image::ImageBuffer<image::Rgb<u16>, Vec<u16>> {
    image::ImageBuffer::from_fn(request.width, request.height, |x, y| {
        let inside = inside_rect(request, x, y);
        let level = match inside {
            true => (x * 7 + y * 3 + page * 11) % 200 + 16,
            false => 236 - ((x + y) % 12),
        };
        let value = (level as u16) * 257;
        image::Rgb([value, value, value])
    })
}

fn inside_rect(request: &ScanRequest, x: u32, y: u32) -> bool {
    let left = request.width / 5;
    let right = request.width - request.width / 5;
    let top = request.height / 4;
    let bottom = request.height - request.height / 4;
    x >= left && x < right && y >= top && y < bottom
}
