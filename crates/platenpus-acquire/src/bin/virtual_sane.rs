use std::io::Write;
use std::process::ExitCode;

const DEVICE_LINE: &str = "virtual|Platenpus|Virtual Flatbed|flatbed";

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
        return writeln!(std::io::stdout(), "{DEVICE_LINE}")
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
    width: u32,
    height: u32,
    depth: u16,
}

fn parse_scan(args: &[String]) -> Result<ScanRequest, String> {
    let mut depth = 8u16;
    let mut width = 300u32;
    let mut height = 200u32;
    for arg in args {
        let Some((name, value)) = arg.split_once('=') else {
            continue;
        };
        match name {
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
            _ => {}
        }
    }
    if !matches!(depth, 8 | 16) {
        return Err(format!("unsupported --depth value {depth}"));
    }
    if width == 0 || height == 0 {
        return Err("scan dimensions must be positive".to_owned());
    }
    Ok(ScanRequest {
        width,
        height,
        depth,
    })
}

fn render(request: &ScanRequest) -> Result<Vec<u8>, String> {
    let dynamic = match request.depth {
        16 => image::DynamicImage::ImageRgb16(render_16(request)),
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

fn inside_rect(request: &ScanRequest, x: u32, y: u32) -> bool {
    let left = request.width / 5;
    let right = request.width - request.width / 5;
    let top = request.height / 4;
    let bottom = request.height - request.height / 4;
    x >= left && x < right && y >= top && y < bottom
}
