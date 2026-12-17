//! Pictures from a phone: its camera as this PC's webcam, its screen in
//! Orbit's window.
use image::codecs::jpeg::JpegDecoder;
use std::io::Cursor;
use windows::{
    core::w,
    Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        System::Memory::{CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE},
    },
};

pub const W: usize = 1280;
pub const H: usize = 720;

const FRAME: usize = W * H * 3 / 2;
/// Each of the three slots: a time stamp, padding, then the picture.
const SLOT: usize = (FRAME + 32 + 31) & !31;

/// The memory OBS Virtual Camera reads its picture from. The driver comes
/// with OBS, so programs see a normal webcam and nothing has to be installed.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Header {
    write: u32,
    read: u32,
    /// 1 starting, 2 ready, 3 stopping
    state: u32,
    offsets: [u32; 3],
    kind: u32,
    cx: u32,
    cy: u32,
    interval: u64,
    reserved: [u32; 8],
}

const FIRST: usize = (size_of::<Header>() + 31) & !31;

pub struct Webcam {
    map: HANDLE,
    at: *mut u8,
    began: std::time::Instant,
}

// The pointer is to memory only this object writes.
unsafe impl Send for Webcam {}

impl Webcam {
    pub fn open() -> Result<Self, String> {
        let installed = winreg_has_camera();
        if !installed {
            return Err("The webcam needs OBS Studio installed, for its virtual camera. The picture still shows here.".into());
        }
        let name = w!("OBSVirtualCamVideo");
        unsafe {
            if let Ok(h) = OpenFileMappingW(FILE_MAP_READ.0, false, name) {
                let _ = CloseHandle(h);
                return Err("Another program, such as PhoneCam or OBS, is already using the virtual camera. Stop it there to use this phone as the webcam. The picture still shows here.".into());
            }
            let size = FIRST + SLOT * 3;
            let map = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size as u32, name).map_err(|e| e.message())?;
            let at = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, 0).Value as *mut u8;
            if at.is_null() {
                let _ = CloseHandle(map);
                return Err("Windows refused the virtual camera".into());
            }
            let h = Header {
                state: 1,
                offsets: [0, 1, 2].map(|i| (FIRST + SLOT * i) as u32),
                cx: W as u32,
                cy: H as u32,
                interval: 10_000_000 / 30,
                ..Default::default()
            };
            (at as *mut Header).write_volatile(h);
            Ok(Self { map, at, began: std::time::Instant::now() })
        }
    }

    pub fn show(&mut self, nv12: &[u8]) {
        assert_eq!(nv12.len(), FRAME);
        unsafe {
            let h = self.at as *mut Header;
            let n = (&raw const (*h).write).read_volatile().wrapping_add(1);
            (&raw mut (*h).write).write_volatile(n);
            let slot = self.at.add(FIRST + SLOT * (n % 3) as usize);
            (slot as *mut u64).write_volatile(self.began.elapsed().as_nanos() as u64);
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), slot.add(32), FRAME);
            std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
            (&raw mut (*h).read).write_volatile(n);
            (&raw mut (*h).state).write_volatile(2);
        }
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        unsafe {
            (&raw mut (*(self.at as *mut Header)).state).write_volatile(3);
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.at as _ });
            let _ = CloseHandle(self.map);
        }
    }
}

fn winreg_has_camera() -> bool {
    use windows::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CLASSES_ROOT, KEY_READ};
    let mut k = HKEY::default();
    let ok = unsafe { RegOpenKeyExW(HKEY_CLASSES_ROOT, w!("CLSID\\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}"), None, KEY_READ, &mut k) }.is_ok();
    if ok {
        let _ = unsafe { RegCloseKey(k) };
    }
    ok
}

/// Decodes a picture, turns it upright and fits it into the webcam's frame.
pub fn nv12(jpg: &[u8], turn: u8) -> Option<Vec<u8>> {
    let d = JpegDecoder::new(Cursor::new(jpg)).ok()?;
    let img = image::DynamicImage::from_decoder(d).ok()?.into_rgb8();
    Some(fit(img.as_raw(), img.width() as usize, img.height() as usize, turn))
}

fn fit(rgb: &[u8], iw: usize, ih: usize, turn: u8) -> Vec<u8> {
    let mut out = vec![16u8; W * H];
    out.resize(FRAME, 128);
    let (w, h) = if turn % 2 == 1 { (ih, iw) } else { (iw, ih) };
    if w == 0 || h == 0 {
        return out;
    }
    // The largest even size that fits, centred on black.
    let k = (W as f32 / w as f32).min(H as f32 / h as f32);
    let (dw, dh) = (((w as f32 * k) as usize).min(W) & !1, ((h as f32 * k) as usize).min(H) & !1);
    let (left, top) = (((W - dw) / 2) & !1, ((H - dh) / 2) & !1);
    let at = |x: usize, y: usize| {
        let (x, y) = (x * w / dw, y * h / dh);
        let (x, y) = match turn & 3 {
            0 => (x, y),
            1 => (y, ih - 1 - x),
            2 => (iw - 1 - x, ih - 1 - y),
            _ => (iw - 1 - y, x),
        };
        let i = (y * iw + x) * 3;
        (rgb[i] as i32, rgb[i + 1] as i32, rgb[i + 2] as i32)
    };
    for y in 0..dh {
        let row = (top + y) * W + left;
        for x in 0..dw {
            let (r, g, b) = at(x, y);
            out[row + x] = (16 + ((47 * r + 157 * g + 16 * b + 128) >> 8)) as u8;
            if x % 2 == 0 && y % 2 == 0 {
                let c = W * H + (top + y) / 2 * W + left + x;
                out[c] = (128 + ((-26 * r - 87 * g + 112 * b + 128) >> 8)) as u8;
                out[c + 1] = (128 + ((112 * r - 102 * g - 10 * b + 128) >> 8)) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_matches_obs() {
        assert_eq!(size_of::<Header>(), 80);
        assert_eq!(std::mem::offset_of!(Header, interval), 40);
        assert_eq!((FIRST, SLOT % 32), (96, 0));
    }

    #[test]
    fn pictures_are_turned_and_centred() {
        // Left half red, right half blue, then a quarter turn clockwise:
        // red goes on top.
        let (w, h) = (64, 32);
        let rgb: Vec<u8> = (0..w * h).flat_map(|i| if i % w < w / 2 { [255, 0, 0] } else { [0, 0, 255] }).collect();
        let f = fit(&rgb, w, h, 1);
        let luma = |x: usize, y: usize| f[y * W + x];
        let cr = |x: usize, y: usize| f[W * H + y / 2 * W + (x & !1) + 1];
        assert_eq!(luma(0, 0), 16, "black beside the picture");
        assert!(cr(W / 2, 40) > 200, "red on top");
        assert!(cr(W / 2, H - 40) < 130, "blue below");
        let f = fit(&rgb, w, h, 3);
        assert!(f[W * H + 20 * W + W / 2 + 1] < 130, "the other way round");
    }
}
