//! Opt-in visual lab for the shared color primitive.
//!
//! This reads an exact legacy texture from disk, analyzes its source bytes,
//! applies a declarative palette remap, and shows the source and derived views
//! side by side. The source file is never modified. Exported PNG/JSON files are
//! derived data with the decoded RGBA fingerprint recorded in the analysis.

use image::ImageFormat;
use macroquad::prelude::*;
use prim_color::{
    analyze_palette, source_fingerprint, AnalysisParams, ChromaMode, Oklch, Palette, PaletteId,
    RemapOptions, ResolvedColorRemap, RoleId, RoleTarget, Srgb,
};
use prim_render::{SampledTexture, TextureSampling};
use std::env;
use std::fs::{self, File};
use std::path::PathBuf;

const USAGE: &str = "color-lab --texture <legacy.png> [options]\n\nOptions:\n  --primary #RRGGBB       primary palette target (default #c8283c)\n  --secondary #RRGGBB|keep secondary palette target (default #5f1020)\n  --neutral keep|tint     neutral role handling (default tint)\n  --roles N              maximum analyzed roles (default 4)\n  --tolerance N          override role mask radius in delta_e_ok units\n  --softness N           override role mask soft edge\n  --edge N               extra mask softness at runtime (default 0)\n  --contrast N           source lightness deviation scale (default 1)\n  --chroma relative|absolute  target chroma carry mode (default relative)\n  --scale N              display scale (default fit to window)\n  --bake <out.png>       write the derived RGBA view\n  --analysis-out <f.json> write the derived palette analysis\n  --report               print analysis and remap provenance\n  --view                 open the side-by-side window\n  -h|--help              show this help\n\nWith no --report, --bake, or --analysis-out, the window is opened.";

#[derive(Clone)]
struct Options {
    texture: PathBuf,
    primary: Srgb,
    secondary: Option<Srgb>,
    neutral_tint: bool,
    max_roles: usize,
    tolerance: Option<f32>,
    softness: Option<f32>,
    edge_softness: f32,
    contrast: f32,
    chroma_mode: ChromaMode,
    scale: Option<f32>,
    bake: Option<PathBuf>,
    analysis_out: Option<PathBuf>,
    report: bool,
    view: bool,
}

impl Options {
    fn parse() -> Result<Self, String> {
        let args: Vec<String> = env::args_os()
            .skip(1)
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        if args.iter().any(|arg| arg == "-h" || arg == "--help") {
            println!("{USAGE}");
            std::process::exit(0);
        }

        let mut texture = None;
        let mut primary = hex_color("#c8283c", "primary")?;
        let mut secondary = Some(hex_color("#5f1020", "secondary")?);
        let mut neutral_tint = true;
        let mut max_roles = 4;
        let mut tolerance = None;
        let mut softness = None;
        let mut edge_softness = 0.0_f32;
        let mut contrast = 1.0_f32;
        let mut chroma_mode = ChromaMode::Relative;
        let mut scale = None;
        let mut bake = None;
        let mut analysis_out = None;
        let mut report = false;
        let mut view = false;

        let mut index = 0;
        while index < args.len() {
            let flag = args[index].as_str();
            match flag {
                "--texture" => texture = Some(PathBuf::from(next(&args, &mut index, flag)?)),
                "--primary" => primary = parse_color(next(&args, &mut index, flag)?, "primary")?,
                "--secondary" => {
                    let value = next(&args, &mut index, flag)?;
                    secondary = if value == "keep" { None } else { Some(parse_color(value, "secondary")?) };
                }
                "--neutral" => {
                    neutral_tint = match next(&args, &mut index, flag)?.as_str() {
                        "keep" => false,
                        "tint" => true,
                        other => return Err(format!("--neutral expects keep or tint, got {other}")),
                    };
                }
                "--roles" => max_roles = parse_usize(next(&args, &mut index, flag)?, "--roles")?,
                "--tolerance" => tolerance = Some(parse_nonnegative(next(&args, &mut index, flag)?, "--tolerance")?),
                "--softness" => softness = Some(parse_nonnegative(next(&args, &mut index, flag)?, "--softness")?),
                "--edge" => edge_softness = parse_nonnegative(next(&args, &mut index, flag)?, "--edge")?,
                "--contrast" => contrast = parse_positive(next(&args, &mut index, flag)?, "--contrast")?,
                "--chroma" => {
                    chroma_mode = match next(&args, &mut index, flag)?.as_str() {
                        "relative" => ChromaMode::Relative,
                        "absolute" => ChromaMode::Absolute,
                        other => return Err(format!("--chroma expects relative or absolute, got {other}")),
                    };
                }
                "--scale" => scale = Some(parse_positive(next(&args, &mut index, flag)?, "--scale")?),
                "--bake" => bake = Some(PathBuf::from(next(&args, &mut index, flag)?)),
                "--analysis-out" => analysis_out = Some(PathBuf::from(next(&args, &mut index, flag)?)),
                "--report" => report = true,
                "--view" => view = true,
                other if other.starts_with('-') => return Err(format!("unknown option {other}")),
                other => {
                    if texture.is_some() {
                        return Err(format!("unexpected argument {other}"));
                    }
                    texture = Some(PathBuf::from(other));
                }
            }
            index += 1;
        }

        let texture = texture.ok_or_else(|| "missing --texture <legacy.png>".to_owned())?;
        if max_roles == 0 {
            return Err("--roles must be at least 1".to_owned());
        }
        Ok(Self {
            texture,
            primary,
            secondary,
            neutral_tint,
            max_roles,
            tolerance,
            softness,
            edge_softness,
            contrast,
            chroma_mode,
            scale,
            bake,
            analysis_out,
            report,
            view,
        })
    }
}

fn next(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn hex_color(value: &str, label: &str) -> Result<Srgb, String> {
    Srgb::from_hex(value).ok_or_else(|| format!("invalid {label} color {value:?}; expected #RRGGBB"))
}

fn parse_color(value: String, label: &str) -> Result<Srgb, String> {
    hex_color(&value, label)
}

fn parse_usize(value: String, flag: &str) -> Result<usize, String> {
    value.parse::<usize>().map_err(|_| format!("{flag} expects an integer, got {value:?}"))
}

fn parse_nonnegative(value: String, flag: &str) -> Result<f32, String> {
    let parsed = value.parse::<f32>().map_err(|_| format!("{flag} expects a number, got {value:?}"))?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(format!("{flag} expects a finite nonnegative number, got {value:?}"));
    }
    Ok(parsed)
}

fn parse_positive(value: String, flag: &str) -> Result<f32, String> {
    let parsed = parse_nonnegative(value, flag)?;
    if parsed == 0.0 {
        return Err(format!("{flag} must be greater than zero"));
    }
    Ok(parsed)
}

struct LabSession {
    source: Image,
    derived: Image,
    remap: ResolvedColorRemap,
    changed_pixels: usize,
    palette_id: PaletteId,
}

impl LabSession {
    fn load(options: &Options) -> Result<Self, String> {
        let bytes = fs::read(&options.texture)
            .map_err(|error| format!("read {:?}: {error}", options.texture))?;
        let source = Image::from_file_with_format(&bytes, None)
            .map_err(|error| format!("decode {:?}: {error}", options.texture))?;
        let params = AnalysisParams {
            max_roles: options.max_roles,
            ..AnalysisParams::default()
        };
        let mut analysis = analyze_palette(&source.bytes, source.width as u32, source.height as u32, params)
            .map_err(|error| format!("analyze {:?}: {error}", options.texture))?;
        for role in &mut analysis.roles {
            if let Some(tolerance) = options.tolerance {
                role.tolerance = tolerance;
            }
            if let Some(softness) = options.softness {
                role.softness = softness;
            }
        }

        let palette_id = PaletteId::new("λpalette/crimson");
        let mut palette = Palette::new(palette_id.clone());
        palette.roles.insert(
            RoleId::from("primary"),
            RoleTarget::Color(prim_color::Oklch::from(options.primary)),
        );
        if let Some(secondary) = options.secondary {
            palette.roles.insert(
                RoleId::from("secondary"),
                RoleTarget::Color(Oklch::from(secondary)),
            );
        }
        for role in &analysis.roles {
            if !role.is_neutral {
                continue;
            }
            let target = if options.neutral_tint {
                let target = Oklch::from(options.primary);
                RoleTarget::Color(Oklch::new(target.l, target.c * 0.2, target.h))
            } else {
                RoleTarget::Keep
            };
            palette.roles.insert(role.id.clone(), target);
        }

        let remap = ResolvedColorRemap::new(
            analysis,
            palette,
            RemapOptions {
                contrast_scale: options.contrast,
                chroma_mode: options.chroma_mode,
                edge_softness: options.edge_softness,
            },
        );
        let derived_bytes = remap
            .apply_image_rgba8(&source.bytes)
            .map_err(|error| format!("apply remap: {error}"))?;
        let changed_pixels = source
            .bytes
            .chunks_exact(4)
            .zip(derived_bytes.chunks_exact(4))
            .filter(|(source, derived)| source[..3] != derived[..3])
            .count();
        let derived = Image {
            width: source.width,
            height: source.height,
            bytes: derived_bytes,
        };
        Ok(Self { source, derived, remap, changed_pixels, palette_id })
    }

    fn report(&self, options: &Options) {
        let analysis = &self.remap.analysis;
        println!("source: {}", options.texture.display());
        println!(
            "decoded: {}x{} ({} opaque pixels, fingerprint {:#018x})",
            analysis.width, analysis.height, analysis.opaque_pixels, analysis.source_fingerprint
        );
        println!(
            "fingerprint recomputed: {:#018x}",
            source_fingerprint(&self.source.bytes)
        );
        println!("palette: {}", self.palette_id);
        println!(
            "remap: {} changed / {} pixels ({} unchanged), alpha preserved byte-for-byte",
            self.changed_pixels,
            self.source.width as usize * self.source.height as usize,
            self.source.width as usize * self.source.height as usize - self.changed_pixels
        );
        println!("roles:");
        for role in &analysis.roles {
            let lch = Oklch::from(role.centroid);
            println!(
                "  {:<12} coverage {:.3}  OKLCH L={:.3} C={:.3} H={:>6.1}°  tol {:.1}+{:.1}  {}",
                role.id.as_str(),
                role.coverage,
                lch.l,
                lch.c,
                lch.h.to_degrees(),
                role.tolerance,
                role.softness,
                if role.is_neutral { "neutral" } else { "chromatic" }
            );
        }
        if analysis.unassigned_coverage > 0.0 {
            println!("  unassigned coverage: {:.3}", analysis.unassigned_coverage);
        }
    }

    fn bake(&self, path: &PathBuf) -> Result<(), String> {
        let image = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_raw(
            self.derived.width as u32,
            self.derived.height as u32,
            self.derived.bytes.clone(),
        )
        .ok_or_else(|| "derived image dimensions overflow".to_owned())?;
        image
            .save_with_format(path, ImageFormat::Png)
            .map_err(|error| format!("write derived view {:?}: {error}", path))?;
        println!("derived view: {}", path.display());
        Ok(())
    }

    fn write_analysis(&self, path: &PathBuf) -> Result<(), String> {
        let file = File::create(path)
            .map_err(|error| format!("create analysis {:?}: {error}", path))?;
        serde_json::to_writer_pretty(file, &self.remap.analysis)
            .map_err(|error| format!("write analysis {:?}: {error}", path))?;
        println!("derived analysis: {}", path.display());
        Ok(())
    }
}

fn window_conf() -> macroquad::window::Conf {
    use macroquad::miniquad::conf::{LinuxBackend, Platform};

    // Same explicit backend override as play-classic, so a capture can be
    // forced onto a single X11 instance without guessing from the session.
    let backend = match env::var("PRIM_LINUX_BACKEND").as_deref() {
        Ok("x11") | Ok("x11-only") => LinuxBackend::X11Only,
        Ok("wayland") | Ok("wayland-only") => LinuxBackend::WaylandOnly,
        Ok("x11-fallback") => LinuxBackend::X11WithWaylandFallback,
        Ok("wayland-fallback") => LinuxBackend::WaylandWithX11Fallback,
        _ => LinuxBackend::X11Only,
    };
    macroquad::window::Conf {
        window_title: "Loom Color Lab".to_owned(),
        high_dpi: true,
        platform: Platform {
            linux_backend: backend,
            ..Default::default()
        },
        ..Default::default()
    }
}

async fn view(session: LabSession, options: Options) {
    let original = match SampledTexture::new(&session.source, TextureSampling::default()) {
        Ok(texture) => texture,
        Err(error) => {
            eprintln!("source texture upload failed: {error}");
            return;
        }
    };
    let derived = match SampledTexture::new(&session.derived, TextureSampling::default()) {
        Ok(texture) => texture,
        Err(error) => {
            eprintln!("derived texture upload failed: {error}");
            return;
        }
    };

    let swatches: Vec<(String, Color, f32)> = session
        .remap
        .analysis
        .roles
        .iter()
        .map(|role| {
            let lch = Oklch::from(role.centroid);
            let color = lch.to_srgb_gamut_mapped();
            (
                role.id.to_string(),
                Color::new(color.r, color.g, color.b, 1.0),
                role.coverage,
            )
        })
        .collect();

    loop {
        if is_key_pressed(KeyCode::Escape) || is_key_pressed(KeyCode::Q) {
            break;
        }
        clear_background(Color::new(0.07, 0.075, 0.09, 1.0));

        let width = session.source.width as f32;
        let height = session.source.height as f32;
        let available_w = (screen_width() - 72.0) * 0.5;
        let available_h = screen_height() - 190.0;
        let fit = (available_w / width).min(available_h / height);
        let scale = options.scale.unwrap_or(fit).max(0.05);
        let draw_w = width * scale;
        let draw_h = height * scale;
        let left_x = (screen_width() - draw_w * 2.0 - 24.0) * 0.5;
        let right_x = left_x + draw_w + 24.0;
        let y = 82.0;

        draw_text("SOURCE / EXACT LEGACY BYTES", left_x, 30.0, 20.0, WHITE);
        draw_text("DERIVED / PALETTE REMAP", right_x, 30.0, 20.0, WHITE);
        draw_text(
            &format!("{}  {}x{}  fingerprint {:#018x}", session.palette_id, session.source.width, session.source.height, session.remap.analysis.source_fingerprint),
            16.0,
            58.0,
            14.0,
            Color::new(0.7, 0.75, 0.8, 1.0),
        );

        draw_checker(left_x, y, draw_w, draw_h);
        draw_checker(right_x, y, draw_w, draw_h);
        draw_scaled(&original.texture(), left_x, y, scale);
        draw_scaled(&derived.texture(), right_x, y, scale);
        draw_rectangle_lines(left_x, y, draw_w, draw_h, 2.0, Color::new(0.25, 0.28, 0.32, 1.0));
        draw_rectangle_lines(right_x, y, draw_w, draw_h, 2.0, Color::new(0.25, 0.28, 0.32, 1.0));

        let legend_y = y + draw_h + 30.0;
        draw_text("analyzed roles", left_x, legend_y, 16.0, WHITE);
        let mut swatch_x = left_x;
        for (index, (name, color, coverage)) in swatches.iter().enumerate() {
            let item_y = legend_y + 12.0 + index as f32 * 22.0;
            draw_rectangle(swatch_x, item_y, 14.0, 14.0, *color);
            draw_text(
                &format!("{name} {coverage:.1}%"),
                swatch_x + 20.0,
                item_y + 12.0,
                14.0,
                Color::new(0.8, 0.84, 0.88, 1.0),
            );
            swatch_x += 132.0;
            if swatch_x > left_x + draw_w - 132.0 {
                swatch_x = left_x;
            }
        }
        draw_text(
            &format!(
                "{} pixels changed; alpha untouched; source file never modified",
                session.changed_pixels
            ),
            right_x,
            legend_y,
            14.0,
            Color::new(0.7, 0.75, 0.8, 1.0),
        );
        draw_text(
            "ESC/Q exit  |  --bake writes a derived PNG  |  --analysis-out writes source-bound role data",
            16.0,
            screen_height() - 20.0,
            13.0,
            Color::new(0.55, 0.6, 0.66, 1.0),
        );

        next_frame().await;
    }
}

fn draw_scaled(texture: &Texture2D, x: f32, y: f32, scale: f32) {
    let size = texture.size();
    draw_texture_ex(
        texture,
        x,
        y,
        WHITE,
        DrawTextureParams {
            dest_size: Some(vec2(size.x * scale, size.y * scale)),
            ..Default::default()
        },
    );
}

fn draw_checker(x: f32, y: f32, width: f32, height: f32) {
    let cell: f32 = 16.0;
    let mut row = 0;
    let mut cy = y;
    while cy < y + height {
        let mut column = 0;
        let mut cx = x;
        while cx < x + width {
            let light = (row + column) % 2 == 0;
            let shade = if light { 0.29 } else { 0.23 };
            draw_rectangle(
                cx,
                cy,
                cell.min(x + width - cx),
                cell.min(y + height - cy),
                Color::new(shade, shade, shade, 1.0),
            );
            cx += cell;
            column += 1;
        }
        cy += cell;
        row += 1;
    }
}

fn main() {
    let options = match Options::parse() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let session = match LabSession::load(&options) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };

    if let Some(path) = &options.analysis_out {
        if let Err(error) = session.write_analysis(path) {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
    if let Some(path) = &options.bake {
        if let Err(error) = session.bake(path) {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
    if options.report {
        session.report(&options);
    }

    let should_view = options.view
        || (!options.report && options.bake.is_none() && options.analysis_out.is_none());
    if should_view {
        macroquad::Window::from_config(window_conf(), async move {
            view(session, options).await;
        });
    }
}
