//! Draws the whole launcher with Direct2D. Coordinates are device independent pixels.

use std::collections::HashMap;
use std::rc::Rc;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::icons::{cache_key, Pixels};
use crate::results::{self, Item, Kind};

pub const WIDTH: f32 = 760.0;
pub const HEIGHT: f32 = 488.0;
const HEADER: f32 = 66.0;
const FOOTER: f32 = 36.0;
const ROW: f32 = 46.0;
const SECTION: f32 = 28.0;
const LIST_WITH_PREVIEW: f32 = 452.0;
const MIN_HEIGHT: f32 = 170.0;

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: u32,
    pub panel: u32,
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub faint: u32,
    pub accent: u32,
    pub selected: u32,
    pub warn: u32,
    pub dark: bool,
}

pub const DARK: Theme = Theme {
    bg: 0x15161C,
    panel: 0x1B1D25,
    line: 0x2A2D39,
    text: 0xF3F4F8,
    muted: 0x9298AC,
    faint: 0x626879,
    accent: 0x6E9BFF,
    selected: 0x262D45,
    warn: 0xFF7A70,
    dark: true,
};

pub const LIGHT: Theme = Theme {
    bg: 0xFBFCFE,
    panel: 0xF2F4F9,
    line: 0xE1E5EE,
    text: 0x171A22,
    muted: 0x5C6377,
    faint: 0x8E95A8,
    accent: 0x2F5FE8,
    selected: 0xE3EAFD,
    warn: 0xC4362C,
    dark: false,
};

pub struct MenuView<'a> {
    pub actions: &'a [(&'static str, &'static str, Option<char>)],
    pub active: usize,
}

pub struct View<'a> {
    pub theme: Theme,
    pub query: &'a [char],
    pub caret: usize,
    pub anchor: usize,
    pub caret_visible: bool,
    pub items: &'a [Item],
    pub active: usize,
    pub scroll: f32,
    /// The active item is waiting for a second Enter.
    pub confirming: bool,
    pub menu: Option<MenuView<'a>>,
    pub status: &'a str,
    pub preview_size: Option<u64>,
    /// Current window height; it follows the number of results.
    pub height: f32,
    /// Top of the selection highlight in list coordinates; it slides between rows.
    pub highlight: f32,
}

pub fn mode_label(query: &[char]) -> Option<&'static str> {
    let first = *query.first()?;
    let second = query.get(1).copied();
    Some(match first {
        '<' => "Files",
        '.' => "Apps",
        '*' => "Clipboard",
        '@' => "Windows",
        '^' => "Bookmarks",
        '"' => "In files",
        '=' => "Calculator",
        '%' if second == Some('%') => "Units",
        '$' => "Settings",
        '>' => "Command",
        ':' => "Registry",
        '!' if second == Some('!') => "Recent",
        '!' => "Services",
        '#' => "Hash",
        '?' => "Web",
        '/' => "Preferences",
        _ => return None,
    })
}

fn has_preview(item: Option<&Item>) -> bool {
    matches!(item.map(|i| &i.kind), Some(Kind::File { .. } | Kind::Value { .. } | Kind::Clip { .. }))
}

/// Top of every row (content coordinates) and the total content height.
fn layout(items: &[Item]) -> (Vec<(f32, bool)>, f32) {
    let mut y = 4.0;
    let mut previous = "";
    let rows = items
        .iter()
        .map(|item| {
            let header = item.section != previous;
            previous = item.section;
            if header {
                y += SECTION;
            }
            let top = y;
            y += ROW;
            (top, header)
        })
        .collect();
    (rows, y + 6.0)
}

fn list_height() -> f32 {
    HEIGHT - HEADER - FOOTER
}

/// How tall the window wants to be. The preview and the actions menu need the full height.
pub fn wanted_height(items: &[Item], active: usize, menu: bool) -> f32 {
    if menu || has_preview(items.get(active)) {
        return HEIGHT;
    }
    (HEADER + layout(items).1 + FOOTER).clamp(MIN_HEIGHT, HEIGHT)
}

pub fn row_top(items: &[Item], active: usize) -> f32 {
    layout(items).0.get(active).map_or(0.0, |r| r.0)
}

pub fn on_footer(height: f32, y: f32) -> bool {
    y > height - FOOTER
}

/// Scroll offset that keeps the active row (and its section header) on screen.
pub fn scroll_to(items: &[Item], active: usize, scroll: f32) -> f32 {
    let (rows, total) = layout(items);
    let Some(&(top, header)) = rows.get(active) else { return 0.0 };
    let first = if header { top - SECTION - 4.0 } else { top };
    let view = list_height();
    let mut s = scroll;
    if first < s {
        s = first;
    }
    if top + ROW + 6.0 > s + view {
        s = top + ROW + 6.0 - view;
    }
    s.clamp(0.0, (total - view).max(0.0))
}

pub fn row_at(items: &[Item], scroll: f32, x: f32, y: f32, active: usize) -> Option<usize> {
    let width = if has_preview(items.get(active)) { LIST_WITH_PREVIEW } else { WIDTH };
    if x < 0.0 || x > width || y < HEADER || y > HEIGHT - FOOTER {
        return None;
    }
    let content = y - HEADER + scroll;
    layout(items).0.iter().position(|&(top, _)| content >= top && content < top + ROW)
}

fn menu_rect(count: usize) -> D2D_RECT_F {
    let h = 12.0 + count as f32 * 34.0;
    rect(WIDTH - 292.0, HEIGHT - FOOTER - h - 8.0, 280.0, h)
}

pub fn menu_at(count: usize, x: f32, y: f32) -> Option<usize> {
    let r = menu_rect(count);
    if x < r.left || x > r.right || y < r.top + 6.0 || y > r.bottom - 6.0 {
        return None;
    }
    Some((((y - r.top - 6.0) / 34.0) as usize).min(count.saturating_sub(1)))
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    Query,
    Title,
    Small,
    Tiny,
    Header,
    Hero,
    Body,
    Glyph,
    GlyphLarge,
}

pub struct Renderer {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    fonts: HashMap<Font, IDWriteTextFormat>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
}

pub struct Painter<'a> {
    r: &'a Renderer,
    t: &'a ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
}

impl Painter<'_> {
    pub fn paint(&self, rgb: u32, a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color(rgb, a)) };
        &self.brush
    }

    pub fn fill(&self, r: D2D_RECT_F, rgb: u32, a: f32) {
        unsafe { self.t.FillRectangle(&r, self.paint(rgb, a)) }
    }

    pub fn round(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        unsafe { self.t.FillRoundedRectangle(&rr, self.paint(rgb, a)) }
    }

    pub fn outline(&self, r: D2D_RECT_F, radius: f32, rgb: u32) {
        let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius };
        unsafe { self.t.DrawRoundedRectangle(&rr, self.paint(rgb, 1.0), 1.0, None) }
    }

    pub fn layout(&self, text: &str, font: Font, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe { self.r.dwrite.CreateTextLayout(&wide, &self.r.fonts[&font], w.max(0.0), h).ok() }
    }

    fn draw(&self, layout: &IDWriteTextLayout, x: f32, y: f32, rgb: u32) {
        unsafe {
            self.t.DrawTextLayout(
                D2D_POINT_2F { x, y },
                layout,
                self.paint(rgb, 1.0),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            )
        }
    }

    /// Single line, vertically centred, trimmed with an ellipsis.
    pub fn text(&self, text: &str, font: Font, r: D2D_RECT_F, rgb: u32) -> f32 {
        let Some(l) = self.layout(text, font, r.right - r.left, r.bottom - r.top) else { return 0.0 };
        self.trim(&l, font);
        self.draw(&l, r.left, r.top, rgb);
        width_of(&l)
    }

    fn trim(&self, l: &IDWriteTextLayout, font: Font) {
        unsafe {
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if let Ok(sign) = self.r.dwrite.CreateEllipsisTrimmingSign(&self.r.fonts[&font]) {
                let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                let _ = l.SetTrimming(&trimming, &sign);
            }
        }
    }

    pub fn wrapped(&self, text: &str, font: Font, r: D2D_RECT_F, rgb: u32) -> f32 {
        let Some(l) = self.layout(text, font, r.right - r.left, r.bottom - r.top) else { return 0.0 };
        unsafe {
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        }
        self.draw(&l, r.left, r.top, rgb);
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = l.GetMetrics(&mut m);
        }
        m.height.min(r.bottom - r.top)
    }

    pub fn centered(&self, text: &str, font: Font, r: D2D_RECT_F, rgb: u32) {
        let Some(l) = self.layout(text, font, r.right - r.left, r.bottom - r.top) else { return };
        unsafe {
            let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        self.draw(&l, r.left, r.top, rgb);
    }

    /// A key cap; returns its width.
    fn key(&self, label: &str, x: f32, y: f32, theme: &Theme) -> f32 {
        let w = self.layout(label, Font::Tiny, 200.0, 18.0).map_or(20.0, |l| width_of(&l) + 12.0).max(22.0);
        self.round(rect(x, y, w, 18.0), 4.0, theme.line, 1.0);
        self.centered(label, Font::Tiny, rect(x, y - 0.5, w, 18.0), theme.muted);
        w
    }

    fn icon(&self, item: &Item, r: D2D_RECT_F, theme: &Theme, large: bool) {
        if let Some(source) = item.icon_source() {
            if let Some(Some(bitmap)) = self.r.bitmaps.get(&cache_key(source)) {
                unsafe { self.t.DrawBitmap(bitmap, Some(&r), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
                return;
            }
        }
        let font = if large { Font::GlyphLarge } else { Font::Glyph };
        if !large {
            self.round(r, 7.0, theme.line, 0.75);
        }
        self.centered(&item.glyph.to_string(), font, r, theme.accent);
    }
}

pub fn width_of(l: &IDWriteTextLayout) -> f32 {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = l.GetMetrics(&mut m);
    }
    m.widthIncludingTrailingWhitespace
}

impl Renderer {
    pub fn painter<'a>(&'a self, t: &'a ID2D1RenderTarget) -> Result<Painter<'a>> {
        let brush = unsafe { t.CreateSolidColorBrush(&color(0, 1.0), None)? };
        Ok(Painter { r: self, t, brush })
    }

    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let mut collection: Option<IDWriteFontCollection> = None;
            dwrite.GetSystemFontCollection(&mut collection, false)?;
            let has = |name: PCWSTR| {
                let (mut index, mut found) = (0u32, BOOL(0));
                collection.as_ref().is_some_and(|c| c.FindFamilyName(name, &mut index, &mut found).is_ok() && found.as_bool())
            };
            let pick = |preferred: PCWSTR, fallback: PCWSTR| if has(preferred) { preferred } else { fallback };
            let text = pick(w!("Segoe UI Variable Text"), w!("Segoe UI"));
            let display = pick(w!("Segoe UI Variable Display"), w!("Segoe UI"));
            let glyphs = pick(w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets"));

            let mut fonts = HashMap::new();
            for (font, family, size, weight) in [
                (Font::Query, display, 21.0, DWRITE_FONT_WEIGHT_NORMAL),
                (Font::Title, text, 14.0, DWRITE_FONT_WEIGHT_NORMAL),
                (Font::Small, text, 12.0, DWRITE_FONT_WEIGHT_NORMAL),
                (Font::Tiny, text, 11.0, DWRITE_FONT_WEIGHT_NORMAL),
                (Font::Header, text, 11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD),
                (Font::Hero, display, 32.0, DWRITE_FONT_WEIGHT_SEMI_BOLD),
                (Font::Body, text, 13.0, DWRITE_FONT_WEIGHT_NORMAL),
                (Font::Glyph, glyphs, 16.0, DWRITE_FONT_WEIGHT_NORMAL),
                (Font::GlyphLarge, glyphs, 34.0, DWRITE_FONT_WEIGHT_NORMAL),
            ] {
                let format = dwrite.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                fonts.insert(font, format);
            }
            Ok(Renderer { d2d, dwrite, fonts, bitmaps: HashMap::new() })
        }
    }

    /// A software target: no Direct3D device, so no graphics driver gets loaded into the process.
    pub fn window_target(&self, hwnd: HWND, dpi: f32) -> Result<ID2D1HwndRenderTarget> {
        unsafe {
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let size = D2D_SIZE_U { width: (r.right - r.left).max(1) as u32, height: (r.bottom - r.top).max(1) as u32 };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: size, ..Default::default() };
            self.d2d.CreateHwndRenderTarget(&props, &hwnd_props)
        }
    }

    /// Device bitmaps belong to one render target; drop them with it.
    pub fn forget_bitmaps(&mut self) {
        self.bitmaps.clear();
    }

    pub fn add_icons(&mut self, target: &ID2D1RenderTarget, items: &[Item], cache: &HashMap<String, Option<Rc<Pixels>>>) {
        for source in items.iter().filter_map(Item::icon_source) {
            let key = cache_key(source);
            if self.bitmaps.contains_key(&key) {
                continue;
            }
            let Some(Some(px)) = cache.get(&key) else { continue };
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bitmap = unsafe {
                target.CreateBitmap(
                    D2D_SIZE_U { width: px.width, height: px.height },
                    Some(px.data.as_ptr() as *const _),
                    px.width * 4,
                    &props,
                )
            };
            self.bitmaps.insert(key, bitmap.ok());
        }
    }

    /// Draws one frame between the caller's BeginDraw and EndDraw. `origin` offsets the window (media rendering).
    pub fn draw(&self, target: &ID2D1RenderTarget, view: &View) -> Result<()> {
        let p = self.painter(target)?;
        let th = &view.theme;
        p.fill(rect(0.0, 0.0, WIDTH, view.height), th.bg, 1.0);
        self.header(&p, view);
        self.list(&p, view);
        self.footer(&p, view);
        if let Some(menu) = &view.menu {
            let r = menu_rect(menu.actions.len());
            p.fill(rect(0.0, HEADER, WIDTH, list_height()), th.bg, 0.55);
            p.round(r, 10.0, th.panel, 1.0);
            p.outline(r, 10.0, th.line);
            for (i, (_, label, key)) in menu.actions.iter().enumerate() {
                let y = r.top + 6.0 + i as f32 * 34.0;
                if i == menu.active {
                    p.round(rect(r.left + 6.0, y, 268.0, 34.0), 6.0, th.selected, 1.0);
                }
                p.text(label, Font::Body, rect(r.left + 16.0, y, 180.0, 34.0), th.text);
                let hint = key.map_or("Enter".to_string(), |k| format!("Ctrl {k}"));
                let w = p.layout(&hint, Font::Tiny, 100.0, 18.0).map_or(30.0, |l| width_of(&l) + 12.0).max(22.0);
                p.key(&hint, r.right - 14.0 - w, y + 8.0, th);
            }
        }
        Ok(())
    }

    fn header(&self, p: &Painter, view: &View) {
        let th = &view.theme;
        // Search glyph.
        unsafe {
            let ring = D2D1_ELLIPSE { point: D2D_POINT_2F { x: 31.0, y: 31.0 }, radiusX: 8.0, radiusY: 8.0 };
            p.t.DrawEllipse(&ring, p.paint(th.accent, 1.0), 2.2, None);
            p.t.DrawLine(D2D_POINT_2F { x: 37.0, y: 37.0 }, D2D_POINT_2F { x: 42.5, y: 42.5 }, p.paint(th.accent, 1.0), 2.6, None);
        }
        let mode = mode_label(view.query);
        let chip = mode.and_then(|m| p.layout(m, Font::Header, 160.0, 24.0).map(|l| width_of(&l) + 20.0)).unwrap_or(0.0);
        if let Some(m) = mode {
            let r = rect(WIDTH - chip - 20.0, 21.0, chip, 24.0);
            p.round(r, 12.0, th.selected, 1.0);
            p.centered(m, Font::Header, r, th.accent);
        }

        let (x, y, w, h) = (58.0, 12.0, WIDTH - 58.0 - chip - 32.0, 42.0);
        if view.query.is_empty() {
            p.text("Search apps, files and settings", Font::Query, rect(x + 2.0, y, w, h), th.faint);
        }
        let text: String = view.query.iter().collect();
        let Some(layout) = p.layout(&text, Font::Query, 4000.0, h) else { return };
        unsafe {
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        let at = |chars: usize| {
            let units: usize = view.query[..chars.min(view.query.len())].iter().map(|c| c.len_utf16()).sum();
            let (mut px, mut py) = (0.0f32, 0.0f32);
            let mut metrics = DWRITE_HIT_TEST_METRICS::default();
            unsafe {
                let _ = layout.HitTestTextPosition(units as u32, false, &mut px, &mut py, &mut metrics);
            }
            px
        };
        let caret = at(view.caret);
        // Keep the caret visible when the text is wider than the box.
        let shift = (caret - w + 4.0).max(0.0);
        unsafe { p.t.PushAxisAlignedClip(&rect(x - 1.0, y, w + 4.0, h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        if view.anchor != view.caret {
            let (a, b) = (at(view.anchor), caret);
            p.fill(rect(x + a.min(b) - shift, y + 7.0, (a - b).abs(), 28.0), th.accent, 0.32);
        }
        p.draw(&layout, x - shift, y, th.text);
        if view.caret_visible {
            p.fill(rect(x + caret - shift, y + 9.0, 1.6, 24.0), th.accent, 1.0);
        }
        unsafe { p.t.PopAxisAlignedClip() };
        p.fill(rect(0.0, HEADER - 1.0, WIDTH, 1.0), th.line, 1.0);
    }

    fn list(&self, p: &Painter, view: &View) {
        let th = &view.theme;
        let active = view.items.get(view.active);
        let preview = has_preview(active);
        let width = if preview { LIST_WITH_PREVIEW } else { WIDTH };
        let view_h = view.height - HEADER - FOOTER;
        unsafe { p.t.PushAxisAlignedClip(&rect(0.0, HEADER, width, view_h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        if view.items.is_empty() {
            p.centered("Nothing found", Font::Title, rect(0.0, HEADER, width, view_h), th.muted);
        } else {
            let y = HEADER + view.highlight - view.scroll;
            p.round(rect(10.0, y + 1.0, width - 20.0, ROW - 2.0), 8.0, th.selected, 1.0);
            p.round(rect(10.0, y + 13.0, 3.0, ROW - 26.0), 1.5, th.accent, 1.0);
        }
        let (rows, total) = layout(view.items);
        for (i, (item, &(top, header))) in view.items.iter().zip(&rows).enumerate() {
            let y = HEADER + top - view.scroll;
            if y + ROW < HEADER || y - SECTION > HEIGHT - FOOTER {
                continue;
            }
            if header {
                p.text(item.section, Font::Header, rect(22.0, y - SECTION + 2.0, width - 44.0, SECTION - 2.0), th.faint);
            }
            let selected = i == view.active;
            p.icon(item, rect(23.0, y + 9.0, 28.0, 28.0), th, false);

            let confirming = selected && view.confirming;
            let mut right = width - 22.0;
            if let Kind::Toggle { on, .. } = item.kind {
                let r = rect(right - 36.0, y + 14.0, 36.0, 18.0);
                p.round(r, 9.0, if on { th.accent } else { th.line }, 1.0);
                p.round(rect(if on { r.right - 16.0 } else { r.left + 2.0 }, r.top + 2.0, 14.0, 14.0), 7.0, if on { 0xFFFFFF } else { th.muted }, 1.0);
                right -= 48.0;
            } else if selected && !matches!(item.kind, Kind::Info) {
                right -= p.key("Enter", right - 40.0, y + 14.0, th).max(40.0) + 10.0;
            }

            let tx = 64.0;
            let tw = right - tx;
            if let Some(l) = p.layout(&item.title, Font::Title, tw, 20.0) {
                p.trim(&l, Font::Title);
                let chars: Vec<char> = item.title.chars().collect();
                for &(a, b) in &item.ranges {
                    if a >= chars.len() {
                        continue;
                    }
                    let start: usize = chars[..a].iter().map(|c| c.len_utf16()).sum();
                    let len: usize = chars[a..b.min(chars.len())].iter().map(|c| c.len_utf16()).sum();
                    let range = DWRITE_TEXT_RANGE { startPosition: start as u32, length: len as u32 };
                    unsafe {
                        let _ = l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
                        if let Ok(accent) = p.t.CreateSolidColorBrush(&color(th.accent, 1.0), None) {
                            let _ = l.SetDrawingEffect(&accent, range);
                        }
                    }
                }
                p.draw(&l, tx, y + 4.0, th.text);
            }
            let (sub, sub_color) = if confirming {
                ("Press Enter again to confirm", th.warn)
            } else {
                (item.subtitle.as_str(), th.muted)
            };
            p.text(sub, Font::Small, rect(tx, y + 23.0, tw, 18.0), sub_color);
        }
        unsafe { p.t.PopAxisAlignedClip() };

        if total > view_h && view.height >= HEIGHT {
            let h = (view_h * view_h / total).max(24.0);
            let y = HEADER + (view_h - h) * (view.scroll / (total - view_h)).clamp(0.0, 1.0);
            p.round(rect(width - 6.0, y + 2.0, 3.0, h - 4.0), 1.5, th.line, 1.0);
        }
        if preview {
            if let Some(item) = active {
                self.preview(p, view, item);
            }
        }
    }

    fn preview(&self, p: &Painter, view: &View, item: &Item) {
        let th = &view.theme;
        let x = LIST_WITH_PREVIEW;
        let w = WIDTH - x;
        p.fill(rect(x, HEADER, w, list_height()), th.panel, 1.0);
        p.fill(rect(x, HEADER, 1.0, list_height()), th.line, 1.0);
        let (left, inner) = (x + 22.0, w - 44.0);
        let bottom = HEIGHT - FOOTER - 14.0;
        match &item.kind {
            Kind::File { path, is_dir, mtime } => {
                p.icon(item, rect(x + w / 2.0 - 32.0, HEADER + 28.0, 64.0, 64.0), th, true);
                let mut y = HEADER + 108.0;
                y += p.wrapped(&item.title, Font::Title, rect(left, y, inner, 58.0), th.text) + 14.0;
                let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_uppercase());
                let kind = if *is_dir { "Folder".to_string() } else { ext.map_or("File".into(), |e| format!("{e} file")) };
                let mut rows = vec![("Type", kind)];
                if let Some(size) = view.preview_size {
                    rows.push(("Size", results::format_size(size)));
                }
                if *mtime > 0 {
                    rows.push(("Modified", format!("{} {}", results::format_date(*mtime), results::format_time(*mtime))));
                }
                for (label, value) in rows {
                    p.text(label, Font::Small, rect(left, y, 70.0, 22.0), th.faint);
                    p.text(&value, Font::Small, rect(left + 72.0, y, inner - 72.0, 22.0), th.muted);
                    y += 22.0;
                }
                y += 8.0;
                if bottom - y > 18.0 {
                    p.wrapped(path, Font::Small, rect(left, y, inner, bottom - y), th.faint);
                }
            }
            Kind::Value { expression, .. } => {
                let value = &item.title;
                let y = HEADER + 70.0;
                p.wrapped(&format!("{expression} ="), Font::Body, rect(left, y, inner, 54.0), th.muted);
                let font = if value.chars().count() > 14 { Font::Title } else { Font::Hero };
                p.wrapped(value, font, rect(left, y + 62.0, inner, 140.0), th.text);
                p.text("Enter copies the result", Font::Small, rect(left, bottom - 22.0, inner, 22.0), th.faint);
            }
            Kind::Clip { text, .. } => {
                let shown: String = text.chars().take(900).collect();
                p.wrapped(&shown, Font::Body, rect(left, HEADER + 18.0, inner, list_height() - 60.0), th.text);
                p.text(&format!("{} characters · Enter pastes", text.chars().count()), Font::Small, rect(left, bottom - 18.0, inner, 22.0), th.faint);
            }
            _ => {}
        }
    }

    fn footer(&self, p: &Painter, view: &View) {
        let th = &view.theme;
        let y = view.height - FOOTER;
        p.fill(rect(0.0, y, WIDTH, FOOTER), th.panel, 1.0);
        p.fill(rect(0.0, y, WIDTH, 1.0), th.line, 1.0);
        let mut x = 16.0;
        for (key, label) in [("↑↓", "Move"), ("Enter", "Open"), ("Esc", if view.query.is_empty() { "Close" } else { "Clear" })] {
            x += p.key(key, x, y + 9.0, th) + 6.0;
            x += p.text(label, Font::Tiny, rect(x, y, 80.0, FOOTER), th.muted) + 16.0;
        }
        let kx = WIDTH - 62.0;
        p.key("Ctrl K", kx, y + 9.0, th);
        p.text("Actions", Font::Tiny, rect(kx - 48.0, y, 46.0, FOOTER), th.muted);
        if let Some(l) = p.layout(view.status, Font::Tiny, 300.0, FOOTER) {
            p.trim(&l, Font::Tiny);
            let w = width_of(&l);
            p.draw(&l, kx - 68.0 - w, y, th.faint);
        }
    }
}
