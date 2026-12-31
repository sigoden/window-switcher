use crate::app::{ListItem, ListState};
use crate::utils::{check_error, get_moinitor_rect, is_light_theme, is_win11};

use anyhow::{Context, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
    Graphics::{
        Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
            CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, FillRect, GdiFlush, GetDC,
            GetTextExtentExPointW, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode,
            SetStretchBltMode, SetTextColor, StretchBlt, AC_SRC_ALPHA, AC_SRC_OVER,
            ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CLIP_DEFAULT_PRECIS,
            DEFAULT_CHARSET, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS,
            DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FW_NORMAL, FW_SEMIBOLD, HALFTONE, HBITMAP, HDC,
            HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, SRCCOPY, TRANSPARENT,
        },
        GdiPlus::{
            FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC,
            GdipCreatePath, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics,
            GdipDeletePath, GdipFillPath, GdipFillRectangle, GdipSetPixelOffsetMode,
            GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush,
            GpGraphics, GpPath, GpSolidFill, PixelOffsetModeHalf, SmoothingModeAntiAlias,
        },
    },
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::SetFocus,
        WindowsAndMessaging::{
            DrawIconEx, GetCursorPos, ShowWindow, UpdateLayeredWindow, DI_NORMAL, HICON, SW_HIDE,
            SW_SHOW, ULW_ALPHA,
        },
    },
};

// Sizes are in pixels at 100% DPI with the default icon size.
const ICON_SIZE_BASE: f64 = 64.0;
const PANEL_PADDING: f64 = 12.0;
const PANEL_RADIUS: f64 = 20.0;
const CARD_WIDTH: f64 = 180.0;
const CARD_RADIUS: f64 = 12.0;
const CARD_GAP: f64 = 4.0;
const CARD_PADDING_TOP: f64 = 12.0;
const CARD_PADDING_BOTTOM: f64 = 10.0;
const TITLE_GAP: f64 = 8.0;
const TITLE_PADDING: f64 = 10.0;
const TITLE_FONT_SIZE: f64 = 15.0;
const TITLE_FONT_SIZE_MIN: f64 = 12.0;
const TITLE_FONT_SIZE_MAX: f64 = 20.0;
const TITLE_LINE_HEIGHT: f64 = 4.0 / 3.0;
const BADGE_HEIGHT: f64 = 20.0;
const BADGE_PADDING: f64 = 5.0;
const BADGE_FONT_SIZE: f64 = 12.0;
const BADGE_RING: f64 = 2.0;
/// Distance of the badges from the sides and the top of the icon.
const BADGE_OFFSET_X: f64 = 3.0;
const BADGE_OFFSET_Y: f64 = 5.0;
const ATTENTION_SIZE: f64 = 10.0;
const SCROLLBAR_WIDTH: f64 = 72.0;
const SCROLLBAR_HEIGHT: f64 = 3.0;
const SCROLLBAR_THUMB_WIDTH_MIN: f64 = 12.0;
const SHADOW_OFFSET: f64 = 5.0;
const SHADOW_SIGMA: f64 = 6.0;
const SHADOW_EXTENT: f64 = 18.0;

const MAX_CARDS: usize = 10;
const MINIMIZED_ICON_OPACITY: f64 = 0.65;

const SCALE_FACTOR: i32 = 6;
const SCALED_ICON_SIZE_MAX: i32 = 384;

const BLACK: u32 = 0x000000;
const WHITE: u32 = 0xffffff;

/// Colors are in 0xRRGGBB.
struct Theme {
    panel: u32,
    panel_border: (u32, f64),
    selected: (u32, f64),
    selected_border: (u32, f64),
    title: u32,
    selected_title: u32,
    badge: u32,
    badge_text: u32,
    attention: u32,
    shadow_opacity: f64,
}

const DARK_THEME: Theme = Theme {
    panel: 0x333438,
    panel_border: (WHITE, 0.16),
    selected: (BLACK, 0.55),
    selected_border: (WHITE, 0.10),
    title: 0xe3e5e8,
    selected_title: WHITE,
    badge: 0xdde1e7,
    badge_text: 0x202226,
    attention: 0xff554d,
    shadow_opacity: 0.32,
};

const LIGHT_THEME: Theme = Theme {
    panel: 0xf4f5f7,
    panel_border: (BLACK, 0.14),
    selected: (BLACK, 0.12),
    selected_border: (BLACK, 0.06),
    title: 0x34363a,
    selected_title: 0x101114,
    badge: 0x454b55,
    badge_text: WHITE,
    attention: 0xd52b25,
    shadow_opacity: 0.20,
};

// GDI Antialiasing Painter
pub struct GdiAAPainter {
    token: usize,
    hwnd: HWND,
    hdc_screen: HDC,
    icon_size: i32,
    is_win11: bool,
    show: bool,
}

impl GdiAAPainter {
    pub fn new(hwnd: HWND, icon_size: i32) -> Result<Self> {
        let startup_input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token: usize = 0;
        check_error(|| unsafe { GdiplusStartup(&mut token, &startup_input, std::ptr::null_mut()) })
            .context("Failed to initialize GDI+")?;

        let hdc_screen = unsafe { GetDC(Some(hwnd)) };

        Ok(Self {
            token,
            hwnd,
            hdc_screen,
            icon_size,
            is_win11: is_win11(),
            show: false,
        })
    }

    pub fn paint(&mut self, state: &ListState) {
        let layout = self.list_layout(state);
        let theme = if is_light_theme() {
            &LIGHT_THEME
        } else {
            &DARK_THEME
        };
        let Some(mut canvas) = Canvas::new(self.hdc_screen, layout.width, layout.height) else {
            return;
        };
        draw_list(&mut canvas, state, &layout, theme, self.is_win11);
        apply_frame(canvas.pixels(), &layout, theme);

        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as _,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as _,
            ..Default::default()
        };
        unsafe {
            let _ = UpdateLayeredWindow(
                self.hwnd,
                Some(self.hdc_screen),
                Some(&POINT {
                    x: layout.x,
                    y: layout.y,
                }),
                Some(&SIZE {
                    cx: layout.width,
                    cy: layout.height,
                }),
                Some(canvas.hdc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }

        if self.show {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetFocus(Some(self.hwnd));
        }
        self.show = true;
    }

    pub fn unpaint(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.show = false;
    }

    pub fn find_hovered_index(&self, state: &ListState) -> Option<usize> {
        self.list_layout(state).find_item(get_cursor_pos())
    }

    fn list_layout(&self, state: &ListState) -> ListLayout {
        let mut layout = ListLayout::new(
            get_moinitor_rect(),
            get_dpi_scale(self.hwnd),
            self.icon_size,
            state.items.len(),
            state.scroll_index,
        );
        if !self.is_win11 {
            layout.panel_radius = 0;
            layout.card_radius = 0;
        }
        layout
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

/// A 32-bit bitmap that can be drawn with GDI and GDI+, and accessed by pixel.
struct Canvas {
    hdc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u32,
    graphics: *mut GpGraphics,
    width: i32,
    height: i32,
}

impl Canvas {
    fn new(hdc_screen: HDC, width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        unsafe {
            let bitmap =
                CreateDIBSection(Some(hdc_screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                    .ok()?;
            let hdc = CreateCompatibleDC(Some(hdc_screen));
            let old_bitmap = SelectObject(hdc, bitmap.into());
            SetBkMode(hdc, TRANSPARENT);
            let mut graphics = std::ptr::null_mut();
            GdipCreateFromHDC(hdc, &mut graphics);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
            Some(Self {
                hdc,
                bitmap,
                old_bitmap,
                bits: bits as *mut u32,
                graphics,
                width,
                height,
            })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }

    fn fill_round_rect(&self, rect: RECT, radius: i32, color: u32) {
        let (left, top) = (rect.left as f32, rect.top as f32);
        let (right, bottom) = (rect.right as f32, rect.bottom as f32);
        // The arcs are given by their diameters.
        let size = (radius * 2).min(rect.right - rect.left) as f32;
        unsafe {
            let mut brush: *mut GpSolidFill = std::ptr::null_mut();
            GdipCreateSolidFill(0xff000000 | color, &mut brush);
            let brush = brush as *mut GpBrush;
            if radius <= 0 {
                GdipFillRectangle(self.graphics, brush, left, top, right - left, bottom - top);
            } else {
                let mut path: *mut GpPath = std::ptr::null_mut();
                GdipCreatePath(FillModeAlternate, &mut path);
                GdipAddPathArc(path, left, top, size, size, 180.0, 90.0);
                GdipAddPathArc(path, right - size, top, size, size, 270.0, 90.0);
                GdipAddPathArc(path, right - size, bottom - size, size, size, 0.0, 90.0);
                GdipAddPathArc(path, left, bottom - size, size, size, 90.0, 90.0);
                GdipClosePathFigure(path);
                GdipFillPath(self.graphics, brush, path);
                GdipDeletePath(path);
            }
            GdipDeleteBrush(brush);
        }
    }

    fn draw_text(
        &self,
        text: &[u16],
        font: &Font,
        color: u32,
        mut rect: RECT,
        format: DRAW_TEXT_FORMAT,
    ) {
        if text.is_empty() {
            return;
        }
        let mut text = text.to_vec();
        unsafe {
            let old_font = SelectObject(self.hdc, font.0.into());
            SetTextColor(self.hdc, to_colorref(color));
            DrawTextW(
                self.hdc,
                &mut text,
                &mut rect,
                format | DT_CENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(self.hdc, old_font);
        }
    }

    fn text_width(&self, text: &[u16], font: &Font) -> i32 {
        let mut size = SIZE::default();
        unsafe {
            let old_font = SelectObject(self.hdc, font.0.into());
            let _ = GetTextExtentPoint32W(self.hdc, text, &mut size);
            SelectObject(self.hdc, old_font);
        }
        size.cx
    }

    /// Gets how many characters fit in the width.
    fn fit_text(&self, text: &[u16], font: &Font, width: i32) -> usize {
        let mut fit = 0;
        let mut size = SIZE::default();
        unsafe {
            let old_font = SelectObject(self.hdc, font.0.into());
            let _ = GetTextExtentExPointW(
                self.hdc,
                PCWSTR::from_raw(text.as_ptr()),
                text.len() as i32,
                width,
                Some(&mut fit),
                None,
                &mut size,
            );
            SelectObject(self.hdc, old_font);
        }
        fit as usize
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            GdipDeleteGraphics(self.graphics);
            SelectObject(self.hdc, self.old_bitmap);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.hdc);
        }
    }
}

struct Font(HFONT);

impl Font {
    fn new(size: i32, is_semibold: bool, is_win11: bool) -> Self {
        let (weight, name) = match (is_semibold, is_win11) {
            (false, true) => (FW_NORMAL, w!("Segoe UI Variable Text")),
            (true, true) => (FW_SEMIBOLD, w!("Segoe UI Variable Text Semibold")),
            (false, false) => (FW_NORMAL, w!("Segoe UI")),
            (true, false) => (FW_SEMIBOLD, w!("Segoe UI Semibold")),
        };
        Self(unsafe {
            CreateFontW(
                -size,
                0,
                0,
                0,
                weight.0 as _,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                name,
            )
        })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

fn draw_list(
    canvas: &mut Canvas,
    state: &ListState,
    layout: &ListLayout,
    theme: &Theme,
    is_win11: bool,
) {
    canvas.pixels().fill(theme.panel);
    let title_font = Font::new(layout.font_size, false, is_win11);
    let selected_title_font = Font::new(layout.font_size, true, is_win11);
    let badge_font = Font::new(layout.badge_font_size, true, is_win11);
    let selected_color = mix(theme.panel, theme.selected);

    let items = state.items.iter().enumerate();
    for (column, (i, item)) in items
        .skip(layout.first_item)
        .take(layout.num_items)
        .enumerate()
    {
        let card = layout.card_rect(column);
        let is_selected = i == state.index;
        let (card_color, title_color) = if is_selected {
            (selected_color, theme.selected_title)
        } else {
            (theme.panel, theme.title)
        };
        if is_selected {
            let border_color = mix(selected_color, theme.selected_border);
            canvas.fill_round_rect(card, layout.card_radius, border_color);
            canvas.fill_round_rect(
                inflate(card, -layout.border_size),
                layout.card_radius - layout.border_size,
                selected_color,
            );
        }

        let icon_rect = layout.icon_rect(column);
        draw_scaled_icon(canvas.hdc, item.icon, icon_rect, card_color);
        if item.is_minimized {
            fade(canvas, icon_rect, card_color, MINIMIZED_ICON_OPACITY);
        }
        draw_badges(
            canvas,
            item,
            icon_rect,
            layout,
            theme,
            card_color,
            &badge_font,
        );

        let title: Vec<u16> = item.title.encode_utf16().collect();
        let mut line = RECT {
            left: card.left + layout.title_padding,
            top: icon_rect.bottom + layout.title_gap,
            right: card.right - layout.title_padding,
            bottom: icon_rect.bottom + layout.title_gap + layout.line_height,
        };
        // Always break the line for the wider font, or the text moves when it is selected.
        let fit = canvas.fit_text(&title, &selected_title_font, line.right - line.left);
        let (first_line, second_line) = split_title(&title, fit);
        let font = if is_selected {
            &selected_title_font
        } else {
            &title_font
        };
        canvas.draw_text(first_line, font, title_color, line, DT_VCENTER);
        line.top += layout.line_height;
        line.bottom += layout.line_height;
        canvas.draw_text(
            second_line,
            font,
            title_color,
            line,
            DT_VCENTER | DT_END_ELLIPSIS,
        );
    }

    if let Some((track, thumb)) = layout.scrollbar_rects(state.items.len()) {
        let radius = layout.scrollbar_height / 2;
        canvas.fill_round_rect(track, radius, mix(theme.panel, (theme.title, 0.15)));
        canvas.fill_round_rect(thumb, radius, mix(theme.panel, (theme.title, 0.60)));
    }
}

/// Draws the number of windows and the mark of an app that needs attention.
fn draw_badges(
    canvas: &Canvas,
    item: &ListItem,
    icon_rect: RECT,
    layout: &ListLayout,
    theme: &Theme,
    card_color: u32,
    font: &Font,
) {
    let center_y = icon_rect.top + layout.badge_offset_y;
    let draw_pill = |center_x: i32, width: i32, height: i32, color: u32| {
        let rect = RECT {
            left: center_x - width / 2,
            top: center_y - height / 2,
            right: center_x - width / 2 + width,
            bottom: center_y - height / 2 + height,
        };
        let ring = inflate(rect, layout.badge_ring);
        canvas.fill_round_rect(ring, (ring.bottom - ring.top) / 2, card_color);
        canvas.fill_round_rect(rect, height / 2, color);
        rect
    };
    if item.num_windows > 1 {
        let text = if item.num_windows > 99 {
            "99+".to_string()
        } else {
            item.num_windows.to_string()
        };
        let text: Vec<u16> = text.encode_utf16().collect();
        let width =
            (canvas.text_width(&text, font) + layout.badge_padding * 2).max(layout.badge_height);
        let center_x = icon_rect.right - layout.badge_offset_x;
        let rect = draw_pill(center_x, width, layout.badge_height, theme.badge);
        canvas.draw_text(&text, font, theme.badge_text, rect, DT_VCENTER);
    }
    if item.needs_attention {
        let center_x = icon_rect.left + layout.badge_offset_x;
        let size = layout.attention_size;
        draw_pill(center_x, size, size, theme.attention);
    }
}

/// Draws the icon supersampled, as `DrawIconEx` alone gives jagged small icons.
fn draw_scaled_icon(hdc: HDC, icon: HICON, rect: RECT, bg_color: u32) {
    let size = rect.right - rect.left;
    let scaled_size = size * get_scale_factor(size);
    unsafe {
        let hdc_scaled = CreateCompatibleDC(Some(hdc));
        let bitmap_scaled = CreateCompatibleBitmap(hdc, scaled_size, scaled_size);
        let old_bitmap = SelectObject(hdc_scaled, bitmap_scaled.into());
        let brush = CreateSolidBrush(to_colorref(bg_color));
        let scaled_rect = RECT {
            left: 0,
            top: 0,
            right: scaled_size,
            bottom: scaled_size,
        };
        FillRect(hdc_scaled, &scaled_rect, brush);
        let _ = DrawIconEx(
            hdc_scaled,
            0,
            0,
            icon,
            scaled_size,
            scaled_size,
            0,
            None,
            DI_NORMAL,
        );
        SetStretchBltMode(hdc, HALFTONE);
        let _ = StretchBlt(
            hdc,
            rect.left,
            rect.top,
            size,
            size,
            Some(hdc_scaled),
            0,
            0,
            scaled_size,
            scaled_size,
            SRCCOPY,
        );
        SelectObject(hdc_scaled, old_bitmap);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(bitmap_scaled.into());
        let _ = DeleteDC(hdc_scaled);
    }
}

/// Blends the area into the background color.
fn fade(canvas: &mut Canvas, rect: RECT, bg_color: u32, opacity: f64) {
    let width = canvas.width as usize;
    let pixels = canvas.pixels();
    for y in rect.top..rect.bottom {
        let row = y as usize * width;
        for pixel in &mut pixels[row + rect.left as usize..row + rect.right as usize] {
            *pixel = mix(bg_color, (*pixel, opacity));
        }
    }
}

/// Cuts the panel out of the drawn pixels, with its border and its shadow.
/// The pixels are premultiplied by their alpha, as needed by `UpdateLayeredWindow`.
fn apply_frame(pixels: &mut [u32], layout: &ListLayout, theme: &Theme) {
    let panel = layout.panel_rect;
    let panel_width = (panel.right - panel.left) as f64;
    let panel_height = (panel.bottom - panel.top) as f64;
    let radius = layout.panel_radius as f64;
    let border_size = layout.border_size as f64;
    let (border_color, border_opacity) = theme.panel_border;

    // Only the ends of a row differ, and the right end mirrors the left end.
    let end_width = (layout.panel_radius + layout.shadow_extent * 2)
        .min(layout.width / 2)
        .max(1) as usize;
    let width = layout.width as usize;
    let mut frame_row = vec![(0u32, 0u32, 0u32); end_width];
    for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
        let pos_y = y as f64 + 0.5 - panel.top as f64 - panel_height / 2.0;
        for (x, frame) in frame_row.iter_mut().enumerate() {
            let pos_x = x as f64 + 0.5 - panel.left as f64 - panel_width / 2.0;
            let distance = |y| round_rect_distance(pos_x, y, panel_width, panel_height, radius);
            let edge = distance(pos_y);
            let coverage = (0.5 - edge).clamp(0.0, 1.0);
            let border = coverage - (0.5 - border_size - edge).clamp(0.0, 1.0);
            let shadow = shadow_strength(distance(pos_y - layout.shadow_offset), layout);
            *frame = (
                to_level(coverage),
                to_level(border * border_opacity),
                to_level(shadow * theme.shadow_opacity),
            );
        }
        for (x, pixel) in row.iter_mut().enumerate() {
            let (coverage, border, shadow) = frame_row[x.min(width - 1 - x).min(end_width - 1)];
            let mut color = *pixel;
            if border > 0 {
                color = mix_level(color, border_color, border);
            }
            // The shadow is black, so it only adds to the alpha.
            let alpha = coverage + shadow * (255 - coverage) / 255;
            *pixel = alpha << 24 | mix_level(BLACK, color, coverage);
        }
    }
}

/// Distance from the edge of a rounded rectangle centered at the origin, negative inside.
fn round_rect_distance(x: f64, y: f64, width: f64, height: f64, radius: f64) -> f64 {
    let x = x.abs() - width / 2.0 + radius;
    let y = y.abs() - height / 2.0 + radius;
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

/// Approximates a blurred edge with a logistic curve.
fn shadow_strength(distance: f64, layout: &ListLayout) -> f64 {
    if distance >= layout.shadow_extent as f64 {
        return 0.0;
    }
    1.0 / (1.0 + (1.7 * distance / layout.shadow_sigma).exp())
}

fn to_level(value: f64) -> u32 {
    (value * 255.0).round() as u32
}

fn mix(bg_color: u32, (color, opacity): (u32, f64)) -> u32 {
    mix_level(bg_color, color, to_level(opacity))
}

/// Mixes the colors, where the level goes from 0 to 255.
fn mix_level(bg_color: u32, color: u32, level: u32) -> u32 {
    // Red and blue are calculated together, as they do not overlap.
    let mix_channels = |bg: u32, fg: u32| bg * (255 - level) + fg * level;
    let red_blue = mix_channels(bg_color & 0xff00ff, color & 0xff00ff) + 0x800080;
    let green = mix_channels(bg_color >> 8 & 0xff, color >> 8 & 0xff) + 0x80;
    let red_blue = (red_blue + (red_blue >> 8 & 0xff00ff)) >> 8 & 0xff00ff;
    let green = (green + (green >> 8)) & 0xff00;
    red_blue | green
}

fn to_colorref(color: u32) -> COLORREF {
    COLORREF((color & 0xff) << 16 | color & 0xff00 | color >> 16 & 0xff)
}

fn inflate(rect: RECT, size: i32) -> RECT {
    RECT {
        left: rect.left - size,
        top: rect.top - size,
        right: rect.right + size,
        bottom: rect.bottom + size,
    }
}

/// Splits the title into two lines, where `fit` characters fit in the first one.
fn split_title(title: &[u16], fit: usize) -> (&[u16], &[u16]) {
    const SPACE: u16 = b' ' as u16;
    if fit >= title.len() {
        return (title, &[]);
    }
    if let Some(i) = title[..=fit].iter().rposition(|v| *v == SPACE) {
        if i > 0 {
            return (&title[..i], &title[i + 1..]);
        }
    }
    // Do not split a surrogate pair.
    let is_low_surrogate = (0xdc00..0xe000).contains(&title[fit]);
    title.split_at(if is_low_surrogate && fit > 0 {
        fit - 1
    } else {
        fit
    })
}

pub fn get_cursor_pos() -> POINT {
    let mut pos = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pos) };
    pos
}

/// Large icons need less supersampling, which keeps the painting time steady.
fn get_scale_factor(icon_size: i32) -> i32 {
    (SCALED_ICON_SIZE_MAX / icon_size.max(1)).clamp(2, SCALE_FACTOR)
}

fn get_dpi_scale(hwnd: HWND) -> f64 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 {
            1.0
        } else {
            dpi as f64 / 96.0
        }
    }
}

/// The window is larger than the panel to leave room for the shadow.
/// Rectangles are relative to the window.
struct ListLayout {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    panel_rect: RECT,
    panel_padding: i32,
    panel_radius: i32,
    border_size: i32,
    shadow_offset: f64,
    shadow_sigma: f64,
    shadow_extent: i32,
    card_width: i32,
    card_height: i32,
    card_radius: i32,
    card_gap: i32,
    card_padding: i32,
    icon_size: i32,
    title_gap: i32,
    title_padding: i32,
    font_size: i32,
    line_height: i32,
    badge_height: i32,
    badge_padding: i32,
    badge_font_size: i32,
    badge_ring: i32,
    badge_offset_x: i32,
    badge_offset_y: i32,
    attention_size: i32,
    scrollbar_width: i32,
    scrollbar_height: i32,
    scrollbar_thumb_width_min: i32,
    /// Index of the first visible item.
    first_item: usize,
    /// Number of visible items.
    num_items: usize,
}

impl ListLayout {
    fn new(
        monitor_rect: RECT,
        dpi_scale: f64,
        icon_size: i32,
        total_items: usize,
        scroll_index: usize,
    ) -> Self {
        // Everything around the icons grows with them, but not as fast.
        let icon_scale = (icon_size as f64 / ICON_SIZE_BASE).sqrt().clamp(0.75, 1.5);
        let scale = |value: f64| (value * icon_scale * dpi_scale).round() as i32;
        let monitor_width = monitor_rect.right - monitor_rect.left;
        let monitor_height = monitor_rect.bottom - monitor_rect.top;

        let shadow_extent = scale(SHADOW_EXTENT);
        let shadow_offset = scale(SHADOW_OFFSET);
        let shadow_top = shadow_extent - shadow_offset;
        let shadow_bottom = shadow_extent + shadow_offset;
        let panel_padding = scale(PANEL_PADDING);
        let card_gap = scale(CARD_GAP);
        let card_padding = scale(CARD_PADDING_TOP);
        let title_gap = scale(TITLE_GAP);
        let font_size = ((TITLE_FONT_SIZE * icon_scale)
            .clamp(TITLE_FONT_SIZE_MIN, TITLE_FONT_SIZE_MAX)
            * dpi_scale)
            .round() as i32;
        let line_height = (font_size as f64 * TITLE_LINE_HEIGHT).round() as i32;

        let max_width = monitor_width - (shadow_extent + panel_padding) * 2;
        let extra_height = card_padding + title_gap + line_height * 2 + scale(CARD_PADDING_BOTTOM);
        let max_height = monitor_height - shadow_extent * 2 - panel_padding * 2;
        let icon_size = ((icon_size as f64 * dpi_scale) as i32)
            .min(max_width - card_padding * 2)
            .min(max_height - extra_height)
            .max(1);
        let card_width = scale(CARD_WIDTH)
            .max(icon_size + card_padding * 2)
            .min(max_width);
        let card_height = icon_size + extra_height;

        let max_items = (max_width + card_gap) / (card_width + card_gap);
        let num_items = total_items.min(max_items.max(1) as usize).min(MAX_CARDS);
        // Keep the selected item in the middle when the list has to scroll.
        let first_item = scroll_index
            .saturating_sub(num_items / 2)
            .min(total_items - num_items);

        let panel_width = (card_width + card_gap) * num_items as i32 - card_gap + panel_padding * 2;
        let panel_height = card_height + panel_padding * 2;
        let panel_rect = RECT {
            left: shadow_extent,
            top: shadow_top,
            right: shadow_extent + panel_width,
            bottom: shadow_top + panel_height,
        };

        Self {
            x: monitor_rect.left + (monitor_width - panel_width) / 2 - shadow_extent,
            y: monitor_rect.top + (monitor_height - panel_height) / 2 - shadow_top,
            width: panel_width + shadow_extent * 2,
            height: panel_height + shadow_top + shadow_bottom,
            panel_rect,
            panel_padding,
            panel_radius: scale(PANEL_RADIUS),
            border_size: (dpi_scale.round() as i32).max(1),
            shadow_offset: shadow_offset as f64,
            shadow_sigma: SHADOW_SIGMA * icon_scale * dpi_scale,
            shadow_extent,
            card_width,
            card_height,
            card_radius: scale(CARD_RADIUS),
            card_gap,
            card_padding,
            icon_size,
            title_gap,
            title_padding: scale(TITLE_PADDING),
            font_size,
            line_height,
            badge_height: scale(BADGE_HEIGHT),
            badge_padding: scale(BADGE_PADDING),
            badge_font_size: scale(BADGE_FONT_SIZE),
            badge_ring: scale(BADGE_RING),
            badge_offset_x: scale(BADGE_OFFSET_X),
            badge_offset_y: scale(BADGE_OFFSET_Y),
            attention_size: scale(ATTENTION_SIZE),
            scrollbar_width: scale(SCROLLBAR_WIDTH),
            scrollbar_height: scale(SCROLLBAR_HEIGHT).max(1),
            scrollbar_thumb_width_min: scale(SCROLLBAR_THUMB_WIDTH_MIN),
            first_item,
            num_items,
        }
    }

    fn card_rect(&self, column: usize) -> RECT {
        let left = self.panel_rect.left
            + self.panel_padding
            + (self.card_width + self.card_gap) * column as i32;
        let top = self.panel_rect.top + self.panel_padding;
        RECT {
            left,
            top,
            right: left + self.card_width,
            bottom: top + self.card_height,
        }
    }

    fn icon_rect(&self, column: usize) -> RECT {
        let card = self.card_rect(column);
        let left = card.left + (self.card_width - self.icon_size) / 2;
        let top = card.top + self.card_padding;
        RECT {
            left,
            top,
            right: left + self.icon_size,
            bottom: top + self.icon_size,
        }
    }

    /// Gets the track and the thumb that show the position in a list that does not fit.
    fn scrollbar_rects(&self, total_items: usize) -> Option<(RECT, RECT)> {
        if self.num_items >= total_items {
            return None;
        }
        let panel = self.panel_rect;
        let track_width = self.scrollbar_width.min(self.card_width);
        let left = (panel.left + panel.right - track_width) / 2;
        let top = panel.bottom - (self.panel_padding + self.scrollbar_height) / 2;
        let track = RECT {
            left,
            top,
            right: left + track_width,
            bottom: top + self.scrollbar_height,
        };
        let thumb_width = (track_width * self.num_items as i32 / total_items as i32)
            .max(self.scrollbar_thumb_width_min)
            .min(track_width);
        let max_first_item = (total_items - self.num_items) as i32;
        let thumb_left =
            left + (track_width - thumb_width) * self.first_item as i32 / max_first_item;
        let thumb = RECT {
            left: thumb_left,
            right: thumb_left + thumb_width,
            ..track
        };
        Some((track, thumb))
    }

    fn find_item(&self, pos: POINT) -> Option<usize> {
        let (x, y) = (pos.x - self.x, pos.y - self.y);
        (0..self.num_items)
            .find(|column| {
                let card = self.card_rect(*column);
                x >= card.left && x < card.right && y >= card.top && y < card.bottom
            })
            .map(|column| self.first_item + column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn test_scale_factor() {
        assert_eq!(get_scale_factor(16), SCALE_FACTOR);
        assert_eq!(get_scale_factor(64), SCALE_FACTOR);
        assert_eq!(get_scale_factor(128), 3);
        assert_eq!(get_scale_factor(512), 2);
        assert_eq!(get_scale_factor(0), SCALE_FACTOR);
    }

    #[test]
    fn test_mix() {
        assert_eq!(mix_level(0x123456, 0xabcdef, 0), 0x123456);
        assert_eq!(mix_level(0x123456, 0xabcdef, 255), 0xabcdef);
        assert_eq!(mix_level(BLACK, WHITE, 128), 0x808080);
        assert_eq!(mix_level(WHITE, BLACK, 255), BLACK);
        assert_eq!(mix(0xff0000, (0x0000ff, 1.0)), 0x0000ff);
        assert_eq!(to_colorref(0x123456), COLORREF(0x563412));
    }

    #[test]
    fn test_split_title() {
        let split = |text: &str, fit| {
            let text = utf16(text);
            let (first, second) = split_title(&text, fit);
            (
                String::from_utf16_lossy(first),
                String::from_utf16_lossy(second),
            )
        };
        let lines = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(split("Settings", 8), lines("Settings", ""));
        assert_eq!(split("", 0), lines("", ""));
        assert_eq!(split("File Explorer", 8), lines("File", "Explorer"));
        assert_eq!(split("File Explorer", 4), lines("File", "Explorer"));
        assert_eq!(split("a b c d", 5), lines("a b c", "d"));
        assert_eq!(split("Longtitle", 4), lines("Long", "title"));
        assert_eq!(split("abc😀", 4), lines("abc", "😀"));
        assert_eq!(split("ab", 0), lines("", "ab"));
    }

    #[test]
    fn test_apply_frame() {
        let layout = ListLayout::new(MONITOR, 1.0, 64, 3, 0);
        let mut pixels = vec![DARK_THEME.panel; (layout.width * layout.height) as usize];
        apply_frame(&mut pixels, &layout, &DARK_THEME);
        let alpha = |x: i32, y: i32| pixels[(y * layout.width + x) as usize] >> 24;
        let panel = layout.panel_rect;
        let (center_x, center_y) = (layout.width / 2, layout.height / 2);
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(center_x, center_y), 255);
        // The corner is cut, and the shadow fades out.
        assert!(alpha(panel.left, panel.top) < 100);
        assert!(alpha(center_x, panel.bottom + 1) > alpha(center_x, panel.bottom + 10));
        assert!(alpha(center_x, layout.height - 1) <= 2);
        for y in 0..layout.height {
            for x in 0..layout.width {
                assert_eq!(alpha(x, y), alpha(layout.width - 1 - x, y));
                let color = pixels[(y * layout.width + x) as usize];
                // Premultiplied colors never exceed their alpha.
                assert!((color >> 16 & 0xff).max(color & 0xff) <= color >> 24);
            }
        }
    }

    #[test]
    fn test_list_layout_fits_monitor() {
        for monitor_rect in [
            MONITOR,
            RECT {
                left: -1080,
                top: -400,
                right: 0,
                bottom: 1520,
            },
            RECT {
                left: 0,
                top: 0,
                right: 800,
                bottom: 600,
            },
        ] {
            for dpi_scale in [1.0, 1.5, 3.0] {
                for icon_size in [16, 64, 256] {
                    for total_items in [1, 2, 9, 200] {
                        let layout =
                            ListLayout::new(monitor_rect, dpi_scale, icon_size, total_items, 0);
                        let panel = layout.panel_rect;
                        assert!(layout.x >= monitor_rect.left);
                        assert!(layout.x + layout.width <= monitor_rect.right);
                        assert!(layout.y + panel.top >= monitor_rect.top);
                        assert!(layout.y + panel.bottom <= monitor_rect.bottom);
                    }
                }
            }
        }
    }

    #[test]
    fn test_list_layout_shows_selected_item() {
        for total_items in [1, 2, 9, 10, 11, 200] {
            for index in 0..total_items {
                let layout = ListLayout::new(MONITOR, 1.0, 64, total_items, index);
                assert_eq!(layout.num_items, total_items.min(10));
                assert!(layout.first_item <= index);
                assert!(index < layout.first_item + layout.num_items);
                assert!(layout.first_item + layout.num_items <= total_items);
            }
        }
    }

    #[test]
    fn test_list_layout_scrollbar() {
        for index in 0..200 {
            let layout = ListLayout::new(MONITOR, 1.0, 64, 200, index);
            let (track, thumb) = layout.scrollbar_rects(200).unwrap();
            assert!(thumb.left >= track.left && thumb.right <= track.right);
            assert!(track.top > layout.card_rect(0).bottom);
            assert!(track.bottom < layout.panel_rect.bottom);
        }
        let layout = ListLayout::new(MONITOR, 1.0, 64, 10, 0);
        assert!(layout.scrollbar_rects(10).is_none());
    }

    #[test]
    fn test_list_layout_find_item() {
        let layout = ListLayout::new(MONITOR, 1.0, 64, 200, 100);
        let card = layout.card_rect(0);
        let (x, y) = (layout.x + card.left, layout.y + card.top);
        let find = |x, y| layout.find_item(POINT { x, y });
        assert_eq!(find(x, y), Some(layout.first_item));
        assert_eq!(
            find(x + (layout.card_width + layout.card_gap) * 2, y),
            Some(layout.first_item + 2)
        );
        assert_eq!(find(x + layout.card_width, y), None);
        assert_eq!(find(x - 1, y), None);
        assert_eq!(find(x, y - 1), None);
        assert_eq!(find(layout.x + layout.width, y), None);
        assert_eq!(find(x, y + layout.card_height), None);
    }
}
