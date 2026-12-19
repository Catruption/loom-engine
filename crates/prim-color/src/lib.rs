//! Shared color system primitives.
//!
//! This crate owns color-space conversion, perceptual distance, deterministic
//! palette analysis, and role-based albedo remapping. It is deliberately
//! independent of macroquad, place files, accessories, teams, and game kinds.
//! `prim-render` may consume a resolved remap descriptor; it must not decide
//! what a texture's "primary color" means.
//!
//! The source image is never edited. Analysis and remaps are derived data with
//! a source fingerprint, so the original asset remains authoritative.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

const TAU: f32 = std::f32::consts::TAU;
const DEFAULT_ROLE_NAMES: [&str; 4] = ["primary", "secondary", "tertiary", "quaternary"];

/// Deterministic source-byte color-role extraction.
pub const CAPABILITY_PALETTE_ANALYSIS: &str = "λcap/color/palette-analysis";
/// Material/backend application of a resolved palette role remap.
pub const CAPABILITY_RENDER_COLOR_REMAP: &str = "λcap/render/color-remap";
/// Soft perceptual range masks used by palette roles.
pub const CAPABILITY_RENDER_COLOR_RANGE: &str = "λcap/render/color-range";

/// A stable identifier for a palette role.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct RoleId(String);

impl RoleId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RoleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for RoleId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

/// A stable identifier for an authored palette.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct PaletteId(String);

impl PaletteId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PaletteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for PaletteId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

/// Gamma-encoded sRGB color, channels in `0..=1`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Srgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Srgb {
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    pub fn from_u8([r, g, b]: [u8; 3]) -> Self {
        Self::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
    }

    /// Parse `#rrggbb` or `rrggbb` authored color text. This is a data-format
    /// convenience; it does not attach a name, team, class, or game kind.
    pub fn from_hex(value: &str) -> Option<Self> {
        let hex = value.strip_prefix('#').unwrap_or(value);
        if hex.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self::from_u8([r, g, b]))
    }

    pub fn clamped(self) -> Self {
        Self::new(
            self.r.clamp(0.0, 1.0),
            self.g.clamp(0.0, 1.0),
            self.b.clamp(0.0, 1.0),
        )
    }

    pub fn to_u8(self) -> [u8; 3] {
        [
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
        ]
    }

    fn in_unit_range(self) -> bool {
        [self.r, self.g, self.b]
            .iter()
            .all(|channel| channel.is_finite() && (0.0..=1.0).contains(channel))
    }
}

/// Linear-light sRGB color, channels in `0..=1` for display-referred content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinearRgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl LinearRgb {
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    fn in_gamut(self) -> bool {
        [self.r, self.g, self.b]
            .iter()
            .all(|channel| channel.is_finite() && (-1e-5..=1.00001).contains(channel))
    }
}

/// OKLab color. `L` is perceptual lightness; `a`/`b` are opponent chroma axes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

impl Oklab {
    pub const fn new(l: f32, a: f32, b: f32) -> Self {
        Self { l, a, b }
    }

    pub fn to_linear_rgb(self) -> LinearRgb {
        self.into()
    }

    pub fn to_srgb(self) -> Srgb {
        self.into()
    }

    pub fn to_srgb_gamut_mapped(self) -> Srgb {
        Oklch::from(self).to_srgb_gamut_mapped()
    }
}

/// OKLCH color: OKLab expressed as lightness, chroma, and hue in radians.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

impl Oklch {
    pub const fn new(l: f32, c: f32, h: f32) -> Self {
        Self { l, c, h }
    }

    pub fn to_oklab(self) -> Oklab {
        self.into()
    }

    /// Convert to display sRGB, reducing chroma until the color is in gamut.
    /// Lightness and hue are preserved; only chroma is scaled.
    pub fn to_srgb_gamut_mapped(self) -> Srgb {
        let l = self.l.clamp(0.0, 1.0);
        let c = self.c.max(0.0);
        let h = self.h;
        let candidate = Oklch::new(l, c, h);
        if candidate.to_oklab().to_linear_rgb().in_gamut() {
            return candidate.to_oklab().to_srgb().clamped();
        }
        let mut low = 0.0_f32;
        let mut high = 1.0_f32;
        for _ in 0..24 {
            let mid = (low + high) * 0.5;
            let trial = Oklch::new(l, c * mid, h);
            if trial.to_oklab().to_linear_rgb().in_gamut() {
                low = mid;
            } else {
                high = mid;
            }
        }
        Oklch::new(l, c * low, h).to_oklab().to_srgb().clamped()
    }
}

fn srgb_channel_to_linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_channel_to_srgb(channel: f32) -> f32 {
    if channel <= 0.0031308 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    }
}

impl From<Srgb> for LinearRgb {
    fn from(value: Srgb) -> Self {
        Self::new(
            srgb_channel_to_linear(value.r),
            srgb_channel_to_linear(value.g),
            srgb_channel_to_linear(value.b),
        )
    }
}

impl From<LinearRgb> for Srgb {
    fn from(value: LinearRgb) -> Self {
        Self::new(
            linear_channel_to_srgb(value.r),
            linear_channel_to_srgb(value.g),
            linear_channel_to_srgb(value.b),
        )
    }
}

impl From<LinearRgb> for Oklab {
    fn from(value: LinearRgb) -> Self {
        let l = 0.4122214708 * value.r + 0.5363325363 * value.g + 0.0514459929 * value.b;
        let m = 0.2119034982 * value.r + 0.6806995451 * value.g + 0.1073969566 * value.b;
        let s = 0.0883024619 * value.r + 0.2817188376 * value.g + 0.6299787005 * value.b;
        let l_ = l.cbrt();
        let m_ = m.cbrt();
        let s_ = s.cbrt();
        Self::new(
            0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
            1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
            0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_,
        )
    }
}

impl From<Oklab> for LinearRgb {
    fn from(value: Oklab) -> Self {
        let l_ = value.l + 0.3963377774 * value.a + 0.2158037573 * value.b;
        let m_ = value.l - 0.1055613458 * value.a - 0.0638541728 * value.b;
        let s_ = value.l - 0.0894841775 * value.a - 1.2914855480 * value.b;
        let l = l_ * l_ * l_;
        let m = m_ * m_ * m_;
        let s = s_ * s_ * s_;
        Self::new(
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
        )
    }
}

impl From<Srgb> for Oklab {
    fn from(value: Srgb) -> Self {
        LinearRgb::from(value).into()
    }
}

impl From<Oklab> for Srgb {
    fn from(value: Oklab) -> Self {
        // This is the exact inverse for in-gamut colors. Remapping uses
        // `to_srgb_gamut_mapped` instead when a target may leave the gamut.
        LinearRgb::from(value).into()
    }
}

impl From<Oklab> for Oklch {
    fn from(value: Oklab) -> Self {
        let c = (value.a * value.a + value.b * value.b).sqrt();
        let h = value.b.atan2(value.a);
        Self::new(value.l, c, if h < 0.0 { h + TAU } else { h })
    }
}

impl From<Srgb> for Oklch {
    fn from(value: Srgb) -> Self {
        Oklab::from(value).into()
    }
}

impl From<Oklch> for Oklab {
    fn from(value: Oklch) -> Self {
        Self::new(
            value.l,
            value.c * value.h.cos(),
            value.c * value.h.sin(),
        )
    }
}

/// Perceptual distance in OKLab, scaled by 100 for readable authoring values.
/// This is deliberately not CIEDE2000; it is stable, cheap, and adequate for
/// authored masks and deterministic clustering.
pub fn delta_e_ok(a: Oklab, b: Oklab) -> f32 {
    let dl = a.l - b.l;
    let da = a.a - b.a;
    let db = a.b - b.b;
    (dl * dl + da * da + db * db).sqrt() * 100.0
}

fn lerp_lab(a: Oklab, b: Oklab, t: f32) -> Oklab {
    Oklab::new(a.l + (b.l - a.l) * t, a.a + (b.a - a.a) * t, a.b + (b.b - a.b) * t)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Parameters for deterministic author-time palette extraction.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalysisParams {
    /// Hard cap on detected roles. Above this count, the closest roles merge
    /// even when they are farther apart than `merge_threshold`.
    pub max_roles: usize,
    /// Roles below this fraction of opaque pixels are dropped.
    pub min_coverage: f32,
    /// Soft stop for merging once `max_roles` is satisfied.
    pub merge_threshold: f32,
    /// OKLCH chroma below this value marks a role as neutral.
    pub neutral_chroma_threshold: f32,
    /// Floor for a role's perceptual range; merged roles widen from their own
    /// measured OKLab spread.
    pub default_tolerance: f32,
    /// Floor for a role's soft edge; merged roles widen from their own spread.
    pub default_softness: f32,
}

impl Default for AnalysisParams {
    fn default() -> Self {
        Self {
            max_roles: 4,
            min_coverage: 0.02,
            merge_threshold: 8.0,
            neutral_chroma_threshold: 0.035,
            default_tolerance: 6.0,
            default_softness: 3.0,
        }
    }
}

/// Errors from source-byte analysis.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnalysisError {
    EmptyImage,
    InvalidLength,
}

impl fmt::Display for AnalysisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyImage => f.write_str("palette analysis received an empty image"),
            Self::InvalidLength => f.write_str("palette analysis received fewer RGBA bytes than width * height * 4"),
        }
    }
}

impl std::error::Error for AnalysisError {}

/// One detected color role in a source image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedRole {
    pub id: RoleId,
    pub centroid: Oklab,
    pub coverage: f32,
    pub tolerance: f32,
    pub softness: f32,
    pub is_neutral: bool,
}

/// Derived palette data for one exact source image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaletteAnalysis {
    pub width: u32,
    pub height: u32,
    pub opaque_pixels: u32,
    pub source_fingerprint: u64,
    pub roles: Vec<AnalyzedRole>,
    pub unassigned_coverage: f32,
}

impl PaletteAnalysis {
    pub fn role(&self, id: &RoleId) -> Option<&AnalyzedRole> {
        self.roles.iter().find(|role| &role.id == id)
    }
}

/// What an authored palette does with one analyzed role.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum RoleTarget {
    /// Remap the role to this OKLCH target.
    Color(Oklch),
    /// Preserve the source role's own color and lightness structure.
    Keep,
}

/// An authored palette. It contains no image data and no game-specific IDs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Palette {
    pub id: PaletteId,
    pub roles: std::collections::BTreeMap<RoleId, RoleTarget>,
}

impl Palette {
    pub fn new(id: PaletteId) -> Self {
        Self { id, roles: BTreeMap::new() }
    }

    pub fn with_role(mut self, id: RoleId, target: RoleTarget) -> Self {
        self.roles.insert(id, target);
        self
    }

    pub fn target_for(&self, id: &RoleId) -> RoleTarget {
        self.roles.get(id).copied().unwrap_or(RoleTarget::Keep)
    }
}

/// How local saturation is carried into a palette target.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ChromaMode {
    /// Scale the target chroma by the sample's chroma relative to the role.
    /// Preserves knots, highlights, and other low-chroma detail.
    Relative,
    /// Use the target chroma directly for every pixel in the role.
    Absolute,
}

/// Runtime options for a role remap.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemapOptions {
    pub contrast_scale: f32,
    pub chroma_mode: ChromaMode,
    pub edge_softness: f32,
}

impl Default for RemapOptions {
    fn default() -> Self {
        Self {
            contrast_scale: 1.0,
            chroma_mode: ChromaMode::Relative,
            edge_softness: 0.0,
        }
    }
}

/// Errors when a resolved remap is applied to different source bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemapError {
    InvalidImageLength,
    SourceFingerprintMismatch { expected: u64, actual: u64 },
}

impl fmt::Display for RemapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidImageLength => f.write_str("remap source is shorter than the analyzed RGBA8 image"),
            Self::SourceFingerprintMismatch { expected, actual } => {
                write!(f, "remap source fingerprint {actual:#018x} != analyzed {expected:#018x}")
            }
        }
    }
}

impl std::error::Error for RemapError {}

/// A resolved, source-bound palette remap.
///
/// This is the data a renderer or bake tool consumes. It keeps the exact
/// analysis and authored palette together so a remap cannot be silently applied
/// to a different image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResolvedColorRemap {
    pub analysis: PaletteAnalysis,
    pub palette: Palette,
    pub options: RemapOptions,
}

impl ResolvedColorRemap {
    pub fn new(analysis: PaletteAnalysis, palette: Palette, options: RemapOptions) -> Self {
        Self { analysis, palette, options }
    }

    pub fn apply_srgb(&self, sample: Srgb) -> Srgb {
        remap_srgb(sample, &self.analysis, &self.palette, self.options)
    }

    /// Apply to exactly the analyzed RGBA8 bytes. The fingerprint check is
    /// deliberately strict: remapping a different image would invalidate the
    /// role coverage and masks.
    pub fn apply_image_rgba8(&self, rgba8: &[u8]) -> Result<Vec<u8>, RemapError> {
        let width = self.analysis.width as usize;
        let height = self.analysis.height as usize;
        let expected = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(RemapError::InvalidImageLength)?;
        if rgba8.len() < expected {
            return Err(RemapError::InvalidImageLength);
        }
        let bytes = &rgba8[..expected];
        let actual = source_fingerprint(bytes);
        if actual != self.analysis.source_fingerprint {
            return Err(RemapError::SourceFingerprintMismatch {
                expected: self.analysis.source_fingerprint,
                actual,
            });
        }
        Ok(remap_image_rgba8(bytes, &self.analysis, &self.palette, self.options))
    }
}

const L_BINS: u32 = 16;
const AB_BINS: u32 = 16;
const AB_RANGE: f32 = 0.45;

#[derive(Clone, Copy)]
struct HistogramBin {
    index: usize,
    count: u32,
    sum_l: f64,
    sum_a: f64,
    sum_b: f64,
    sum_l2: f64,
    sum_a2: f64,
    sum_b2: f64,
}

impl HistogramBin {
    fn centroid(self) -> Oklab {
        let count = self.count as f64;
        Oklab::new(
            (self.sum_l / count) as f32,
            (self.sum_a / count) as f32,
            (self.sum_b / count) as f32,
        )
    }

    /// Standard deviation of the bin in `delta_e_ok` units. Merged bins use
    /// this to widen their own range instead of inheriting a fixed tolerance.
    fn spread(self) -> f32 {
        let count = self.count as f64;
        let centroid = self.centroid();
        let mean_l = centroid.l as f64;
        let mean_a = centroid.a as f64;
        let mean_b = centroid.b as f64;
        let variance = (self.sum_l2 / count - mean_l * mean_l).max(0.0)
            + (self.sum_a2 / count - mean_a * mean_a).max(0.0)
            + (self.sum_b2 / count - mean_b * mean_b).max(0.0);
        variance.sqrt() as f32 * 100.0
    }

    fn merge(self, other: Self) -> Self {
        Self {
            index: self.index.min(other.index),
            count: self.count + other.count,
            sum_l: self.sum_l + other.sum_l,
            sum_a: self.sum_a + other.sum_a,
            sum_b: self.sum_b + other.sum_b,
            sum_l2: self.sum_l2 + other.sum_l2,
            sum_a2: self.sum_a2 + other.sum_a2,
            sum_b2: self.sum_b2 + other.sum_b2,
        }
    }
}

fn bin_index(lab: Oklab) -> usize {
    let l = ((lab.l * L_BINS as f32) as usize).min(L_BINS as usize - 1);
    let a = (((lab.a + AB_RANGE) / (2.0 * AB_RANGE) * AB_BINS as f32) as usize)
        .min(AB_BINS as usize - 1);
    let b = (((lab.b + AB_RANGE) / (2.0 * AB_RANGE) * AB_BINS as f32) as usize)
        .min(AB_BINS as usize - 1);
    (l * AB_BINS as usize + a) * AB_BINS as usize + b
}

fn sort_bins(bins: &mut [HistogramBin]) {
    bins.sort_by(|left, right| {
        right.count.cmp(&left.count)
            .then_with(|| {
                let a = left.centroid();
                let b = right.centroid();
                b.l.partial_cmp(&a.l)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| a.a.partial_cmp(&b.a).unwrap_or(Ordering::Equal))
                    .then_with(|| a.b.partial_cmp(&b.b).unwrap_or(Ordering::Equal))
            })
            .then_with(|| left.index.cmp(&right.index))
    });
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Stable provenance fingerprint for exact decoded RGBA8 bytes.
///
/// This is FNV-1a 64-bit, not a cryptographic hash. It identifies the exact
/// sampled bytes a remap was analyzed against.
pub fn source_fingerprint(rgba8: &[u8]) -> u64 {
    fnv1a(rgba8)
}

/// Extract a small, stable set of color roles from exact RGBA8 source bytes.
///
/// Analysis is deterministic: identical bytes always produce identical roles.
/// Transparent pixels are excluded. No image is resized, resampled, or edited.
pub fn analyze_palette(
    rgba8: &[u8],
    width: u32,
    height: u32,
    params: AnalysisParams,
) -> Result<PaletteAnalysis, AnalysisError> {
    let width_usize = width as usize;
    let height_usize = height as usize;
    let expected = width_usize
        .checked_mul(height_usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(AnalysisError::InvalidLength)?;
    if expected == 0 {
        return Err(AnalysisError::EmptyImage);
    }
    if rgba8.len() < expected {
        return Err(AnalysisError::InvalidLength);
    }

    let mut histogram: Vec<Option<HistogramBin>> = vec![None; (L_BINS * AB_BINS * AB_BINS) as usize];
    let mut opaque_pixels = 0_u32;
    for pixel in rgba8[..expected].chunks_exact(4) {
        if pixel[3] < 128 {
            continue;
        }
        let lab = Oklab::from(Srgb::from_u8([pixel[0], pixel[1], pixel[2]]));
        let index = bin_index(lab);
        let bin = histogram[index].get_or_insert_with(|| HistogramBin {
            index,
            count: 0,
            sum_l: 0.0,
            sum_a: 0.0,
            sum_b: 0.0,
            sum_l2: 0.0,
            sum_a2: 0.0,
            sum_b2: 0.0,
        });
        bin.count += 1;
        bin.sum_l += lab.l as f64;
        bin.sum_a += lab.a as f64;
        bin.sum_b += lab.b as f64;
        bin.sum_l2 += (lab.l as f64) * (lab.l as f64);
        bin.sum_a2 += (lab.a as f64) * (lab.a as f64);
        bin.sum_b2 += (lab.b as f64) * (lab.b as f64);
        opaque_pixels += 1;
    }
    if opaque_pixels == 0 {
        return Ok(PaletteAnalysis {
            width,
            height,
            opaque_pixels: 0,
            source_fingerprint: fnv1a(&rgba8[..expected]),
            roles: Vec::new(),
            unassigned_coverage: 0.0,
        });
    }

    let mut bins: Vec<HistogramBin> = histogram.into_iter().flatten().collect();
    sort_bins(&mut bins);
    let max_roles = params.max_roles.max(1);
    while bins.len() > 1 {
        let mut closest = None;
        for i in 0..bins.len() {
            for j in (i + 1)..bins.len() {
                let distance = delta_e_ok(bins[i].centroid(), bins[j].centroid());
                let candidate = (distance.to_bits(), i, j);
                if closest.map_or(true, |best| candidate < best) {
                    closest = Some(candidate);
                }
            }
        }
        let Some((distance_bits, i, j)) = closest else { break };
        // `max_roles` is a hard cap. `merge_threshold` only stops merging once
        // the cap is satisfied; if more roles remain, the closest pair is
        // merged even when it is farther apart than the soft threshold.
        if bins.len() <= max_roles && f32::from_bits(distance_bits) > params.merge_threshold {
            break;
        }
        let keep_index = bins[i].index;
        let remove_index = bins[j].index;
        let merged = bins[i].merge(bins[j]);
        bins.retain(|bin| bin.index != remove_index);
        let target = bins.iter_mut().find(|bin| bin.index == keep_index).expect("merged bin survives");
        *target = merged;
        sort_bins(&mut bins);
    }

    let total = opaque_pixels as f64;
    let mut roles: Vec<AnalyzedRole> = bins
        .into_iter()
        .filter(|bin| bin.count as f64 / total >= params.min_coverage as f64)
        .map(|bin| {
            let centroid = bin.centroid();
            let spread = bin.spread();
            AnalyzedRole {
                id: RoleId::new("placeholder"),
                is_neutral: Oklch::from(centroid).c < params.neutral_chroma_threshold,
                centroid,
                coverage: (bin.count as f64 / total) as f32,
                tolerance: (params.default_tolerance + spread).min(60.0),
                softness: (params.default_softness + spread * 0.25).min(20.0),
            }
        })
        .collect();
    roles.sort_by(|left, right| {
        right.coverage.total_cmp(&left.coverage)
            .then_with(|| right.centroid.l.total_cmp(&left.centroid.l))
            .then_with(|| left.centroid.a.total_cmp(&right.centroid.a))
            .then_with(|| left.centroid.b.total_cmp(&right.centroid.b))
    });

    let mut used = BTreeSet::new();
    for (index, role) in roles.iter_mut().enumerate() {
        let base = DEFAULT_ROLE_NAMES.get(index).copied().unwrap_or_else(|| {
            // Kept as a closure so extra roles remain stable without allocating
            // in the common 1-4 role case.
            "role"
        });
        let mut name = base.to_owned();
        if base == "role" {
            name = format!("role-{}", index + 1);
        }
        while !used.insert(name.clone()) {
            name.push('\'');
        }
        role.id = RoleId::new(name);
    }

    let assigned: f32 = roles.iter().map(|role| role.coverage).sum();
    Ok(PaletteAnalysis {
        width,
        height,
        opaque_pixels,
        source_fingerprint: fnv1a(&rgba8[..expected]),
        roles,
        unassigned_coverage: (1.0 - assigned).max(0.0),
    })
}

fn target_lab_for(
    sample: Oklab,
    role: &AnalyzedRole,
    target: RoleTarget,
    options: RemapOptions,
) -> Oklab {
    let sample_lch = Oklch::from(sample);
    let role_lch = Oklch::from(role.centroid);
    let lightness = (role.centroid.l + (sample.l - role.centroid.l) * options.contrast_scale)
        .clamp(0.0, 1.0);
    match target {
        RoleTarget::Keep => Oklab::new(lightness, sample.a, sample.b),
        RoleTarget::Color(palette_target) => {
            let chroma = match options.chroma_mode {
                ChromaMode::Absolute => palette_target.c,
                ChromaMode::Relative => {
                    let source_ratio = sample_lch.c / role_lch.c.max(1e-4);
                    (palette_target.c * source_ratio).clamp(0.0, 0.5)
                }
            };
            Oklch::new(lightness, chroma, palette_target.h).into()
        }
    }
}

/// Remap one opaque sRGB sample using the resolved palette roles.
///
/// Pixels outside every role's soft range are returned unchanged. The source
/// sample is never mutated, and no palette entry is synthesized for missing
/// roles.
pub fn remap_srgb(
    sample: Srgb,
    analysis: &PaletteAnalysis,
    palette: &Palette,
    options: RemapOptions,
) -> Srgb {
    if !sample.in_unit_range() || analysis.roles.is_empty() {
        return sample;
    }
    let sample_lab = Oklab::from(sample);
    let mut total_weight = 0.0_f32;
    let mut matches: Vec<(usize, f32)> = Vec::new();
    for (index, role) in analysis.roles.iter().enumerate() {
        let distance = delta_e_ok(sample_lab, role.centroid);
        let softness = (role.softness + options.edge_softness).max(1e-4);
        let weight = 1.0 - smoothstep(role.tolerance, role.tolerance + softness, distance);
        if weight > 0.0 {
            total_weight += weight;
            matches.push((index, weight));
        }
    }
    if total_weight <= 0.0 {
        return sample;
    }

    let mut weighted = [0.0_f32; 3];
    for (index, weight) in matches {
        let role = &analysis.roles[index];
        let target = target_lab_for(sample_lab, role, palette.target_for(&role.id), options);
        let normalized = weight / total_weight;
        weighted[0] += target.l * normalized;
        weighted[1] += target.a * normalized;
        weighted[2] += target.b * normalized;
    }
    let coverage = total_weight.min(1.0);
    let result = lerp_lab(
        sample_lab,
        Oklab::new(weighted[0], weighted[1], weighted[2]),
        coverage,
    );
    result.to_srgb_gamut_mapped()
}

/// CPU-baked derived view of an RGBA8 image. Alpha is preserved unchanged.
pub fn remap_image_rgba8(
    rgba8: &[u8],
    analysis: &PaletteAnalysis,
    palette: &Palette,
    options: RemapOptions,
) -> Vec<u8> {
    let mut output = Vec::with_capacity(rgba8.len());
    for pixel in rgba8.chunks_exact(4) {
        let remapped = remap_srgb(
            Srgb::from_u8([pixel[0], pixel[1], pixel[2]]),
            analysis,
            palette,
            options,
        );
        let [r, g, b] = remapped.to_u8();
        output.extend_from_slice(&[r, g, b, pixel[3]]);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_image(width: u32, height: u32, colors: &[[u8; 3]]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(width as usize * height as usize * 4);
        for index in 0..(width * height) as usize {
            let color = colors[index % colors.len()];
            bytes.extend_from_slice(&[color[0], color[1], color[2], 255]);
        }
        bytes
    }

    #[test]
    fn srgb_round_trips_through_oklab() {
        for color in [[0, 0, 0], [255, 255, 255], [128, 64, 32], [17, 200, 93]] {
            let source = Srgb::from_u8(color);
            let round_trip = Oklab::from(source).to_srgb();
            let expected = source.to_u8();
            let actual = round_trip.to_u8();
            assert!(expected.iter().zip(actual).all(|(a, b)| a.abs_diff(b) <= 1), "{color:?}: {expected:?} != {actual:?}");
        }
    }

    #[test]
    fn gamut_mapping_preserves_lightness_and_hue_while_clamping_chroma() {
        let out_of_gamut = Oklch::new(0.6, 0.8, 0.2);
        let mapped = out_of_gamut.to_srgb_gamut_mapped();
        assert!(mapped.in_unit_range());
        let round_trip = Oklch::from(Oklab::from(mapped));
        assert!((round_trip.l - out_of_gamut.l).abs() < 0.02);
        assert!(round_trip.c <= out_of_gamut.c + 1e-4);
    }

    #[test]
    fn delta_e_ok_is_zero_for_identical_colors_and_symmetric() {
        let a = Oklab::new(0.5, 0.1, -0.05);
        let b = Oklab::new(0.4, -0.2, 0.1);
        assert_eq!(delta_e_ok(a, a), 0.0);
        assert!((delta_e_ok(a, b) - delta_e_ok(b, a)).abs() < 1e-6);
    }

    #[test]
    fn analysis_is_deterministic_and_ignores_transparent_pixels() {
        let mut bytes = solid_image(8, 8, &[[120, 80, 40], [40, 80, 120]]);
        for pixel in bytes.chunks_exact_mut(4).take(8) {
            pixel[3] = 0;
        }
        let params = AnalysisParams::default();
        let first = analyze_palette(&bytes, 8, 8, params).unwrap();
        let second = analyze_palette(&bytes, 8, 8, params).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.opaque_pixels, 56);
        assert_eq!(first.roles.len(), 2);
        assert_eq!(first.roles[0].id.as_str(), "primary");
        assert_eq!(first.roles[1].id.as_str(), "secondary");
        assert_eq!(first.source_fingerprint, second.source_fingerprint);
    }

    #[test]
    fn max_roles_is_a_hard_cap_and_merged_roles_widen_their_range() {
        let bytes = solid_image(
            16,
            16,
            &[[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 0, 255], [128, 128, 128]],
        );
        let params = AnalysisParams { max_roles: 1, ..AnalysisParams::default() };
        let analysis = analyze_palette(&bytes, 16, 16, params).unwrap();
        assert!(analysis.roles.len() <= params.max_roles);
        let role = &analysis.roles[0];
        assert!(role.tolerance > params.default_tolerance, "merged role must widen its range");
        assert!(role.softness > params.default_softness);
    }

    #[test]
    fn analysis_finds_a_neutral_role_when_grey_is_present() {
        let bytes = solid_image(12, 12, &[[180, 120, 60], [128, 128, 128]]);
        let analysis = analyze_palette(&bytes, 12, 12, AnalysisParams::default()).unwrap();
        assert!(analysis.roles.iter().any(|role| role.is_neutral));
    }

    #[test]
    fn analysis_rejects_short_and_empty_images() {
        assert_eq!(analyze_palette(&[], 0, 0, AnalysisParams::default()), Err(AnalysisError::EmptyImage));
        assert_eq!(analyze_palette(&[255, 0, 0], 2, 2, AnalysisParams::default()), Err(AnalysisError::InvalidLength));
    }

    #[test]
    fn keep_target_preserves_the_source_sample() {
        let bytes = solid_image(8, 8, &[[150, 100, 50]]);
        let analysis = analyze_palette(&bytes, 8, 8, AnalysisParams::default()).unwrap();
        let palette = Palette::new(PaletteId::from("keep"));
        let source = Srgb::from_u8([150, 100, 50]);
        let output = remap_srgb(source, &analysis, &palette, RemapOptions::default());
        assert_eq!(output.to_u8(), source.to_u8());
    }

    #[test]
    fn palette_remap_changes_primary_but_preserves_lightness_order() {
        let bytes = solid_image(16, 16, &[[180, 120, 60], [90, 60, 30], [128, 128, 128]]);
        let analysis = analyze_palette(&bytes, 16, 16, AnalysisParams::default()).unwrap();
        let primary = analysis.role(&RoleId::from("primary")).unwrap().clone();
        let palette = Palette::new(PaletteId::from("team_red"))
            .with_role(primary.id.clone(), RoleTarget::Color(Oklch::new(0.55, 0.14, 0.35)));
        let dark = remap_srgb(Srgb::from_u8([90, 60, 30]), &analysis, &palette, RemapOptions::default());
        let light = remap_srgb(Srgb::from_u8([180, 120, 60]), &analysis, &palette, RemapOptions::default());
        assert!(Oklab::from(light).l > Oklab::from(dark).l, "remap must preserve relative lightness");
        assert!(light.r > light.b, "target should read as a warm color");
    }

    #[test]
    fn unmatched_samples_are_not_recolored() {
        let bytes = solid_image(8, 8, &[[20, 180, 40], [200, 30, 180]]);
        let analysis = analyze_palette(&bytes, 8, 8, AnalysisParams::default()).unwrap();
        let primary = analysis.role(&RoleId::from("primary")).unwrap().clone();
        let palette = Palette::new(PaletteId::from("blue"))
            .with_role(primary.id, RoleTarget::Color(Oklch::new(0.5, 0.15, 4.5)));
        let sample = Srgb::from_u8([10, 10, 10]);
        assert_eq!(remap_srgb(sample, &analysis, &palette, RemapOptions::default()).to_u8(), sample.to_u8());
    }

    #[test]
    fn baked_view_preserves_alpha_byte_for_byte() {
        let bytes = solid_image(4, 4, &[[120, 80, 40]]);
        let mut bytes = bytes;
        for pixel in bytes.chunks_exact_mut(4).step_by(3) {
            pixel[3] = 77;
        }
        let analysis = analyze_palette(&bytes, 4, 4, AnalysisParams::default()).unwrap();
        let palette = Palette::new(PaletteId::from("green"));
        let baked = remap_image_rgba8(&bytes, &analysis, &palette, RemapOptions::default());
        assert_eq!(baked.len(), bytes.len());
        for (source, output) in bytes.chunks_exact(4).zip(baked.chunks_exact(4)) {
            assert_eq!(source[3], output[3]);
        }
    }

    #[test]
    fn authored_hex_targets_convert_to_oklch() {
        assert_eq!(Srgb::from_hex("#c8283c"), Some(Srgb::from_u8([200, 40, 60])));
        assert_eq!(Srgb::from_hex("102030"), Some(Srgb::from_u8([16, 32, 48])));
        assert_eq!(Srgb::from_hex("#fff"), None);
        let oklch = Oklch::from(Srgb::from_u8([200, 40, 60]));
        assert!(oklch.c > 0.0);
        assert!(oklch.h < std::f32::consts::PI);
    }

    #[test]
    fn resolved_remap_rejects_different_source_bytes() {
        let bytes = solid_image(4, 4, &[[120, 80, 40]]);
        let analysis = analyze_palette(&bytes, 4, 4, AnalysisParams::default()).unwrap();
        let palette = Palette::new(PaletteId::from("crimson"));
        let remap = ResolvedColorRemap::new(analysis, palette, RemapOptions::default());
        assert_eq!(remap.apply_image_rgba8(&bytes).unwrap().len(), bytes.len());
        let mut other = bytes.clone();
        other[0] ^= 1;
        assert!(matches!(
            remap.apply_image_rgba8(&other),
            Err(RemapError::SourceFingerprintMismatch { .. })
        ));
        assert_eq!(remap.apply_image_rgba8(&bytes[..3]), Err(RemapError::InvalidImageLength));
    }
}
