use crate::app::{AppBadge, SwitchAppsState};
use crate::preview::PreviewWindow;
use crate::utils::{check_error, get_moinitor_rect};

use anyhow::{Context, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
    Graphics::{
        Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, MonitorFromPoint,
            ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
            BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, MONITOR_DEFAULTTONEAREST,
        },
        GdiPlus::{
            FillModeAlternate, FontStyleBold, GdipAddPathArc, GdipCloneStringFormat,
            GdipClosePathFigure, GdipCreateBitmapFromHICON, GdipCreateBitmapFromScan0,
            GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreateFromHDC, GdipCreatePath,
            GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteFont,
            GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
            GdipDeleteStringFormat, GdipDisposeImage, GdipDrawImageRect, GdipDrawPath,
            GdipDrawString, GdipFillPath, GdipGetImageGraphicsContext, GdipGetStringFormatFlags,
            GdipMeasureString, GdipSetInterpolationMode, GdipSetPixelOffsetMode,
            GdipSetSmoothingMode, GdipSetStringFormatAlign, GdipSetStringFormatFlags,
            GdipSetStringFormatLineAlign, GdipSetTextContrast, GdipSetTextRenderingHint,
            GdipStringFormatGetGenericTypographic, GdiplusShutdown, GdiplusStartup,
            GdiplusStartupInput, GpBitmap, GpBrush, GpFont, GpFontFamily, GpGraphics, GpImage,
            GpPath, GpPen, GpSolidFill, GpStringFormat, InterpolationModeHighQualityBicubic,
            PixelOffsetModeHighQuality, RectF, SmoothingModeAntiAlias, StringAlignmentCenter,
            StringFormatFlagsNoWrap, TextRenderingHintAntiAliasGridFit, UnitPixel,
        },
    },
    UI::{
        HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::SetFocus,
        WindowsAndMessaging::{
            GetCursorPos, ShowWindow, UpdateLayeredWindow, SW_HIDE, SW_SHOW, ULW_ALPHA,
        },
    },
};

pub const MAX_ICONS_PER_ROW: i32 = 6;
pub const ICON_SIZE_BASE: i32 = 64;
pub const WINDOW_BORDER_SIZE_BASE: i32 = 8;
pub const ICON_BORDER_SIZE_BASE: i32 = 12;
pub const ITEM_GAP_BASE: i32 = 12;

/// GDI+ `PixelFormat32bppPARGB` (`11 | (32 << 8) | PixelFormatGDI | PixelFormatAlpha | PixelFormatPAlpha`).
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;

/// iOS dark-mode translucent pill color coding (ARGB).
/// Returns `(fill_argb, border_argb, border_width)`.
const fn pill_style(selected: bool) -> (u32, u32, f32) {
    if selected {
        // Elevated dark translucent pill with a crisp bright rim
        (0xEB38383C, 0xC8FFFFFF, 2.0)
    } else {
        // Very dark iOS-style translucent pill with a subtle glass edge
        (0xC81C1C1E, 0x38FFFFFF, 1.0)
    }
}

/// iOS-style notification badge color coding (ARGB).
/// Returns `(fill_argb, ring_argb, text_argb)`.
const fn badge_style() -> (u32, u32, u32) {
    (0xF2FF3B30, 0xCC1C1C1E, 0xFFFFFFFF)
}

// GDI+ Antialiasing Painter
pub struct GdiAAPainter {
    token: usize,
    hwnd: HWND,
    hdc_screen: HDC,
    show: bool,
    preview: PreviewWindow,
}

impl GdiAAPainter {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let startup_input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token: usize = 0;
        check_error(|| unsafe { GdiplusStartup(&mut token, &startup_input, std::ptr::null_mut()) })
            .context("Failed to initialize GDI+")?;

        let hdc_screen = unsafe { GetDC(Some(hwnd)) };
        let preview = PreviewWindow::new(hwnd)?;

        Ok(Self {
            token,
            hwnd,
            hdc_screen,
            show: false,
            preview,
        })
    }

    pub fn paint(&mut self, state: &SwitchAppsState) {
        let dpi_scale = get_dpi_scale(self.hwnd);
        let icon_size_max = (ICON_SIZE_BASE as f64 * dpi_scale) as i32;
        let border_size = (WINDOW_BORDER_SIZE_BASE as f64 * dpi_scale) as i32;
        let icon_border = (ICON_BORDER_SIZE_BASE as f64 * dpi_scale) as i32;
        let item_gap = (ITEM_GAP_BASE as f64 * dpi_scale) as i32;

        let coord = Coordinate::new(
            state.apps.len() as i32,
            icon_size_max,
            border_size,
            icon_border,
            item_gap,
            dpi_scale,
        );

        let corner_diameter = ((coord.item_size as f32) * 0.42).max(8.0);
        let hwnd = self.hwnd;
        let hdc_screen = self.hdc_screen;

        unsafe {
            let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
            let (bitmap_mem, bits) = match create_transparent_dib(hdc_mem, coord.width, coord.height)
            {
                Some(dib) => dib,
                None => {
                    let _ = DeleteDC(hdc_mem);
                    return;
                }
            };
            let prev_obj = SelectObject(hdc_mem, bitmap_mem.into());

            let mut gdi_bitmap_ptr: *mut GpBitmap = std::ptr::null_mut();
            let mut graphics_ptr: *mut GpGraphics = std::ptr::null_mut();
            if !bits.is_null() {
                let bmp_status = GdipCreateBitmapFromScan0(
                    coord.width,
                    coord.height,
                    coord.width * 4,
                    PIXEL_FORMAT_32BPP_PARGB,
                    Some(bits as *const u8),
                    &mut gdi_bitmap_ptr,
                );
                if bmp_status.0 == 0 && !gdi_bitmap_ptr.is_null() {
                    let gfx_status = GdipGetImageGraphicsContext(
                        gdi_bitmap_ptr as *mut GpImage,
                        &mut graphics_ptr,
                    );
                    if gfx_status.0 != 0 || graphics_ptr.is_null() {
                        GdipDisposeImage(gdi_bitmap_ptr as *mut GpImage);
                        gdi_bitmap_ptr = std::ptr::null_mut();
                        graphics_ptr = std::ptr::null_mut();
                    }
                }
            }
            if graphics_ptr.is_null() {
                GdipCreateFromHDC(hdc_mem, &mut graphics_ptr);
            }

            GdipSetSmoothingMode(graphics_ptr, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(graphics_ptr, PixelOffsetModeHighQuality);
            GdipSetInterpolationMode(graphics_ptr, InterpolationModeHighQualityBicubic);
            GdipSetTextRenderingHint(graphics_ptr, TextRenderingHintAntiAliasGridFit);
            // GDI+ defaults TextContrast to 4 (gamma 1.4), which is tuned for dark text
            // on light surfaces and washes out small white glyphs on red/dark badges.
            GdipSetTextContrast(graphics_ptr, 0);

            for (i, (icon, _, badge)) in state.apps.iter().enumerate() {
                let (cx, cy) = coord.cell_origin(i as i32, border_size);
                let selected = i == state.index;
                let (fill_argb, border_argb, border_width) = pill_style(selected);

                draw_pill(
                    graphics_ptr,
                    cx as f32,
                    cy as f32,
                    coord.item_size as f32,
                    coord.item_size as f32,
                    corner_diameter,
                    fill_argb,
                    border_argb,
                    border_width * dpi_scale as f32,
                );

                let mut icon_bitmap_ptr: *mut GpBitmap = std::ptr::null_mut();
                let status = GdipCreateBitmapFromHICON(*icon, &mut icon_bitmap_ptr);
                if status.0 == 0 && !icon_bitmap_ptr.is_null() {
                    let image_ptr = icon_bitmap_ptr as *mut GpImage;
                    let ix = (cx + icon_border) as f32;
                    let iy = (cy + icon_border) as f32;
                    GdipDrawImageRect(
                        graphics_ptr,
                        image_ptr,
                        ix,
                        iy,
                        coord.icon_size as f32,
                        coord.icon_size as f32,
                    );
                    GdipDisposeImage(image_ptr);
                }

                if let Some(badge) = badge {
                    draw_badge(
                        graphics_ptr,
                        cx as f32,
                        cy as f32,
                        coord.item_size as f32,
                        badge,
                        dpi_scale as f32,
                    );
                }
            }

            GdipDeleteGraphics(graphics_ptr);
            if !gdi_bitmap_ptr.is_null() {
                GdipDisposeImage(gdi_bitmap_ptr as *mut GpImage);
            }

            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as _,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as _,
                ..Default::default()
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                Some(hdc_screen),
                Some(&POINT {
                    x: coord.x,
                    y: coord.y,
                }),
                Some(&SIZE {
                    cx: coord.width,
                    cy: coord.height,
                }),
                Some(hdc_mem),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );

            SelectObject(hdc_mem, prev_obj);
            let _ = DeleteObject(bitmap_mem.into());
            let _ = DeleteDC(hdc_mem);
        }

        if !self.show {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = SetFocus(Some(self.hwnd));
            }
            self.show = true;
        }

        if let Some((_, target_hwnd, _)) = state.apps.get(state.index) {
            self.preview
                .show(*target_hwnd, coord.monitor_rect, coord.y, dpi_scale);
        } else {
            self.preview.hide();
        }
    }

    pub fn unpaint(&mut self, _state: SwitchAppsState) {
        self.preview.hide();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.show = false;
    }

    pub fn find_clicked_app_index(&self, state: &SwitchAppsState) -> Option<usize> {
        let cursor_pos = unsafe {
            let mut pos = POINT::default();
            let _ = GetCursorPos(&mut pos);
            pos
        };

        let dpi_scale = get_dpi_scale(self.hwnd);
        let icon_size_max = (ICON_SIZE_BASE as f64 * dpi_scale) as i32;
        let border_size = (WINDOW_BORDER_SIZE_BASE as f64 * dpi_scale) as i32;
        let icon_border = (ICON_BORDER_SIZE_BASE as f64 * dpi_scale) as i32;
        let item_gap = (ITEM_GAP_BASE as f64 * dpi_scale) as i32;

        let coord = Coordinate::new(
            state.apps.len() as i32,
            icon_size_max,
            border_size,
            icon_border,
            item_gap,
            dpi_scale,
        );

        let xpos = cursor_pos.x - coord.x;
        let ypos = cursor_pos.y - coord.y;

        for (i, _) in state.apps.iter().enumerate() {
            let (cx, cy) = coord.cell_origin(i as i32, border_size);
            if xpos >= cx
                && xpos < cx + coord.item_size
                && ypos >= cy
                && ypos < cy + coord.item_size
            {
                return Some(i);
            }
        }
        None
    }
}

impl Drop for GdiAAPainter {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(Some(self.hwnd), self.hdc_screen);
            GdiplusShutdown(self.token);
        }
    }
}

unsafe fn create_transparent_dib(hdc: HDC, width: i32, height: i32) -> Option<(HBITMAP, *mut u8)> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hbitmap = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    if !bits.is_null() && width > 0 && height > 0 {
        std::ptr::write_bytes(bits as *mut u8, 0, (width * height * 4) as usize);
    }
    Some((hbitmap, bits as *mut u8))
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_pill(
    graphics_ptr: *mut GpGraphics,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    corner_diameter: f32,
    fill_argb: u32,
    border_argb: u32,
    border_width: f32,
) {
    let inset = border_width * 0.5;
    let left = x + inset;
    let top = y + inset;
    let right = x + width - inset;
    let bottom = y + height - inset;
    let d = corner_diameter.min(right - left).min(bottom - top);

    let mut path_ptr: *mut GpPath = std::ptr::null_mut();
    GdipCreatePath(FillModeAlternate, &mut path_ptr);
    GdipAddPathArc(path_ptr, left, top, d, d, 180.0, 90.0);
    GdipAddPathArc(path_ptr, right - d, top, d, d, 270.0, 90.0);
    GdipAddPathArc(path_ptr, right - d, bottom - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path_ptr, left, bottom - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path_ptr);

    let mut solid_fill_ptr: *mut GpSolidFill = std::ptr::null_mut();
    GdipCreateSolidFill(fill_argb, &mut solid_fill_ptr);
    GdipFillPath(graphics_ptr, solid_fill_ptr as *mut GpBrush, path_ptr);
    GdipDeleteBrush(solid_fill_ptr as *mut GpBrush);

    if border_width > 0.0 {
        let mut pen_ptr: *mut GpPen = std::ptr::null_mut();
        GdipCreatePen1(border_argb, border_width, UnitPixel, &mut pen_ptr);
        GdipDrawPath(graphics_ptr, pen_ptr, path_ptr);
        GdipDeletePen(pen_ptr);
    }

    GdipDeletePath(path_ptr);
}

unsafe fn measure_text_width(
    graphics_ptr: *mut GpGraphics,
    text: &str,
    font_ptr: *mut GpFont,
    format_ptr: *mut GpStringFormat,
) -> f32 {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let layout = RectF {
        X: 0.0,
        Y: 0.0,
        Width: 1000.0,
        Height: 100.0,
    };
    let mut bound = RectF::default();
    GdipMeasureString(
        graphics_ptr,
        PCWSTR(wide.as_ptr()),
        (wide.len() - 1) as i32,
        font_ptr,
        &layout,
        format_ptr,
        &mut bound,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    );
    bound.Width
}

unsafe fn draw_badge(
    graphics_ptr: *mut GpGraphics,
    cell_x: f32,
    cell_y: f32,
    cell_size: f32,
    badge: &AppBadge,
    dpi_scale: f32,
) {
    let mut font_family_ptr: *mut GpFontFamily = std::ptr::null_mut();
    GdipCreateFontFamilyFromName(w!("Segoe UI"), std::ptr::null_mut(), &mut font_family_ptr);
    if font_family_ptr.is_null() {
        return;
    }

    let mut generic_typo_ptr: *mut GpStringFormat = std::ptr::null_mut();
    GdipStringFormatGetGenericTypographic(&mut generic_typo_ptr);
    let mut format_ptr: *mut GpStringFormat = std::ptr::null_mut();
    if !generic_typo_ptr.is_null() {
        // Note: `GdipStringFormatGetGenericTypographic` returns a GDI+-owned singleton;
        // clone it and never delete `generic_typo_ptr`.
        GdipCloneStringFormat(generic_typo_ptr, &mut format_ptr);
    }
    if format_ptr.is_null() {
        GdipDeleteFontFamily(font_family_ptr);
        return;
    }
    let mut flags: i32 = 0;
    GdipGetStringFormatFlags(format_ptr, &mut flags);
    GdipSetStringFormatFlags(format_ptr, flags | StringFormatFlagsNoWrap.0);
    GdipSetStringFormatAlign(format_ptr, StringAlignmentCenter);
    GdipSetStringFormatLineAlign(format_ptr, StringAlignmentCenter);

    let (label, font_ptr, badge_h, badge_w, bx, by) = match badge {
        AppBadge::Number(text) => {
            let badge_h = (25.0 * dpi_scale).round();
            let font_size = (15.0 * dpi_scale).round().max(11.0);
            let h_pad = (12.0 * dpi_scale).round();
            let mut font_ptr: *mut GpFont = std::ptr::null_mut();
            GdipCreateFont(
                font_family_ptr,
                font_size,
                FontStyleBold.0,
                UnitPixel,
                &mut font_ptr,
            );
            if font_ptr.is_null() {
                GdipDeleteStringFormat(format_ptr);
                GdipDeleteFontFamily(font_family_ptr);
                return;
            }
            let measured_w = measure_text_width(graphics_ptr, text, font_ptr, format_ptr);

            let badge_w = (measured_w + h_pad).ceil().max(badge_h);
            let overhang = (4.0 * dpi_scale).round();
            let bx = (cell_x + cell_size - badge_w + overhang).round();
            let by = (cell_y - overhang).round();
            (text.clone(), font_ptr, badge_h, badge_w, bx, by)
        }
        AppBadge::Text(raw_label) => {
            let badge_h = (21.0 * dpi_scale).round();
            let font_size = (12.0 * dpi_scale).round().max(10.0);
            let max_badge_w = (cell_size + 4.0 * dpi_scale).round();
            let h_pad = (12.0 * dpi_scale).round();

            let mut font_ptr: *mut GpFont = std::ptr::null_mut();
            GdipCreateFont(
                font_family_ptr,
                font_size,
                FontStyleBold.0,
                UnitPixel,
                &mut font_ptr,
            );
            if font_ptr.is_null() {
                GdipDeleteStringFormat(format_ptr);
                GdipDeleteFontFamily(font_family_ptr);
                return;
            }

            let mut display = raw_label.clone();
            let mut measured_w = measure_text_width(graphics_ptr, &display, font_ptr, format_ptr);
            if measured_w + h_pad > max_badge_w {
                let mut chars: Vec<char> = raw_label.chars().collect();
                while chars.len() > 1 {
                    chars.pop();
                    display = format!("{}…", chars.iter().collect::<String>().trim_end());
                    measured_w = measure_text_width(graphics_ptr, &display, font_ptr, format_ptr);
                    if measured_w + h_pad <= max_badge_w {
                        break;
                    }
                }
            }

            let badge_w = (measured_w + h_pad).ceil().max(badge_h).min(max_badge_w);
            let overhang = (4.0 * dpi_scale).round();
            let bx = (cell_x + cell_size - badge_w + overhang)
                .max((cell_x - 2.0 * dpi_scale).round())
                .round();
            let by = (cell_y - overhang).round();
            (display, font_ptr, badge_h, badge_w, bx, by)
        }
    };

    let (fill_argb, ring_argb, text_argb) = badge_style();
    draw_pill(
        graphics_ptr,
        bx,
        by,
        badge_w,
        badge_h,
        badge_h,
        fill_argb,
        ring_argb,
        1.3 * dpi_scale,
    );

    let mut text_brush_ptr: *mut GpSolidFill = std::ptr::null_mut();
    GdipCreateSolidFill(text_argb, &mut text_brush_ptr);

    let wide: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
    let layout = RectF {
        X: bx,
        Y: by,
        Width: badge_w,
        Height: badge_h,
    };
    GdipDrawString(
        graphics_ptr,
        PCWSTR(wide.as_ptr()),
        (wide.len() - 1) as i32,
        font_ptr,
        &layout,
        format_ptr,
        text_brush_ptr as *const GpBrush,
    );

    GdipDeleteBrush(text_brush_ptr as *mut GpBrush);
    GdipDeleteStringFormat(format_ptr);
    GdipDeleteFont(font_ptr);
    GdipDeleteFontFamily(font_family_ptr);
}

fn get_dpi_scale(hwnd: HWND) -> f64 {
    unsafe {
        let mut cursor = POINT::default();
        if GetCursorPos(&mut cursor).is_ok() {
            let hmonitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            if !hmonitor.is_invalid() {
                let mut dpi_x: u32 = 0;
                let mut dpi_y: u32 = 0;
                if GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                    && dpi_x > 0
                {
                    return dpi_x as f64 / 96.0;
                }
            }
        }
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            1.0
        } else {
            dpi as f64 / 96.0
        }
    }
}

struct Coordinate {
    monitor_rect: RECT,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    icon_size: i32,
    item_size: i32,
    item_gap: i32,
}

impl Coordinate {
    fn new(
        num_apps: i32,
        icon_size_max: i32,
        border_size: i32,
        icon_border: i32,
        item_gap: i32,
        dpi_scale: f64,
    ) -> Self {
        let monitor_rect = get_moinitor_rect();
        let monitor_width = monitor_rect.right - monitor_rect.left;
        let monitor_height = monitor_rect.bottom - monitor_rect.top;

        let cols = num_apps.clamp(1, MAX_ICONS_PER_ROW);
        let rows = (num_apps.max(1) + MAX_ICONS_PER_ROW - 1) / MAX_ICONS_PER_ROW;

        let max_w_icon =
            (monitor_width - 2 * border_size - (cols - 1) * item_gap) / cols - icon_border * 2;
        let max_h_icon =
            (monitor_height - 2 * border_size - (rows - 1) * item_gap) / rows - icon_border * 2;
        let icon_size = max_w_icon.min(max_h_icon).min(icon_size_max).max(16);

        let item_size = icon_size + icon_border * 2;
        let width = cols * item_size + (cols - 1) * item_gap + border_size * 2;
        let height = rows * item_size + (rows - 1) * item_gap + border_size * 2;
        let x = monitor_rect.left + (monitor_width - width) / 2;

        let centered_y = monitor_rect.top + (monitor_height - height) / 2;
        let top_margin = (16.0 * dpi_scale).round() as i32;
        let min_y = monitor_rect.top
            + top_margin
            + PreviewWindow::max_reserved_height(monitor_height, dpi_scale);
        let max_y = (monitor_rect.bottom - top_margin - height).max(monitor_rect.top);
        let y = centered_y.max(min_y).min(max_y);

        Self {
            monitor_rect,
            x,
            y,
            width,
            height,
            icon_size,
            item_size,
            item_gap,
        }
    }

    fn cell_origin(&self, index: i32, border_size: i32) -> (i32, i32) {
        let col = index % MAX_ICONS_PER_ROW;
        let row = index / MAX_ICONS_PER_ROW;
        let stride = self.item_size + self.item_gap;
        (border_size + col * stride, border_size + row * stride)
    }
}
