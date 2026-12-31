use crate::app::{SwitchAppsState, WindowListState};
use crate::utils::{check_error, get_moinitor_rect, is_light_theme, is_win11, to_wstring};

use anyhow::{Context, Result};
use windows::core::w;
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
    Graphics::{
        Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateRoundRectRgn,
            CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, FillRect, FillRgn, GetDC,
            ReleaseDC, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt,
            AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
            DEFAULT_CHARSET, DT_CALCRECT, DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_NOPREFIX,
            DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_NORMAL, HALFTONE, HBITMAP, HDC, HPALETTE,
            OUT_DEFAULT_PRECIS, SRCCOPY, TRANSPARENT,
        },
        GdiPlus::{
            FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateBitmapFromHBITMAP,
            GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1, GdipDeleteBrush, GdipDeleteGraphics,
            GdipDeletePath, GdipDeletePen, GdipDisposeImage, GdipDrawImageRect, GdipFillPath,
            GdipFillRectangle, GdipGetPenBrushFill, GdipSetInterpolationMode, GdipSetSmoothingMode,
            GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBitmap, GpBrush, GpGraphics,
            GpImage, GpPath, GpPen, InterpolationModeHighQualityBicubic, SmoothingModeAntiAlias,
            Unit,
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

pub const BG_DARK_COLOR: u32 = 0x4c4c4c;
pub const FG_DARK_COLOR: u32 = 0x3b3b3b;
pub const BG_LIGHT_COLOR: u32 = 0xe0e0e0;
pub const FG_LIGHT_COLOR: u32 = 0xf2f2f2;
pub const TEXT_DARK_COLOR: u32 = 0xffffff;
pub const TEXT_LIGHT_COLOR: u32 = 0x1a1a1a;
pub const ALPHA_MASK: u32 = 0xff000000;
pub const WINDOW_BORDER_SIZE_BASE: i32 = 10;
pub const ICON_BORDER_SIZE_BASE: i32 = 4;
pub const SCALE_FACTOR: i32 = 6;
pub const SCALED_ICON_SIZE_MAX: i32 = 384;
pub const LIST_ITEM_WIDTH_BASE: i32 = 180;
pub const LIST_TEXT_HEIGHT_BASE: i32 = 40;
pub const LIST_PADDING_BASE: i32 = 10;
pub const LIST_FONT_SIZE_BASE: i32 = 14;
pub const PANEL_CORNER_SIZE_BASE: i32 = 24;
pub const ITEM_CORNER_SIZE_BASE: i32 = 16;

// GDI Antialiasing Painter
pub struct GdiAAPainter {
    token: usize,
    hwnd: HWND,
    hdc_screen: HDC,
    icon_size: i32,
    rounded_corner: bool,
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
        let rounded_corner = is_win11();

        Ok(Self {
            token,
            hwnd,
            hdc_screen,
            icon_size,
            rounded_corner,
            show: false,
        })
    }

    pub fn paint(&mut self, state: &SwitchAppsState, app_name: &str) {
        let layout = self.app_list_layout(state);
        let style = self.panel_style();
        let bitmap = draw_app_list(state, app_name, self.hdc_screen, &layout, &style);
        self.show_panel(bitmap, layout.rect, layout.border_size, &style);
    }

    pub fn paint_window_list(&mut self, state: &WindowListState) {
        let layout = self.window_list_layout(state);
        let style = self.panel_style();
        let bitmap = draw_window_list(state, self.hdc_screen, &layout, &style);
        self.show_panel(bitmap, layout.rect, layout.border_size, &style);
    }

    /// Shows the bitmap inside a rounded panel, taking the ownership of the bitmap.
    fn show_panel(
        &mut self,
        bitmap_content: HBITMAP,
        rect: RECT,
        border_size: i32,
        style: &PanelStyle,
    ) {
        let hwnd = self.hwnd;
        let hdc_screen = self.hdc_screen;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;

        unsafe {
            let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
            let bitmap_mem = CreateCompatibleBitmap(hdc_screen, width, height);
            SelectObject(hdc_mem, bitmap_mem.into());

            let mut graphics = GpGraphics::default();
            let mut graphics_ptr: *mut GpGraphics = &mut graphics;
            GdipCreateFromHDC(hdc_mem, &mut graphics_ptr as _);
            GdipSetSmoothingMode(graphics_ptr, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(graphics_ptr, InterpolationModeHighQualityBicubic);

            let mut bg_pen = GpPen::default();
            let mut bg_pen_ptr: *mut GpPen = &mut bg_pen;
            GdipCreatePen1(
                ALPHA_MASK | style.bg_color,
                0.0,
                Unit(0),
                &mut bg_pen_ptr as _,
            );

            let mut bg_brush = GpBrush::default();
            let mut bg_brush_ptr: *mut GpBrush = &mut bg_brush;
            GdipGetPenBrushFill(bg_pen_ptr, &mut bg_brush_ptr as _);

            if style.panel_corner_size > 0 {
                draw_round_rect(
                    graphics_ptr,
                    bg_brush_ptr,
                    0.0,
                    0.0,
                    width as f32,
                    height as f32,
                    style.panel_corner_size as f32,
                );
            } else {
                GdipFillRectangle(
                    graphics_ptr,
                    bg_brush_ptr,
                    0.0,
                    0.0,
                    width as f32,
                    height as f32,
                );
            }

            let mut bitmap = GpBitmap::default();
            let mut bitmap_ptr: *mut GpBitmap = &mut bitmap as _;
            GdipCreateBitmapFromHBITMAP(bitmap_content, HPALETTE::default(), &mut bitmap_ptr as _);

            let image_ptr: *mut GpImage = bitmap_ptr as *mut GpImage;
            GdipDrawImageRect(
                graphics_ptr,
                image_ptr,
                border_size as f32,
                border_size as f32,
                (width - border_size * 2) as f32,
                (height - border_size * 2) as f32,
            );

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
                    x: rect.left,
                    y: rect.top,
                }),
                Some(&SIZE {
                    cx: width,
                    cy: height,
                }),
                Some(hdc_mem),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );

            GdipDisposeImage(image_ptr);
            GdipDeleteBrush(bg_brush_ptr);
            GdipDeletePen(bg_pen_ptr);
            GdipDeleteGraphics(graphics_ptr);

            let _ = DeleteObject(bitmap_content.into());
            let _ = DeleteObject(bitmap_mem.into());
            let _ = DeleteDC(hdc_mem);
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

    pub fn find_hovered_window_index(&self, state: &WindowListState) -> Option<usize> {
        self.window_list_layout(state).find_item(get_cursor_pos())
    }

    fn window_list_layout(&self, state: &WindowListState) -> WindowListLayout {
        WindowListLayout::new(
            get_moinitor_rect(),
            get_dpi_scale(self.hwnd),
            self.icon_size,
            state.windows.len(),
            state.scroll_index,
        )
    }

    pub fn find_hovered_app_index(&self, state: &SwitchAppsState) -> Option<usize> {
        self.app_list_layout(state).find_item(get_cursor_pos())
    }

    fn app_list_layout(&self, state: &SwitchAppsState) -> AppListLayout {
        AppListLayout::new(
            get_moinitor_rect(),
            get_dpi_scale(self.hwnd),
            self.icon_size,
            state.apps.len(),
        )
    }

    fn panel_style(&self) -> PanelStyle {
        let light_theme = is_light_theme();
        let (fg_color, bg_color) = theme_color(light_theme);
        let dpi_scale = get_dpi_scale(self.hwnd);
        let corner_size = |value: i32| match self.rounded_corner {
            true => (value as f64 * dpi_scale) as i32,
            false => 0,
        };
        PanelStyle {
            fg_color,
            bg_color,
            text_color: if light_theme {
                TEXT_LIGHT_COLOR
            } else {
                TEXT_DARK_COLOR
            },
            font_size: (LIST_FONT_SIZE_BASE as f64 * dpi_scale) as i32,
            panel_corner_size: corner_size(PANEL_CORNER_SIZE_BASE),
            item_corner_size: corner_size(ITEM_CORNER_SIZE_BASE),
        }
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

/// The look shared by the app list and the window list.
struct PanelStyle {
    fg_color: u32,
    bg_color: u32,
    text_color: u32,
    font_size: i32,
    panel_corner_size: i32,
    item_corner_size: i32,
}

impl PanelStyle {
    fn item_color(&self, is_selected: bool) -> u32 {
        if is_selected {
            self.fg_color
        } else {
            self.bg_color
        }
    }
}

const fn theme_color(light_theme: bool) -> (u32, u32) {
    match light_theme {
        true => (FG_LIGHT_COLOR, BG_LIGHT_COLOR),
        false => (FG_DARK_COLOR, BG_DARK_COLOR),
    }
}

unsafe fn draw_round_rect(
    graphic_ptr: *mut GpGraphics,
    brush_ptr: *mut GpBrush,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    corner_radius: f32,
) {
    unsafe {
        let mut path = GpPath::default();
        let mut path_ptr: *mut GpPath = &mut path;
        GdipCreatePath(FillModeAlternate, &mut path_ptr as _);
        GdipAddPathArc(
            path_ptr,
            left,
            top,
            corner_radius,
            corner_radius,
            180.0,
            90.0,
        );
        GdipAddPathArc(
            path_ptr,
            right - corner_radius,
            top,
            corner_radius,
            corner_radius,
            270.0,
            90.0,
        );
        GdipAddPathArc(
            path_ptr,
            right - corner_radius,
            bottom - corner_radius,
            corner_radius,
            corner_radius,
            0.0,
            90.0,
        );
        GdipAddPathArc(
            path_ptr,
            left,
            bottom - corner_radius,
            corner_radius,
            corner_radius,
            90.0,
            90.0,
        );
        GdipClosePathFigure(path_ptr);
        GdipFillPath(graphic_ptr, brush_ptr, path_ptr);
        GdipDeletePath(path_ptr);
    }
}

fn draw_app_list(
    state: &SwitchAppsState,
    app_name: &str,
    hdc_screen: HDC,
    layout: &AppListLayout,
    style: &PanelStyle,
) -> HBITMAP {
    let width = layout.rect.right - layout.rect.left - layout.border_size * 2;
    let height = layout.rect.bottom - layout.rect.top - layout.border_size * 2;

    draw_content(hdc_screen, width, height, style, |hdc| {
        for (i, (icon, _, _)) in state.apps.iter().enumerate() {
            let item_rect = layout.item_rect(i);
            let is_selected = i == state.index;
            if is_selected {
                draw_selected_box(hdc, item_rect, style);
            }
            draw_scaled_icon(
                hdc,
                *icon,
                item_rect.left + layout.icon_border,
                item_rect.top + layout.icon_border,
                layout.icon_size,
                style.item_color(is_selected),
            );
        }

        // draw the name of the selected app centered under its icon
        let item_rect = layout.item_rect(state.index);
        let mut text = to_wstring(app_name);
        text.pop();
        let mut size_rect = RECT::default();
        unsafe {
            DrawTextW(
                hdc,
                &mut text,
                &mut size_rect,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            )
        };
        let text_width = size_rect.right.min(width);
        let left =
            ((item_rect.left + item_rect.right - text_width) / 2).clamp(0, width - text_width);
        let mut text_rect = RECT {
            left,
            top: item_rect.bottom,
            right: left + text_width,
            bottom: height,
        };
        unsafe {
            DrawTextW(
                hdc,
                &mut text,
                &mut text_rect,
                DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            )
        };
    })
}

fn draw_window_list(
    state: &WindowListState,
    hdc_screen: HDC,
    layout: &WindowListLayout,
    style: &PanelStyle,
) -> HBITMAP {
    let width = layout.rect.right - layout.rect.left - layout.border_size * 2;
    let height = layout.item_height;

    draw_content(hdc_screen, width, height, style, |hdc| {
        let items = state.windows.iter().enumerate();
        for (column, (i, (_, title))) in items
            .skip(layout.first_item)
            .take(layout.num_items)
            .enumerate()
        {
            let left = layout.item_width * column as i32;
            let right = left + layout.item_width;
            let is_selected = i == state.index;
            if is_selected {
                let item_rect = RECT {
                    left,
                    top: 0,
                    right,
                    bottom: height,
                };
                draw_selected_box(hdc, item_rect, style);
            }
            draw_scaled_icon(
                hdc,
                state.icon,
                left + (layout.item_width - layout.icon_size) / 2,
                layout.padding,
                layout.icon_size,
                style.item_color(is_selected),
            );
            let mut text_rect = RECT {
                left: left + layout.padding,
                top: layout.icon_size + layout.padding * 2,
                right: right - layout.padding,
                bottom: height - layout.padding,
            };
            let mut text = to_wstring(title);
            text.pop();
            unsafe {
                DrawTextW(
                    hdc,
                    &mut text,
                    &mut text_rect,
                    DT_CENTER | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS | DT_NOPREFIX,
                )
            };
        }
    })
}

/// Creates a bitmap filled with the background color and ready for drawing texts.
fn draw_content(
    hdc_screen: HDC,
    width: i32,
    height: i32,
    style: &PanelStyle,
    draw: impl FnOnce(HDC),
) -> HBITMAP {
    unsafe {
        let hdc = CreateCompatibleDC(Some(hdc_screen));
        let bitmap = CreateCompatibleBitmap(hdc_screen, width, height);
        let old_bitmap = SelectObject(hdc, bitmap.into());
        let font = CreateFontW(
            -style.font_size,
            0,
            0,
            0,
            FW_NORMAL.0 as _,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(hdc, font.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(style.text_color));

        let bg_brush = CreateSolidBrush(COLORREF(style.bg_color));
        let rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        FillRect(hdc, &rect, bg_brush);

        draw(hdc);

        SelectObject(hdc, old_font);
        SelectObject(hdc, old_bitmap);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bg_brush.into());
        let _ = DeleteDC(hdc);

        bitmap
    }
}

fn draw_selected_box(hdc: HDC, rect: RECT, style: &PanelStyle) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(style.fg_color));
        let rgn = CreateRoundRectRgn(
            rect.left,
            rect.top,
            rect.right + 1,
            rect.bottom + 1,
            style.item_corner_size,
            style.item_corner_size,
        );
        let _ = FillRgn(hdc, rgn, brush);
        let _ = DeleteObject(rgn.into());
        let _ = DeleteObject(brush.into());
    }
}

/// Draws the icon supersampled, as `DrawIconEx` alone gives jagged small icons.
fn draw_scaled_icon(hdc: HDC, icon: HICON, x: i32, y: i32, size: i32, bg_color: u32) {
    unsafe {
        let scaled_size = size * get_scale_factor(size);
        let hdc_scaled = CreateCompatibleDC(Some(hdc));
        let bitmap_scaled = CreateCompatibleBitmap(hdc, scaled_size, scaled_size);
        let old_bitmap = SelectObject(hdc_scaled, bitmap_scaled.into());
        let brush = CreateSolidBrush(COLORREF(bg_color));
        let _ = DrawIconEx(
            hdc_scaled,
            0,
            0,
            icon,
            scaled_size,
            scaled_size,
            0,
            Some(brush),
            DI_NORMAL,
        );
        SetStretchBltMode(hdc, HALFTONE);
        let _ = StretchBlt(
            hdc,
            x,
            y,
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

struct AppListLayout {
    rect: RECT,
    border_size: i32,
    icon_size: i32,
    icon_border: i32,
    item_size: i32,
    /// Position of the first app inside the borders.
    left: i32,
    top: i32,
    num_apps: usize,
}

impl AppListLayout {
    /// The panel is as high as the window list, so switching between them feels steady.
    fn new(monitor_rect: RECT, dpi_scale: f64, icon_size: i32, num_apps: usize) -> Self {
        let window_list = WindowListLayout::new(monitor_rect, dpi_scale, icon_size, 1, 0);
        let border_size = window_list.border_size;
        let icon_border = (ICON_BORDER_SIZE_BASE as f64 * dpi_scale) as i32;
        let monitor_width = monitor_rect.right - monitor_rect.left;
        let max_width = monitor_width - (border_size + window_list.padding) * 2;

        let icon_size = (max_width / num_apps.max(1) as i32 - icon_border * 2)
            .min(window_list.icon_size)
            .max(1);
        let item_size = icon_size + icon_border * 2;
        let items_width = item_size * num_apps as i32;
        // Leave room for the app name even if there are only one or two apps.
        let content_width = (items_width + window_list.padding * 2).max(window_list.item_width);
        let width = content_width + border_size * 2;
        let left = monitor_rect.left + (monitor_width - width) / 2;

        Self {
            rect: RECT {
                left,
                right: left + width,
                ..window_list.rect
            },
            border_size,
            icon_size,
            icon_border,
            item_size,
            left: (content_width - items_width) / 2,
            top: (window_list.item_height - item_size) / 2,
            num_apps,
        }
    }

    /// Gets the box of the app inside the borders.
    fn item_rect(&self, index: usize) -> RECT {
        let left = self.left + self.item_size * index as i32;
        RECT {
            left,
            top: self.top,
            right: left + self.item_size,
            bottom: self.top + self.item_size,
        }
    }

    fn find_item(&self, pos: POINT) -> Option<usize> {
        let x = pos.x - self.rect.left - self.border_size - self.left;
        let y = pos.y - self.rect.top - self.border_size - self.top;
        if x < 0 || y < 0 || y >= self.item_size {
            return None;
        }
        let index = (x / self.item_size) as usize;
        (index < self.num_apps).then_some(index)
    }
}

struct WindowListLayout {
    rect: RECT,
    border_size: i32,
    padding: i32,
    icon_size: i32,
    item_width: i32,
    item_height: i32,
    /// Index of the first visible window.
    first_item: usize,
    /// Number of visible windows.
    num_items: usize,
}

impl WindowListLayout {
    fn new(
        monitor_rect: RECT,
        dpi_scale: f64,
        icon_size: i32,
        num_windows: usize,
        scroll_index: usize,
    ) -> Self {
        let scale = |value: i32| (value as f64 * dpi_scale) as i32;
        let monitor_width = monitor_rect.right - monitor_rect.left;
        let monitor_height = monitor_rect.bottom - monitor_rect.top;
        let border_size = scale(WINDOW_BORDER_SIZE_BASE);
        let padding = scale(LIST_PADDING_BASE);
        let text_height = scale(LIST_TEXT_HEIGHT_BASE);

        let max_width = monitor_width - border_size * 2;
        let max_icon_height = monitor_height - border_size * 2 - padding * 3 - text_height;
        let icon_size = scale(icon_size)
            .min(max_width - padding * 2)
            .min(max_icon_height)
            .max(1);
        let item_width = scale(LIST_ITEM_WIDTH_BASE)
            .max(icon_size + padding * 2)
            .min(max_width);
        let item_height = icon_size + padding * 3 + text_height;

        let max_items = (max_width / item_width).max(1) as usize;
        let num_items = num_windows.min(max_items);
        // Keep the selected window in the middle when the list has to scroll.
        let first_item = scroll_index
            .saturating_sub(num_items / 2)
            .min(num_windows - num_items);

        let width = item_width * num_items as i32 + border_size * 2;
        let height = item_height + border_size * 2;
        let left = monitor_rect.left + (monitor_width - width) / 2;
        let top = monitor_rect.top + (monitor_height - height) / 2;

        Self {
            rect: RECT {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            border_size,
            padding,
            icon_size,
            item_width,
            item_height,
            first_item,
            num_items,
        }
    }

    fn find_item(&self, pos: POINT) -> Option<usize> {
        let x = pos.x - self.rect.left - self.border_size;
        let y = pos.y - self.rect.top - self.border_size;
        if x < 0 || y < 0 || y >= self.item_height {
            return None;
        }
        let column = (x / self.item_width) as usize;
        (column < self.num_items).then_some(self.first_item + column)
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

    #[test]
    fn test_scale_factor() {
        assert_eq!(get_scale_factor(16), SCALE_FACTOR);
        assert_eq!(get_scale_factor(64), SCALE_FACTOR);
        assert_eq!(get_scale_factor(128), 3);
        assert_eq!(get_scale_factor(512), 2);
        assert_eq!(get_scale_factor(0), SCALE_FACTOR);
    }

    #[test]
    fn test_app_list_layout_matches_window_list() {
        for dpi_scale in [1.0, 1.5, 2.0] {
            for icon_size in [16, 64, 128] {
                let window_list = WindowListLayout::new(MONITOR, dpi_scale, icon_size, 3, 0);
                for num_apps in [1, 2, 5, 60] {
                    let app_list = AppListLayout::new(MONITOR, dpi_scale, icon_size, num_apps);
                    assert_eq!(app_list.rect.top, window_list.rect.top);
                    assert_eq!(app_list.rect.bottom, window_list.rect.bottom);
                    assert!(app_list.rect.left >= MONITOR.left);
                    assert!(app_list.rect.right <= MONITOR.right);
                    if num_apps <= 5 {
                        assert_eq!(app_list.icon_size, window_list.icon_size);
                    }
                }
            }
        }
    }

    #[test]
    fn test_app_list_layout_find_item() {
        for num_apps in [1, 5, 60] {
            let layout = AppListLayout::new(MONITOR, 1.0, 64, num_apps);
            let x = layout.rect.left + layout.border_size + layout.left;
            let y = layout.rect.top + layout.border_size + layout.top;
            let last = num_apps as i32 - 1;
            let find = |x, y| layout.find_item(POINT { x, y });
            assert_eq!(find(x, y), Some(0));
            assert_eq!(find(x + layout.item_size * last, y), Some(num_apps - 1));
            assert_eq!(find(x - 1, y), None);
            assert_eq!(find(x, y - 1), None);
            assert_eq!(find(x + layout.item_size * num_apps as i32, y), None);
            assert_eq!(find(x, y + layout.item_size), None);
        }
    }

    #[test]
    fn test_window_list_layout_fits_monitor() {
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
                    for num_windows in [1, 2, 9, 200] {
                        let layout = WindowListLayout::new(
                            monitor_rect,
                            dpi_scale,
                            icon_size,
                            num_windows,
                            0,
                        );
                        assert!(layout.rect.left >= monitor_rect.left);
                        assert!(layout.rect.right <= monitor_rect.right);
                        assert!(layout.rect.top >= monitor_rect.top);
                        assert!(layout.rect.bottom <= monitor_rect.bottom);
                    }
                }
            }
        }
    }

    #[test]
    fn test_window_list_layout_shows_selected_window() {
        for num_windows in [1, 2, 9, 10, 200] {
            for index in 0..num_windows {
                let layout = WindowListLayout::new(MONITOR, 1.0, 64, num_windows, index);
                assert!(layout.first_item <= index);
                assert!(index < layout.first_item + layout.num_items);
                assert!(layout.first_item + layout.num_items <= num_windows);
            }
        }
    }

    #[test]
    fn test_window_list_layout_find_item() {
        let layout = WindowListLayout::new(MONITOR, 1.0, 64, 200, 100);
        let x = layout.rect.left + layout.border_size;
        let y = layout.rect.top + layout.border_size;
        let find = |x, y| layout.find_item(POINT { x, y });
        assert_eq!(find(x, y), Some(layout.first_item));
        assert_eq!(
            find(x + layout.item_width * 2, y),
            Some(layout.first_item + 2)
        );
        assert_eq!(find(x - 1, y), None);
        assert_eq!(find(x, y - 1), None);
        assert_eq!(find(layout.rect.right, y), None);
        assert_eq!(find(x, layout.rect.bottom), None);
    }
}
