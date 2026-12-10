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

fn run(args: Vec<String>) -> Result<(), String> {
    if args
        .iter()
        .any(|arg| arg.starts_with("--formatted-device-list"))
    {
        return writeln!(std::io::stdout(), "{DEVICE_LINES}")
            .map_err(|source| format!("stdout failed: {source}"));
    }
    let scan = parse_scan(&args)?;
    let bytes = render(&scan)?;
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(&bytes)
        .and_then(|()| lock.flush())
        .map_err(|source| format!("stdout failed: {source}"))
}

struct ScanRequest {
    device: String,
    width: u32,
    height: u32,
    depth: u16,
}

fn parse_scan(args: &[String]) -> Result<ScanRequest, String> {
    let mut device = String::new();
    let mut depth = 8u16;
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
                value
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --resolution value {value}"))?;
            }
            "--mode" | "--source" => {
                if value.is_empty() {
                    return Err(format!("missing value for {name}"));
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
        width,
        height,
        depth,
    })
}

fn render(request: &ScanRequest) -> Result<Vec<u8>, String> {
    let dynamic = match (request.depth, request.device.as_str()) {
        (16, "padded") => image::DynamicImage::ImageRgb16(render_padded(request)),
        (16, _) => image::DynamicImage::ImageRgb16(render_16(request)),
        _ => image::DynamicImage::ImageRgb8(render_8(request)),
    };
    let mut buffer = std::io::Cursor::new(Vec::new());
    dynamic
        .write_to(&mut buffer, image::ImageFormat::Tiff)
        .map_err(|source| format!("tiff encode failed: {source}"))?;
    Ok(buffer.into_inner())
}

fn render_8(request: &ScanRequest) -> image::RgbImage {
    image::RgbImage::from_fn(request.width, request.height, |x, y| {
        let inside = inside_rect(request, x, y);
        let value = match inside {
            true => 20 + ((x * 7 + y * 3) % 160) as u8,
            false => 236 - ((x + y) % 12) as u8,
        };
        image::Rgb([value, value.saturating_sub(4), value.saturating_sub(8)])
    })
}

fn render_16(request: &ScanRequest) -> image::ImageBuffer<image::Rgb<u16>, Vec<u16>> {
    image::ImageBuffer::from_fn(request.width, request.height, |x, y| {
        let inside = inside_rect(request, x, y);
        let value = match inside {
            true => 900 + (((x * 131 + y * 977) % 30_000) as u16),
            false => 60_000 - (((x * 3 + y * 5) % 900) as u16),
        };
        let low = ((x * 257 + y * 131) % 256) as u16;
        image::Rgb([value | low, value | (low >> 1), value | (low >> 2)])
    })
}

fn render_padded(request: &ScanRequest) -> image::ImageBuffer<image::Rgb<u16>, Vec<u16>> {
    image::ImageBuffer::from_fn(request.width, request.height, |x, y| {
        let inside = inside_rect(request, x, y);
        let level = match inside {
            true => (x * 7 + y * 3) % 200 + 16,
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
