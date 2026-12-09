pub const FRONT_FILE: &str = "cap_front_01.tif";
pub const BACK_FILE: &str = "cap_back_01.tif";

const WIDTH: usize = 96;
const HEIGHT: usize = 128;

fn tiff_rgb(seed: u8, band: u8) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(32 + WIDTH * HEIGHT * 3);
    bytes.extend_from_slice(b"II\x2a\x00\x08\x00\x00\x00");
    bytes.extend_from_slice(&(WIDTH as u16).to_le_bytes());
    bytes.extend_from_slice(&(HEIGHT as u16).to_le_bytes());
    bytes.extend_from_slice(&[16, 16, 16, 0, 1, 0, 0, 0]);
    bytes.extend_from_slice(&seed.to_le_bytes());
    bytes.extend_from_slice(&band.to_le_bytes());
    bytes.extend_from_slice(&(WIDTH * HEIGHT * 3).to_le_bytes());
    bytes.extend_from_slice(&[0x42; 8]);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let value = ((x * 3 + y * 5 + usize::from(seed)) % 256) as u8;
            bytes.push(value.wrapping_add(band));
            bytes.push(value.rotate_left(1));
            bytes.push(value.rotate_left(2));
        }
    }
    bytes
}

pub fn front_capture() -> Vec<u8> {
    tiff_rgb(0x11, 0x00)
}

pub fn back_capture() -> Vec<u8> {
    tiff_rgb(0x22, 0x40)
}
