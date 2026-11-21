use crate::mesh::{MeshData, VertexData};
use prim_math::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::fmt;

/// A cubic tensor-product Bezier surface. The sixteen control points are the
/// source asset; the triangle mesh is generated for a chosen display density.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BezierPatch {
    /// Control points in row-major order: `control_points[v * 4 + u]`.
    pub control_points: [Vec3; 16],
    pub segments_u: u16,
    pub segments_v: u16,
}

impl BezierPatch {
    pub const MAX_SEGMENTS: u16 = 254;

    pub fn new(control_points: [Vec3; 16], segments_u: u16, segments_v: u16) -> Result<Self, SplineError> {
        let patch = Self { control_points, segments_u, segments_v };
        patch.validate()?;
        Ok(patch)
    }

    pub fn validate(&self) -> Result<(), SplineError> {
        if self.segments_u == 0 || self.segments_v == 0
            || self.segments_u > Self::MAX_SEGMENTS
            || self.segments_v > Self::MAX_SEGMENTS
        {
            return Err(SplineError::InvalidResolution {
                segments_u: self.segments_u,
                segments_v: self.segments_v,
                max_segments: Self::MAX_SEGMENTS,
            });
        }
        Ok(())
    }

    /// Evaluate the retained surface source at normalized coordinates.
    pub fn evaluate(&self, u: f32, v: f32) -> Vec3 {
        let bu = bernstein(u.clamp(0.0, 1.0));
        let bv = bernstein(v.clamp(0.0, 1.0));
        let mut point = Vec3::ZERO;
        for (row, weight_v) in bv.iter().enumerate() {
            for (column, weight_u) in bu.iter().enumerate() {
                point += self.control_points[row * 4 + column] * (*weight_u * *weight_v);
            }
        }
        point
    }

    /// Generate disposable triangles for a renderer. The control points and
    /// density settings remain on the patch and can regenerate this view.
    pub fn tessellate(&self) -> Result<MeshData, SplineError> {
        self.validate()?;
        let width = self.segments_u as usize + 1;
        let height = self.segments_v as usize + 1;
        let mut vertices = Vec::with_capacity(width * height);
        let mut indices = Vec::with_capacity(self.segments_u as usize * self.segments_v as usize * 6);

        for y in 0..=self.segments_v {
            let v = y as f32 / self.segments_v as f32;
            for x in 0..=self.segments_u {
                let u = x as f32 / self.segments_u as f32;
                let tangent_u = self.derivative_u(u, v);
                let tangent_v = self.derivative_v(u, v);
                let normal = tangent_u.cross(tangent_v).normalize_or_zero();
                vertices.push(VertexData {
                    position: self.evaluate(u, v),
                    normal,
                    uv: Vec2::new(u, v),
                });
            }
        }

        for y in 0..self.segments_v as usize {
            for x in 0..self.segments_u as usize {
                let a = (y * width + x) as u16;
                let b = a + 1;
                let c = a + width as u16;
                let d = c + 1;
                indices.extend_from_slice(&[a, b, c, b, d, c]);
            }
        }
        Ok(MeshData { vertices, indices })
    }

    fn derivative_u(&self, u: f32, v: f32) -> Vec3 {
        let d = bernstein_derivative(u);
        let b = bernstein(v);
        let mut tangent = Vec3::ZERO;
        for (row, weight_v) in b.iter().enumerate() {
            for (column, weight_u) in d.iter().enumerate() {
                tangent += self.control_points[row * 4 + column] * (*weight_u * *weight_v);
            }
        }
        tangent
    }

    fn derivative_v(&self, u: f32, v: f32) -> Vec3 {
        let b = bernstein(u);
        let d = bernstein_derivative(v);
        let mut tangent = Vec3::ZERO;
        for (row, weight_v) in d.iter().enumerate() {
            for (column, weight_u) in b.iter().enumerate() {
                tangent += self.control_points[row * 4 + column] * (*weight_u * *weight_v);
            }
        }
        tangent
    }
}

/// A rectangular uniform cubic B-spline control net. Adjacent spans share
/// control points and evaluate to a smooth surface; tessellated triangles are
/// an output cache, never the editable source.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BSplineSurface {
    pub width: u16,
    pub height: u16,
    /// Row-major control net: `control_points[v * width + u]`.
    pub control_points: Vec<Vec3>,
    /// Triangle samples per cubic span.
    pub segments_per_span_u: u16,
    pub segments_per_span_v: u16,
}

impl BSplineSurface {
    pub const MAX_SEGMENTS_PER_SPAN: u16 = 254;

    pub fn new(
        width: u16,
        height: u16,
        control_points: Vec<Vec3>,
        segments_per_span_u: u16,
        segments_per_span_v: u16,
    ) -> Result<Self, SplineError> {
        let surface = Self { width, height, control_points, segments_per_span_u, segments_per_span_v };
        surface.validate()?;
        Ok(surface)
    }

    pub fn validate(&self) -> Result<(), SplineError> {
        if self.width < 4 || self.height < 4 {
            return Err(SplineError::ControlGridTooSmall { width: self.width, height: self.height });
        }
        let expected = self.width as usize * self.height as usize;
        if self.control_points.len() != expected {
            return Err(SplineError::ControlPointCount { expected, actual: self.control_points.len() });
        }
        if self.segments_per_span_u == 0
            || self.segments_per_span_v == 0
            || self.segments_per_span_u > Self::MAX_SEGMENTS_PER_SPAN
            || self.segments_per_span_v > Self::MAX_SEGMENTS_PER_SPAN
        {
            return Err(SplineError::InvalidResolution {
                segments_u: self.segments_per_span_u,
                segments_v: self.segments_per_span_v,
                max_segments: Self::MAX_SEGMENTS_PER_SPAN,
            });
        }
        let vertices_u = (self.width as usize - 3) * self.segments_per_span_u as usize + 1;
        let vertices_v = (self.height as usize - 3) * self.segments_per_span_v as usize + 1;
        if vertices_u * vertices_v > u16::MAX as usize + 1 {
            return Err(SplineError::TessellationTooLarge { vertices_u, vertices_v });
        }
        Ok(())
    }

    /// Evaluate the smooth control-net surface at normalized coordinates.
    pub fn evaluate(&self, u: f32, v: f32) -> Result<Vec3, SplineError> {
        self.validate()?;
        let (span_u, local_u) = locate_span(u, self.width - 3);
        let (span_v, local_v) = locate_span(v, self.height - 3);
        Ok(self.evaluate_span(span_u, span_v, local_u, local_v))
    }

    /// Generate the renderer-facing triangle view while preserving the source
    /// control net and per-span tessellation settings.
    pub fn tessellate(&self) -> Result<MeshData, SplineError> {
        self.validate()?;
        let spans_u = self.width as usize - 3;
        let spans_v = self.height as usize - 3;
        let step_u = self.segments_per_span_u as usize;
        let step_v = self.segments_per_span_v as usize;
        let width = spans_u * step_u + 1;
        let height = spans_v * step_v + 1;
        let mut vertices = Vec::with_capacity(width * height);
        let mut indices = Vec::with_capacity((width - 1) * (height - 1) * 6);

        for y in 0..height {
            let v = y as f32 / (height - 1) as f32;
            for x in 0..width {
                let u = x as f32 / (width - 1) as f32;
                let (span_u, local_u) = locate_span(u, spans_u as u16);
                let (span_v, local_v) = locate_span(v, spans_v as u16);
                let position = self.evaluate_span(span_u, span_v, local_u, local_v);
                let tangent_u = self.derivative_u(span_u, span_v, local_u, local_v);
                let tangent_v = self.derivative_v(span_u, span_v, local_u, local_v);
                vertices.push(VertexData {
                    position,
                    normal: tangent_u.cross(tangent_v).normalize_or_zero(),
                    uv: Vec2::new(u, v),
                });
            }
        }

        for y in 0..height - 1 {
            for x in 0..width - 1 {
                let a = (y * width + x) as u16;
                let b = a + 1;
                let c = a + width as u16;
                let d = c + 1;
                indices.extend_from_slice(&[a, b, c, b, d, c]);
            }
        }
        Ok(MeshData { vertices, indices })
    }

    fn evaluate_span(&self, span_u: u16, span_v: u16, u: f32, v: f32) -> Vec3 {
        let bu = bspline_basis(u);
        let bv = bspline_basis(v);
        let mut point = Vec3::ZERO;
        for (row, weight_v) in bv.iter().enumerate() {
            for (column, weight_u) in bu.iter().enumerate() {
                let index = (span_v as usize + row) * self.width as usize + span_u as usize + column;
                point += self.control_points[index] * (*weight_u * *weight_v);
            }
        }
        point
    }

    fn derivative_u(&self, span_u: u16, span_v: u16, u: f32, v: f32) -> Vec3 {
        let du = bspline_basis_derivative(u);
        let bv = bspline_basis(v);
        let mut tangent = Vec3::ZERO;
        for (row, weight_v) in bv.iter().enumerate() {
            for (column, weight_u) in du.iter().enumerate() {
                let index = (span_v as usize + row) * self.width as usize + span_u as usize + column;
                tangent += self.control_points[index] * (*weight_u * *weight_v);
            }
        }
        tangent
    }

    fn derivative_v(&self, span_u: u16, span_v: u16, u: f32, v: f32) -> Vec3 {
        let bu = bspline_basis(u);
        let dv = bspline_basis_derivative(v);
        let mut tangent = Vec3::ZERO;
        for (row, weight_v) in dv.iter().enumerate() {
            for (column, weight_u) in bu.iter().enumerate() {
                let index = (span_v as usize + row) * self.width as usize + span_u as usize + column;
                tangent += self.control_points[index] * (*weight_u * *weight_v);
            }
        }
        tangent
    }
}

fn locate_span(parameter: f32, span_count: u16) -> (u16, f32) {
    let scaled = parameter.clamp(0.0, 1.0) * span_count as f32;
    if scaled >= span_count as f32 {
        (span_count - 1, 1.0)
    } else {
        (scaled.floor() as u16, scaled.fract())
    }
}

fn bspline_basis(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    let s = 1.0 - t;
    [s * s * s / 6.0, (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0,
     (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0, t3 / 6.0]
}

fn bspline_basis_derivative(t: f32) -> [f32; 4] {
    let s = 1.0 - t;
    let t2 = t * t;
    [-0.5 * s * s, 1.5 * t2 - 2.0 * t, -1.5 * t2 + t + 0.5, 0.5 * t2]
}

fn bernstein(t: f32) -> [f32; 4] {
    let s = 1.0 - t;
    [s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t]
}

fn bernstein_derivative(t: f32) -> [f32; 4] {
    let s = 1.0 - t;
    [-3.0 * s * s, 3.0 * s * s - 6.0 * t * s, 6.0 * t * s - 3.0 * t * t, 3.0 * t * t]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplineError {
    InvalidResolution { segments_u: u16, segments_v: u16, max_segments: u16 },
    ControlGridTooSmall { width: u16, height: u16 },
    ControlPointCount { expected: usize, actual: usize },
    TessellationTooLarge { vertices_u: usize, vertices_v: usize },
}

impl fmt::Display for SplineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidResolution { segments_u, segments_v, max_segments } => write!(
                f,
                "spline patch resolution {segments_u}x{segments_v} must be within 1..={max_segments}",
            ),
            Self::ControlGridTooSmall { width, height } => write!(f, "B-spline control grid {width}x{height} must be at least 4x4"),
            Self::ControlPointCount { expected, actual } => write!(f, "B-spline control grid needs {expected} points, received {actual}"),
            Self::TessellationTooLarge { vertices_u, vertices_v } => write!(f, "B-spline tessellation {vertices_u}x{vertices_v} exceeds the 16-bit mesh index limit"),
        }
    }
}

impl std::error::Error for SplineError {}
