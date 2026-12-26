use crate::PlatformError;

/// Click-through (`WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE`) topmost overlay window.
#[derive(Debug)]
pub struct OverlayWindow {
    width_px: u32,
    height_px: u32,
    #[cfg(windows)]
    hwnd: windows::Win32::Foundation::HWND,
    #[cfg(windows)]
    backing: std::cell::RefCell<Option<BackingSurface>>,
}

#[cfg(windows)]
impl OverlayWindow {
    pub fn new(width_px: u32, height_px: u32) -> Result<Self, PlatformError> {
        use std::mem::size_of;
        use windows::core::w;
        use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, RegisterClassExW, WNDCLASSEXW, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        };

        unsafe extern "system" fn overlay_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            if msg == windows::Win32::UI::WindowsAndMessaging::WM_DISPLAYCHANGE {
                crate::refresh::display_changed();
            }
            // SAFETY: Default window procedure safely handles all standard messages.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        // SAFETY: Passing `None` returns the current module instance handle.
        let hmodule = unsafe { GetModuleHandleW(None) }
            .map_err(|err| PlatformError::Win32(format!("GetModuleHandleW failed: {err}")))?;
        let hinstance = HINSTANCE(hmodule.0);
        let class_name = w!("FilideFluctusOverlayClass");

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance,
            lpszClassName: class_name,
            ..Default::default()
        };

        // SAFETY: `wc` is fully initialized with a static null-terminated class name.
        let _ = unsafe { RegisterClassExW(&wc) };

        let ex_style =
            WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;

        // SAFETY: Creating a popup layered click-through window owned by this process.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class_name,
                w!("Filide Fluctus Overlay"),
                WS_POPUP,
                0,
                0,
                width_px as i32,
                height_px as i32,
                None,
                None,
                hinstance,
                None,
            )
        }
        .map_err(|err| PlatformError::Win32(format!("CreateWindowExW failed: {err}")))?;

        Ok(Self {
            width_px,
            height_px,
            hwnd,
            backing: Default::default(),
        })
    }

    pub fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width_px, self.height_px)
    }

    pub fn show(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        // SAFETY: `self.hwnd` is valid and owned by this struct.
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
    }

    pub fn hide(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        // SAFETY: `self.hwnd` is valid and owned by this struct.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    pub fn reposition(&self, x: i32, y: i32) -> Result<(), PlatformError> {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE,
        };
        // SAFETY: Moves the overlay without activating it or changing its dimensions.
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE,
            )
        }
        .map_err(|err| PlatformError::Win32(format!("SetWindowPos failed: {err}")))
    }

    pub fn ensure_topmost(&self) -> Result<(), PlatformError> {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        // SAFETY: Re-asserts topmost z-order without moving, resizing, or activating.
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )
        }
        .map_err(|err| PlatformError::Win32(format!("SetWindowPos(TOPMOST) failed: {err}")))
    }

    /// Presents a premultiplied RGBA pixel buffer with per-pixel alpha via `UpdateLayeredWindow`.
    /// Note: Windows DIB expects BGRA byte order, so R/B channels are swapped during copy.
    pub fn present_rgba_premultiplied(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
        dst_x: i32,
        dst_y: i32,
    ) -> Result<(), PlatformError> {
        self.present_frame_at(width, height, pixels, || (dst_x, dst_y))
    }

    /// Present a cursor-centred frame. Read the live screen point after rendering and DIB
    /// conversion, immediately before UpdateLayeredWindow. Never substitute (0, 0) on failure.
    pub fn present_cursor_frame(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
        sampled_hotspot: (i32, i32),
    ) -> Result<(), PlatformError> {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        self.present_frame_at(width, height, pixels, || {
            let mut pt = POINT::default();
            // SAFETY: writable POINT; this process is per-monitor DPI-aware.
            let live = unsafe { GetCursorPos(&mut pt) }.ok().map(|_| (pt.x, pt.y));
            cursor_origin(live, sampled_hotspot, width, height)
        })
    }

    fn present_frame_at(
        &self,
        width: u32,
        height: u32,
        pixels: &[u8],
        origin: impl FnOnce() -> (i32, i32),
    ) -> Result<(), PlatformError> {
        use windows::Win32::Foundation::{POINT, SIZE};
        use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, HDC};
        use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

        let expected = (width as usize).checked_mul(height as usize).and_then(|n|n.checked_mul(4));
        if width == 0 || height == 0 || expected.is_none() || pixels.len() < expected.unwrap_or(usize::MAX) {
            return Err(PlatformError::Win32("invalid pixel buffer dimensions".into()));
        }
        // The omitted area is exactly transparent. Its removal cannot change any displayed pixel.
        // The Win32 destination below offsets the cropped image to its original physical position.
        let (x,y,w,h)=alpha_bounds(width,height,pixels);
        let mut backing=self.backing.borrow_mut();
        let bytes=backing.as_ref().map(|b|(b.width,b.height));
        if !bytes.is_some_and(|(bw,bh)|bw>=w && bh>=h) {
            let (old_w,old_h)=bytes.unwrap_or((0,0));
            *backing=Some(BackingSurface::new(w.max(old_w),h.max(old_h))?);
        }
        let b=backing.as_mut().expect("allocated DIB");
        // DIB is BGRA; copy only the rows and columns actually submitted, including transparent
        // holes inside the crop. Surface capacity may exceed the current cropped image dimensions.
        let dst=unsafe { std::slice::from_raw_parts_mut(b.bits, b.width as usize*b.height as usize*4) };
        for row in 0..h as usize {
            let at=((y as usize+row)*width as usize+x as usize)*4;
            let to=row*b.width as usize*4;
            for (d,s) in dst[to..to+w as usize*4].chunks_exact_mut(4).zip(pixels[at..at+w as usize*4].chunks_exact(4)) {
                d.copy_from_slice(&[s[2],s[1],s[0],s[3]]);
            }
        }
        let src_pt = POINT { x:0,y:0 };
        let size = SIZE { cx:w as i32, cy:h as i32 };
        let blend=BLENDFUNCTION { BlendOp:AC_SRC_OVER as u8, BlendFlags:0, SourceConstantAlpha:255,AlphaFormat:AC_SRC_ALPHA as u8 };
        let (dst_x,dst_y)=origin();
        let dst_pt=POINT { x:dst_x+x as i32,y:dst_y+y as i32 };
        // Null destination DC uses the default screen palette; per-pixel alpha is provided by b.dc.
        let result=unsafe {
            UpdateLayeredWindow(self.hwnd,HDC::default(),Some(&dst_pt),Some(&size),b.dc,Some(&src_pt),
                windows::Win32::Foundation::COLORREF(0),Some(&blend),ULW_ALPHA)
        };
        result.map_err(|err| PlatformError::Win32(format!("UpdateLayeredWindow failed: {err}")))
    }
}

// Reuse owned GDI resources across frames; never accumulate one HBITMAP per frame.
#[cfg(windows)]
#[derive(Debug)]
struct BackingSurface {
    dc: windows::Win32::Graphics::Gdi::HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    old: windows::Win32::Graphics::Gdi::HGDIOBJ,
    bits: *mut u8,
    width:u32,
    height:u32,
}

#[cfg(windows)]
impl BackingSurface {
    fn new(width:u32,height:u32)->Result<Self,PlatformError>{
        use windows::Win32::Graphics::Gdi::*;
        // Round up to reduce allocation churn as the animated shape grows by a few pixels.
        let width=width.div_ceil(16)*16;
        let height=height.div_ceil(16)*16;
        let screen=unsafe {GetDC(None)};
        let dc=unsafe {CreateCompatibleDC(screen)};
        if dc.is_invalid() {
            unsafe {ReleaseDC(None,screen);}
            return Err(PlatformError::Win32("CreateCompatibleDC failed".into()));
        }
        let bmi=BITMAPINFO { bmiHeader: BITMAPINFOHEADER {
            biSize:std::mem::size_of::<BITMAPINFOHEADER>() as u32,biWidth:width as i32,
            biHeight:-(height as i32),biPlanes:1,biBitCount:32,biCompression:BI_RGB.0,..Default::default()
        },..Default::default() };
        let mut bits=std::ptr::null_mut();
        let bitmap=unsafe {CreateDIBSection(dc,&bmi,DIB_RGB_COLORS,&mut bits,None,0)};
        unsafe {ReleaseDC(None,screen);}
        let bitmap=bitmap.map_err(|e| {
            unsafe {let _=DeleteDC(dc);}
            PlatformError::Win32(format!("CreateDIBSection failed: {e}"))
        })?;
        let old=unsafe {SelectObject(dc,bitmap)};
        if bits.is_null() || old.is_invalid() {
            unsafe {let _=DeleteDC(dc);let _=DeleteObject(bitmap);}
            return Err(PlatformError::Win32("DIB surface unavailable".into()));
        }
        Ok(Self{dc,bitmap,old,bits:bits.cast(),width,height})
    }
}

#[cfg(windows)]
impl Drop for BackingSurface{
    fn drop(&mut self) {
        use windows::Win32::Graphics::Gdi::*;
        unsafe {let _=SelectObject(self.dc,self.old);let _=DeleteObject(self.bitmap);let _=DeleteDC(self.dc);}
    }
}

/// Skip all-zero-alpha blocks without visiting every alpha byte. The mask works on any
/// little or big endian host because we explicitly read little-endian words.
#[cfg(any(windows,test))]
fn has_alpha(block:&[u8])->bool {
    let b: [u8;16] = block.try_into().expect("16-byte block");
    u128::from_le_bytes(b) & 0xff000000_ff000000_ff000000_ff000000 != 0
}

#[cfg(any(windows,test))]
fn row_bounds(row:&[u8])->Option<(u32,u32)> {
    let mut blocks=row.chunks_exact(16);
    let tail=blocks.remainder();
    let first=blocks.clone().position(has_alpha)
        .and_then(|b|row[b*16..b*16+16].chunks_exact(4).position(|p|p[3]!=0).map(|i|b*4+i))
        .or_else(||tail.chunks_exact(4).position(|p|p[3]!=0).map(|i|row.len()/16*4+i))?;
    let last=tail.chunks_exact(4).rposition(|p|p[3]!=0).map(|i|row.len()/16*4+i)
        .or_else(||blocks.rposition(has_alpha).and_then(|b|row[b*16..b*16+16].chunks_exact(4).rposition(|p|p[3]!=0).map(|i|b*4+i)))?;
    Some((first as u32,last as u32))
}

/// Return the exact bounding rectangle of nonzero alpha, or a single transparent pixel.
/// The input is validated before calling. Full opaque/large custom packs remain supported.
#[cfg(any(windows,test))]
fn alpha_bounds(width:u32,height:u32,pixels:&[u8])->(u32,u32,u32,u32){
    let (mut left,mut top,mut right,mut bottom)=(width,height,0,0);
    for (y,row) in pixels.chunks_exact(width as usize*4).take(height as usize).enumerate() {
        if let Some((first,last))=row_bounds(row) {
            left=left.min(first);right=right.max(last+1);top=top.min(y as u32);bottom=y as u32+1;
        }
    }
    if bottom==0 { (0,0,1,1) } else { (left,top,right-left,bottom-top) }
}

#[cfg(windows)]
impl Drop for OverlayWindow {
    fn drop(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        if !self.hwnd.0.is_null() {
            // SAFETY: We exclusively own `self.hwnd` and destroy it once on drop.
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

#[cfg(not(windows))]
impl OverlayWindow {
    pub fn new(width_px: u32, height_px: u32) -> Result<Self, PlatformError> {
        Ok(Self {
            width_px,
            height_px,
        })
    }

    pub fn hwnd_raw(&self) -> isize {
        0
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width_px, self.height_px)
    }

    pub fn show(&self) {}

    pub fn hide(&self) {}

    pub fn reposition(&self, _x: i32, _y: i32) -> Result<(), PlatformError> {
        Ok(())
    }

    pub fn ensure_topmost(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    pub fn present_cursor_frame(
        &self,
        _width: u32,
        _height: u32,
        _pixels: &[u8],
        _sampled_hotspot: (i32, i32),
    ) -> Result<(), PlatformError> {
        Ok(())
    }

    pub fn present_rgba_premultiplied(
        &self,
        _width: u32,
        _height: u32,
        _pixels: &[u8],
        _dst_x: i32,
        _dst_y: i32,
    ) -> Result<(), PlatformError> {
        Ok(())
    }
}

/// Pumps pending Win32 messages on the calling thread without blocking.
/// Returns `false` if `WM_QUIT` was received.
#[cfg(windows)]
pub fn pump_messages() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT,
    };

    let mut msg = MSG::default();
    // SAFETY: Standard non-blocking Win32 message pump on the UI/tray owner thread.
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        if msg.message == WM_QUIT {
            return false;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}

#[cfg(not(windows))]
pub fn pump_messages() -> bool {
    true
}

#[cfg(any(windows, test))]
fn cursor_origin(live: Option<(i32, i32)>, sampled: (i32, i32), width: u32, height: u32) -> (i32, i32) {
    let (x, y) = live.unwrap_or(sampled);
    (x - width as i32 / 2, y - height as i32 / 2)
}

#[cfg(test)]
mod tests {
    use super::{cursor_origin,alpha_bounds};
    #[test]
    fn alpha_block_scanner_matches_reference_for_all_tail_sizes() {
        for width in 1usize..38 {
            for height in 1usize..8 {
                let mut rgba=vec![0; width*height*4];
                for i in 0..width*height {
                    if (i*43+width*7)%23==0 { rgba[i*4+3]=1; }
                }
                let bounds=alpha_bounds(width as u32,height as u32,&rgba);
                let mut nonzero=Vec::new();
                for i in 0..width*height {
                    if rgba[i*4+3]!=0 { nonzero.push((i%width,i/width)); }
                }
                let expected=if nonzero.is_empty(){(0,0,1,1)}else{
                    let l=nonzero.iter().map(|p|p.0).min().unwrap();
                    let r=nonzero.iter().map(|p|p.0).max().unwrap();
                    let t=nonzero.iter().map(|p|p.1).min().unwrap();
                    let b=nonzero.iter().map(|p|p.1).max().unwrap();
                    (l as u32,t as u32,(r-l+1) as u32,(b-t+1) as u32)
                };
                assert_eq!(bounds,expected);
            }
        }
    }
    #[test]
    fn transparent_crop_keeps_every_visible_pixel() {
        let mut rgba=vec![0u8;12*10*4];
        assert_eq!(alpha_bounds(12,10,&rgba),(0,0,1,1));
        for (x,y) in [(2,3),(8,5),(5,7)] {rgba[(y*12+x)*4+3]=1;}
        assert_eq!(alpha_bounds(12,10,&rgba),(2,3,7,5));
        rgba[0]=1; // alpha 0, harmless
        assert_eq!(alpha_bounds(12,10,&rgba),(2,3,7,5));
        rgba[12*10*4-1]=1;
        assert_eq!(alpha_bounds(12,10,&rgba),(2,3,10,7));
    }


    #[test]
    fn presentation_follows_latest_hotspot_including_negative_monitor_coordinates() {
        let old = (800, 400);
        assert_eq!(cursor_origin(Some((-120, 30)), old, 256, 192), (-248, -66));
        assert_eq!(cursor_origin(None, old, 256, 192), (672, 304));
    }
}
