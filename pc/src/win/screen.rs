//! Grabs one monitor, scaled down, as JPEG.
use windows::{
    core::BOOL,
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::{DrawIconEx, GetCursorInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL},
    },
};

pub fn monitors() -> Vec<RECT> {
    extern "system" fn add(_: HMONITOR, _: HDC, r: *mut RECT, l: LPARAM) -> BOOL {
        unsafe { (*(l.0 as *mut Vec<RECT>)).push(*r) };
        true.into()
    }
    let mut v: Vec<RECT> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|r| (r.left != 0 || r.top != 0, r.left));
    v
}

pub struct Grabber {
    screen: HDC,
    mem: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    pub area: RECT,
    w: i32,
    h: i32,
    last: Vec<u8>,
}

impl Grabber {
    pub fn new(area: RECT, width: i32) -> Option<Self> {
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        let w = width.clamp(320, 2560).min(aw) & !1;
        let h = (ah as i64 * w as i64 / aw.max(1) as i64) as i32 & !1;
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(mem);
                ReleaseDC(None, screen);
                return None;
            };
            let old = SelectObject(mem, bmp.into());
            SetStretchBltMode(mem, HALFTONE);
            Some(Self { screen, mem, bmp, old, bits: bits as _, area, w, h, last: vec![] })
        }
    }

    /// None when nothing on screen changed.
    pub fn grab(&mut self, quality: u8) -> Option<Vec<u8>> {
        let (aw, ah) = (self.area.right - self.area.left, self.area.bottom - self.area.top);
        let px = unsafe {
            StretchBlt(self.mem, 0, 0, self.w, self.h, Some(self.screen), self.area.left, self.area.top, aw, ah, SRCCOPY).ok().ok()?;
            let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
            if GetCursorInfo(&mut c).is_ok() && c.flags == CURSOR_SHOWING {
                let x = (c.ptScreenPos.x - self.area.left) * self.w / aw;
                let y = (c.ptScreenPos.y - self.area.top) * self.h / ah;
                let _ = DrawIconEx(self.mem, x, y, c.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
            }
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, (self.w * self.h * 4) as usize)
        };
        if px == self.last {
            return None;
        }
        self.last.clear();
        self.last.extend_from_slice(px);
        let mut out = Vec::with_capacity(200_000);
        jpeg_encoder::Encoder::new(&mut out, quality).encode(px, self.w as u16, self.h as u16, jpeg_encoder::ColorType::Bgra).ok()?;
        Some(out)
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.mem);
            ReleaseDC(None, self.screen);
        }
    }
}
