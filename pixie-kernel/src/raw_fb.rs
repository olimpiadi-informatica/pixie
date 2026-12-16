use spin::Mutex;

use crate::boot_info::{BootInfo, FbPixelFormat, FramebufferInfo, MAX_FRAMEBUFFERS};
use crate::font::{FONT_HEIGHT as CHAR_HEIGHT, FONT_WIDTH as CHAR_WIDTH, get_glyph};

pub const COLOR_DARK_BLUE: u32 = 0x0000_0040;
pub const COLOR_WHITE: u32 = 0x00FF_FFFF;
pub const COLOR_YELLOW: u32 = 0x00FF_FF55;
pub const COLOR_GREEN: u32 = 0x0055_FF55;
pub const COLOR_CYAN: u32 = 0x0055_FFFF;
pub const COLOR_RED: u32 = 0x00FF_5555;

struct RawFbState {
    fbs: [FramebufferInfo; MAX_FRAMEBUFFERS],
    fb_count: usize,
    cols: usize,
    rows: usize,
    col: usize,
    row: usize,
}

unsafe impl Send for RawFbState {}

static RAW_FB: Mutex<Option<RawFbState>> = Mutex::new(None);

fn pack_color(rgb: u32, format: FbPixelFormat) -> u32 {
    match format {
        FbPixelFormat::Bgr => rgb,
        FbPixelFormat::Rgb => {
            let r = (rgb >> 16) & 0xFF;
            let g = (rgb >> 8) & 0xFF;
            let b = rgb & 0xFF;
            (b << 16) | (g << 8) | r
        }
    }
}

impl RawFbState {
    fn clear(&mut self, bg_rgb: u32) {
        for fb in &self.fbs[..self.fb_count] {
            if !fb.is_valid() {
                continue;
            }
            let base = fb.base as *mut u32;
            let width = fb.width as usize;
            let height = fb.height as usize;
            let stride = fb.stride as usize;
            let pixel = pack_color(bg_rgb, fb.pixel_format);
            for y in 0..height {
                for x in 0..width {
                    unsafe {
                        base.add(y * stride + x).write_volatile(pixel);
                    }
                }
            }
        }
        self.col = 0;
        self.row = 0;
    }

    fn draw_char(&mut self, c: char, fg_rgb: u32, bg_rgb: u32) {
        if self.fb_count == 0 {
            return;
        }
        if c == '\n' {
            self.col = 0;
            self.row += 1;
            if self.row >= self.rows {
                self.row = 0;
            }
            return;
        }
        if c == '\r' {
            self.col = 0;
            return;
        }

        if self.col >= self.cols {
            self.col = 0;
            self.row += 1;
            if self.row >= self.rows {
                self.row = 0;
            }
        }

        let glyph = get_glyph(c);
        let base_x = self.col * CHAR_WIDTH;
        let base_y = self.row * CHAR_HEIGHT;

        for fb in &self.fbs[..self.fb_count] {
            if !fb.is_valid() {
                continue;
            }
            let base = fb.base as *mut u32;
            let width = fb.width as usize;
            let height = fb.height as usize;
            let stride = fb.stride as usize;
            let fg = pack_color(fg_rgb, fb.pixel_format);
            let bg = pack_color(bg_rgb, fb.pixel_format);

            for (dy, &row_bits) in glyph.iter().enumerate() {
                let py = base_y + dy;
                if py >= height {
                    break;
                }
                for dx in 0..CHAR_WIDTH {
                    let px = base_x + dx;
                    if px >= width {
                        break;
                    }
                    let bit = (row_bits >> (7 - dx)) & 1;
                    let color = if bit != 0 { fg } else { bg };
                    unsafe {
                        base.add(py * stride + px).write_volatile(color);
                    }
                }
            }
        }

        self.col += 1;
    }

    fn write_str(&mut self, s: &str, fg_rgb: u32, bg_rgb: u32) {
        for c in s.chars() {
            self.draw_char(c, fg_rgb, bg_rgb);
        }
    }
}

pub fn init(boot_info: &BootInfo) {
    let mut fbs = [FramebufferInfo::empty(); MAX_FRAMEBUFFERS];
    let mut fb_count = 0usize;
    for &fb in boot_info.framebuffers() {
        if fb.is_valid() && fb_count < MAX_FRAMEBUFFERS {
            fbs[fb_count] = fb;
            fb_count += 1;
        }
    }
    if fb_count == 0 {
        return;
    }
    let (width, height) = boot_info.logical_resolution();
    let cols = ((width as usize) / CHAR_WIDTH).max(1);
    let rows = ((height as usize) / CHAR_HEIGHT).max(1);
    let mut state = RawFbState {
        fbs,
        fb_count,
        cols,
        rows,
        col: 0,
        row: 0,
    };
    state.clear(COLOR_DARK_BLUE);
    state.write_str(
        "Pixie OS Kernel: Exited UEFI Boot Services\n",
        COLOR_YELLOW,
        COLOR_DARK_BLUE,
    );
    *RAW_FB.lock() = Some(state);
}

pub fn clear_screen(bg: u32) {
    if let Some(fb) = RAW_FB.lock().as_mut() {
        fb.clear(bg);
    }
}

pub fn try_clear_screen(bg: u32) {
    if let Some(mut guard) = RAW_FB.try_lock()
        && let Some(fb) = guard.as_mut()
    {
        fb.clear(bg);
    }
}

pub fn print(s: &str, fg: u32, bg: u32) {
    if let Some(fb) = RAW_FB.lock().as_mut() {
        fb.write_str(s, fg, bg);
    }
}

pub fn try_print(s: &str, fg: u32, bg: u32) {
    if let Some(mut guard) = RAW_FB.try_lock()
        && let Some(fb) = guard.as_mut()
    {
        fb.write_str(s, fg, bg);
    }
}
