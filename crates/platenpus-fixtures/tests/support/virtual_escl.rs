use platenpus_fixtures::escl_support::{
    CAPABILITIES, binary_response, read_request, response, text_response,
};
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;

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
                true => binary_response(&document(current_job * 16 + index), "image/tiff"),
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
