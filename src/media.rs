//! Developer tool: renders Store screenshots and the trailer from the real UI code with made-up demo data, so no
//! personal file names ever appear. Build with `--features media`, run `blinkseek --media <folder>`.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;

use windows::core::{w, Result};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use crate::apps::App;
use crate::icons::{self, cache_key, Pixels};
use crate::index::{now_unix, FileHit};
use crate::render::{self, color, MenuView, Renderer, Theme, View, DARK, LIGHT};
use crate::results::{self, Context, Item};
use crate::settings::Settings;
use crate::store::{Clip, Usage};

const W: u32 = 1920;
const H: u32 = 1080;
const SCALE: f32 = 1.66;

fn app(name: &str, id: &str, exe: &str) -> App {
    App { name: name.into(), target: format!("shell:AppsFolder\\{id}"), exe: exe.into(), ..Default::default() }
}

fn demo_apps() -> Vec<App> {
    vec![
        app("Calculator", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "calc"),
        app("Notepad", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App", "notepad"),
        app("Paint", "Microsoft.Paint_8wekyb3d8bbwe!App", "mspaint"),
        app("Photos", "Microsoft.Windows.Photos_8wekyb3d8bbwe!App", "photos"),
        app("Snipping Tool", "Microsoft.ScreenSketch_8wekyb3d8bbwe!App", "snippingtool"),
        app("Settings", "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel", "settings"),
        app("Terminal", "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", "wt"),
        app("Clock", "Microsoft.WindowsAlarms_8wekyb3d8bbwe!App", "clock"),
    ]
}

const DEMO_FILES: &[(&str, bool, u64, u32)] = &[
    ("C:\\Users\\sam\\Documents\\Budget 2026.xlsx", false, 48_211, 0),
    ("D:\\Work\\Client A\\budget-proposal.pdf", false, 1_284_906, 2),
    ("E:\\Archive\\2025\\Budget 2025 final.xlsx", false, 52_880, 340),
    ("C:\\Users\\sam\\Downloads\\budget template.docx", false, 23_552, 9),
    ("D:\\Work\\Budgets", true, 0, 4),
    ("E:\\Photos\\Trip to Goa\\budget notes.txt", false, 1_204, 60),
    ("D:\\Projects\\garden\\budget.md", false, 2_960, 20),
];

fn demo_files(query: &str) -> Vec<FileHit> {
    let needle = query.trim().trim_start_matches('<').trim().to_lowercase();
    if needle.chars().count() < 2 {
        return Vec::new();
    }
    DEMO_FILES
        .iter()
        .enumerate()
        .filter_map(|(i, &(path, is_dir, _, age))| {
            let name = path.rsplit('\\').next()?;
            name.to_lowercase().contains(&needle).then(|| FileHit {
                name: name.into(),
                path: path.into(),
                is_dir,
                mtime: now_unix() - age * 86_400 - 3_600,
                score: 7000 - i as i32 * 100,
            })
        })
        .collect()
}

/// Real shell icons, taken from throwaway sample files of each type.
fn demo_icons() -> HashMap<String, Option<Rc<Pixels>>> {
    let dir = std::env::temp_dir().join("blinkseek-media-samples");
    let _ = std::fs::create_dir_all(dir.join("folder"));
    let mut map = HashMap::new();
    for a in demo_apps() {
        map.insert(cache_key(&a.target), icons::extract(&a.target).map(Rc::new));
    }
    for &(path, is_dir, _, _) in DEMO_FILES {
        let sample = if is_dir {
            dir.join("folder")
        } else {
            let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("txt");
            let file = dir.join(format!("sample.{ext}"));
            let _ = std::fs::write(&file, "x");
            file
        };
        map.insert(cache_key(path), icons::extract(&sample.to_string_lossy()).map(Rc::new));
    }
    let _ = std::fs::remove_dir_all(dir);
    map
}

fn demo_clips() -> Vec<Clip> {
    [
        "https://meet.example.com/standup-room",
        "42 Lakeview Road, Flat 3B",
        "Thanks, I'll send the revised draft by Friday.",
        "git switch -c fix/login-button",
        "#6E9BFF",
        "SELECT name, total FROM orders WHERE total > 500;",
    ]
    .iter()
    .enumerate()
    .map(|(i, t)| Clip { text: t.to_string(), time: now_unix() - i as u32 * 900 })
    .collect()
}

struct Scene<'a> {
    headline: &'a str,
    sub: &'a str,
    query: &'a str,
    active: usize,
    light: bool,
    menu: bool,
}

struct Studio {
    renderer: Renderer,
    bitmap: IWICBitmap,
    target: ID2D1RenderTarget,
    headline: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    icons: HashMap<String, Option<Rc<Pixels>>>,
    apps: Vec<App>,
    clips: Vec<Clip>,
}

impl Studio {
    fn new() -> Result<Self> {
        unsafe {
            let renderer = Renderer::new()?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let bitmap = wic.CreateBitmap(W, H, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES { dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let target = renderer.d2d.CreateWicBitmapRenderTarget(&bitmap, &props)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let format = |size: f32, weight| -> Result<IDWriteTextFormat> {
                let f = renderer.dwrite.CreateTextFormat(
                    w!("Segoe UI Variable Display"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(f)
            };
            let headline = format(60.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let sub = format(28.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            Ok(Studio { renderer, bitmap, target, headline, sub, icons: demo_icons(), apps: demo_apps(), clips: demo_clips() })
        }
    }

    fn text(&self, text: &str, format: &IDWriteTextFormat, top: f32, height: f32, rgb: u32) -> Result<()> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let r = D2D_RECT_F { left: 0.0, top, right: W as f32, bottom: top + height };
        unsafe {
            let brush = self.target.CreateSolidColorBrush(&color(rgb, 1.0), None)?;
            self.target.DrawText(&wide, format, &r, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
        Ok(())
    }

    fn background(&self) -> Result<()> {
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: color(0x1B2A63, 1.0) },
                D2D1_GRADIENT_STOP { position: 0.6, color: color(0x101433, 1.0) },
                D2D1_GRADIENT_STOP { position: 1.0, color: color(0x0A0B18, 1.0) },
            ];
            let collection = self.target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let brush = self.target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: D2D_POINT_2F { x: 0.0, y: 0.0 },
                    endPoint: D2D_POINT_2F { x: W as f32 * 0.7, y: H as f32 },
                },
                None,
                &collection,
            )?;
            self.target.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: W as f32, bottom: H as f32 }, &brush);
        }
        Ok(())
    }

    fn items(&mut self, scene: &Scene, settings: &Settings) -> Vec<Item> {
        let usage = Usage::default();
        let files = demo_files(scene.query);
        results::build(&Context {
            query: scene.query,
            apps: &self.apps,
            files: &files,
            services: &[],
            clips: &self.clips,
            usage: &usage,
            settings,
            autostart: true,
            hashes: ("", ""),
            first_run: false,
            windows: &[],
            bookmarks: &[],
            contents: &[],
            contents_busy: false,
            period: 0,
        })
    }

    /// Renders one frame and returns it as BGRA pixels.
    fn frame(&mut self, scene: &Scene) -> Result<Vec<u8>> {
        let theme: Theme = if scene.light { LIGHT } else { DARK };
        let settings = Settings::default();
        let items = self.items(scene, &settings);
        let query: Vec<char> = scene.query.chars().collect();
        let active = scene.active.min(items.len().saturating_sub(1));
        let actions = items.get(active).map(Item::actions).unwrap_or_default();
        let size = items.get(active).and_then(|i| match &i.kind {
            results::Kind::File { path, .. } => DEMO_FILES.iter().find(|f| f.0 == path && !f.1).map(|f| f.2),
            _ => None,
        });
        let view = View {
            theme,
            query: &query,
            caret: query.len(),
            anchor: query.len(),
            caret_visible: true,
            items: &items,
            active,
            scroll: render::scroll_to(&items, active, 0.0),
            confirming: false,
            menu: scene.menu.then_some(MenuView { actions: &actions, active: 1 }),
            status: "Searching C:  D:  E:",
            preview_size: size,
            height: render::HEIGHT,
            highlight: render::row_top(&items, active),
        };
        let (width, height) = (render::WIDTH * SCALE, render::HEIGHT * SCALE);
        let (x, y) = ((W as f32 - width) / 2.0, 232.0);
        unsafe {
            self.target.BeginDraw();
            self.background()?;
            self.text(scene.headline, &self.headline, 48.0, 90.0, 0xFFFFFF)?;
            self.text(scene.sub, &self.sub, 140.0, 48.0, 0xB4BEEA)?;
            // Soft shadow.
            let shadow = self.target.CreateSolidColorBrush(&color(0x000000, 0.055), None)?;
            for i in (1..=10).rev() {
                let g = i as f32 * 4.0;
                let r = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: x - g, top: y - g + 14.0, right: x + width + g, bottom: y + height + g + 14.0 },
                    radiusX: 16.0 + g,
                    radiusY: 16.0 + g,
                };
                self.target.FillRoundedRectangle(&r, &shadow);
            }
            self.target.SetTransform(&Matrix3x2 { M11: SCALE, M12: 0.0, M21: 0.0, M22: SCALE, M31: x, M32: y });
            let bounds = D2D_RECT_F { left: 0.0, top: 0.0, right: render::WIDTH, bottom: render::HEIGHT };
            let mask = self.renderer.d2d.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: bounds, radiusX: 10.0, radiusY: 10.0 })?;
            let layer = D2D1_LAYER_PARAMETERS {
                contentBounds: bounds,
                geometricMask: std::mem::ManuallyDrop::new(Some(windows::core::Interface::cast(&mask)?)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            let handle = self.target.CreateLayer(None)?;
            self.target.PushLayer(&layer, &handle);
            drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
            self.renderer.add_icons(&self.target, &items, &self.icons);
            self.renderer.draw(&self.target, &view)?;
            self.target.PopLayer();
            let line = self.target.CreateSolidColorBrush(&color(theme.line, 1.0), None)?;
            self.target.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: bounds, radiusX: 10.0, radiusY: 10.0 }, &line, 1.0, None);
            self.target.SetTransform(&Matrix3x2::identity());
            self.target.EndDraw(None, None)?;

            let mut pixels = vec![0u8; (W * H * 4) as usize];
            self.bitmap.CopyPixels(std::ptr::null(), W * 4, &mut pixels)?;
            Ok(pixels)
        }
    }
}

fn ffmpeg(args: &[&str]) -> std::io::Result<std::process::Child> {
    Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", "1920x1080"])
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
}

const SHOTS: &[(&str, Scene)] = &[
    ("1-every-drive", Scene { headline: "Find any file, on any drive", sub: "C:, D:, E: and the USB stick. Results land as you type.", query: "budget", active: 0, light: false, menu: false }),
    ("2-apps", Scene { headline: "Open apps in a blink", sub: "Names, initials, even typos.", query: "pa", active: 0, light: false, menu: false }),
    ("3-answers", Scene { headline: "Quick maths, no calculator window", sub: "Sums, percentages and unit conversions answer themselves.", query: "= 18% of 2450", active: 0, light: false, menu: false }),
    ("4-clipboard", Scene { headline: "That thing you copied earlier", sub: "Your last 50 copies, kept on your PC only.", query: "*", active: 2, light: false, menu: false }),
    ("5-actions", Scene { headline: "Do more with Ctrl+K", sub: "Show in folder, copy the path, run as administrator.", query: "< budget", active: 1, light: false, menu: true }),
    ("6-light", Scene { headline: "Light or dark, your call", sub: "Windows settings are a few keys away.", query: "$ blue", active: 0, light: true, menu: false }),
];

/// (headline, sub, query typed one key at a time, light theme, seconds to hold)
const TRAILER: &[(&str, &str, &str, bool, f32)] = &[
    ("Blinkseek", "Press Ctrl+Alt+Space. Start typing.", "", false, 2.4),
    ("Find any file, on any drive", "Results land as you type.", "budget", false, 2.6),
    ("Open apps in a blink", "Names, initials, even typos.", "calcualtor", false, 2.2),
    ("Answers without opening anything", "Sums and unit conversions.", "72 f to c", false, 2.2),
    ("That thing you copied earlier", "Clipboard history, kept on your PC.", "*", false, 2.6),
    ("Windows settings, minus the hunting", "Light theme included.", "$ bluetooth", true, 2.4),
    ("Blinkseek", "Small, native and quick. No browser inside.", "", false, 2.8),
];

pub fn render(out: &str) -> std::result::Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(out)?;
    let mut studio = Studio::new()?;

    for (name, scene) in SHOTS {
        let pixels = studio.frame(scene)?;
        let file = format!("{out}\\{name}.png");
        let mut child = ffmpeg(&["-i", "-", "-frames:v", "1", "-pix_fmt", "rgb24", &file])?;
        child.stdin.take().ok_or("no pipe")?.write_all(&pixels)?;
        if !child.wait()?.success() {
            return Err("ffmpeg failed on a screenshot".into());
        }
    }

    const FPS: f32 = 30.0;
    let video = format!("{out}\\trailer.mp4");
    let mut child = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", "1920x1080", "-r", "30", "-i", "-"])
        .args(["-f", "lavfi", "-i", "anullsrc=channel_layout=stereo:sample_rate=48000", "-shortest"])
        .args(["-c:v", "libx264", "-preset", "slow", "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart", &video])
        .stdin(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().ok_or("no pipe")?;
    for &(headline, sub, query, light, hold) in TRAILER {
        let total = query.chars().count();
        for typed in 0..=total {
            let partial: String = query.chars().take(typed).collect();
            let pixels = studio.frame(&Scene { headline, sub, query: &partial, active: 0, light, menu: false })?;
            let seconds = if typed == total { hold } else if typed == 0 { 0.5 } else { 0.11 };
            for _ in 0..(seconds * FPS).round() as u32 {
                pipe.write_all(&pixels)?;
            }
        }
    }
    drop(pipe);
    if !child.wait()?.success() {
        return Err("ffmpeg failed on the trailer".into());
    }
    Ok(())
}
