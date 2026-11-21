use crate::mesh::{MeshData, VertexData};
use prim_math::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Editable polygon control cage with a non-destructive Catmull–Clark level.
/// `points` and `faces` are the asset source; subdivided topology and the
/// triangle mesh are generated views.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubdivisionCage {
    pub points: Vec<Vec3>,
    /// Each face is a counter-clockwise loop of control point indices.
    pub faces: Vec<Vec<u32>>,
    pub levels: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubdivisionError {
    EmptyControlCage,
    FaceTooSmall { face: usize },
    PointIndexOutOfRange { face: usize, index: u32 },
    RepeatedPoint { face: usize, index: u32 },
    NonManifoldEdge { first: u32, second: u32 },
    TooManyLevels { levels: u8, max_levels: u8 },
    TooManyRenderVertices { count: usize },
}

impl SubdivisionCage {
    pub const MAX_LEVELS: u8 = 6;

    pub fn new(points: Vec<Vec3>, faces: Vec<Vec<u32>>, levels: u8) -> Result<Self, SubdivisionError> {
        let cage = Self { points, faces, levels };
        cage.validate()?;
        Ok(cage)
    }

    pub fn validate(&self) -> Result<(), SubdivisionError> {
        if self.points.is_empty() || self.faces.is_empty() {
            return Err(SubdivisionError::EmptyControlCage);
        }
        if self.levels > Self::MAX_LEVELS {
            return Err(SubdivisionError::TooManyLevels { levels: self.levels, max_levels: Self::MAX_LEVELS });
        }
        let mut edge_faces: BTreeMap<(u32, u32), usize> = BTreeMap::new();
        for (face_id, face) in self.faces.iter().enumerate() {
            if face.len() < 3 {
                return Err(SubdivisionError::FaceTooSmall { face: face_id });
            }
            let mut seen = BTreeSet::new();
            for &index in face {
                if index as usize >= self.points.len() {
                    return Err(SubdivisionError::PointIndexOutOfRange { face: face_id, index });
                }
                if !seen.insert(index) {
                    return Err(SubdivisionError::RepeatedPoint { face: face_id, index });
                }
            }
            for edge in 0..face.len() {
                let a = face[edge];
                let b = face[(edge + 1) % face.len()];
                let key = ordered_edge(a, b);
                let count = edge_faces.entry(key).or_default();
                *count += 1;
                if *count > 2 {
                    return Err(SubdivisionError::NonManifoldEdge { first: key.0, second: key.1 });
                }
            }
        }
        Ok(())
    }

    /// Produce the requested subdivision without changing the source cage.
    pub fn subdivided_control_mesh(&self) -> Result<(Vec<Vec3>, Vec<Vec<u32>>), SubdivisionError> {
        self.validate()?;
        let mut points = self.points.clone();
        let mut faces = self.faces.clone();
        for _ in 0..self.levels {
            (points, faces) = subdivide_once(&points, &faces)?;
        }
        Ok((points, faces))
    }

    /// Triangulate the generated polygon surface for rendering. The original
    /// cage remains available for editing, serialization, and later rebuilds.
    pub fn to_mesh(&self) -> Result<MeshData, SubdivisionError> {
        let (points, faces) = self.subdivided_control_mesh()?;
        if points.len() > u16::MAX as usize + 1 {
            return Err(SubdivisionError::TooManyRenderVertices { count: points.len() });
        }

        let mut accumulated_normals = vec![Vec3::ZERO; points.len()];
        let mut indices = Vec::new();
        for face in &faces {
            for corner in 1..face.len() - 1 {
                let tri = [face[0], face[corner], face[corner + 1]];
                let a = points[tri[0] as usize];
                let b = points[tri[1] as usize];
                let c = points[tri[2] as usize];
                let normal = (b - a).cross(c - a);
                for &index in &tri {
                    accumulated_normals[index as usize] += normal;
                    indices.push(index as u16);
                }
            }
        }

        let bounds = points.iter().fold((Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)), |(min, max), p| {
            (min.min(*p), max.max(*p))
        });
        let size = bounds.1 - bounds.0;
        let vertices = points
            .iter()
            .enumerate()
            .map(|(index, position)| VertexData {
                position: *position,
                normal: accumulated_normals[index].normalize_or_zero(),
                // Stable planar preview UVs; authored UV attributes can be
                // added to the source cage independently of its topology.
                uv: Vec2::new(
                    if size.x.abs() > f32::EPSILON { (position.x - bounds.0.x) / size.x } else { 0.0 },
                    if size.z.abs() > f32::EPSILON { (position.z - bounds.0.z) / size.z } else { 0.0 },
                ),
            })
            .collect();
        Ok(MeshData { vertices, indices })
    }
}

fn subdivide_once(points: &[Vec3], faces: &[Vec<u32>]) -> Result<(Vec<Vec3>, Vec<Vec<u32>>), SubdivisionError> {
    let face_points: Vec<Vec3> = faces.iter().map(|face| {
        face.iter().map(|&i| points[i as usize]).sum::<Vec3>() / face.len() as f32
    }).collect();
    let mut edges: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    let mut vertex_faces = vec![Vec::new(); points.len()];
    let mut vertex_edges = vec![BTreeSet::new(); points.len()];
    for (face_id, face) in faces.iter().enumerate() {
        for &vertex in face {
            vertex_faces[vertex as usize].push(face_id);
        }
        for i in 0..face.len() {
            let a = face[i];
            let b = face[(i + 1) % face.len()];
            edges.entry(ordered_edge(a, b)).or_default().push(face_id);
            vertex_edges[a as usize].insert(b);
            vertex_edges[b as usize].insert(a);
        }
    }
    let projected_vertices = points.len() + edges.len() + faces.len();
    if projected_vertices > u16::MAX as usize + 1 {
        return Err(SubdivisionError::TooManyRenderVertices { count: projected_vertices });
    }

    let mut output_points = Vec::new();
    let mut updated_vertices = Vec::with_capacity(points.len());
    for (vertex_id, &point) in points.iter().enumerate() {
        let neighbors = &vertex_edges[vertex_id];
        let boundary_neighbors: Vec<u32> = neighbors
            .iter()
            .copied()
            .filter(|neighbor| edges.get(&ordered_edge(vertex_id as u32, *neighbor)).is_some_and(|incident| incident.len() == 1))
            .collect();
        if boundary_neighbors.len() == 2 {
            updated_vertices.push((point * 6.0 + points[boundary_neighbors[0] as usize] + points[boundary_neighbors[1] as usize]) / 8.0);
        } else if !neighbors.is_empty() && !vertex_faces[vertex_id].is_empty() {
            let n = neighbors.len() as f32;
            let average_face = vertex_faces[vertex_id].iter().map(|&face| face_points[face]).sum::<Vec3>() / vertex_faces[vertex_id].len() as f32;
            let average_edge = neighbors.iter().map(|&neighbor| (point + points[neighbor as usize]) * 0.5).sum::<Vec3>() / n;
            updated_vertices.push((average_face + average_edge * 2.0 + point * (n - 3.0)) / n);
        } else {
            updated_vertices.push(point);
        }
    }
    output_points.extend(updated_vertices);

    let mut edge_point_indices = BTreeMap::new();
    for (&edge, incident_faces) in &edges {
        let point_a = points[edge.0 as usize];
        let point_b = points[edge.1 as usize];
        let edge_point = if incident_faces.len() == 2 {
            (point_a + point_b + face_points[incident_faces[0]] + face_points[incident_faces[1]]) * 0.25
        } else {
            (point_a + point_b) * 0.5
        };
        let index = output_points.len() as u32;
        output_points.push(edge_point);
        edge_point_indices.insert(edge, index);
    }

    let mut face_point_indices = Vec::with_capacity(face_points.len());
    for point in face_points {
        face_point_indices.push(output_points.len() as u32);
        output_points.push(point);
    }

    let mut output_faces = Vec::new();
    for (face_id, face) in faces.iter().enumerate() {
        for corner in 0..face.len() {
            let current = face[corner];
            let next = face[(corner + 1) % face.len()];
            let previous = face[(corner + face.len() - 1) % face.len()];
            output_faces.push(vec![
                current,
                edge_point_indices[&ordered_edge(current, next)],
                face_point_indices[face_id],
                edge_point_indices[&ordered_edge(previous, current)],
            ]);
        }
    }
    Ok((output_points, output_faces))
}

fn ordered_edge(a: u32, b: u32) -> (u32, u32) {
    if a < b { (a, b) } else { (b, a) }
}

impl fmt::Display for SubdivisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyControlCage => write!(f, "subdivision cage needs control points and faces"),
            Self::FaceTooSmall { face } => write!(f, "subdivision face {face} has fewer than three points"),
            Self::PointIndexOutOfRange { face, index } => write!(f, "subdivision face {face} references missing point {index}"),
            Self::RepeatedPoint { face, index } => write!(f, "subdivision face {face} repeats point {index}"),
            Self::NonManifoldEdge { first, second } => write!(f, "subdivision edge ({first}, {second}) belongs to more than two faces"),
            Self::TooManyLevels { levels, max_levels } => write!(f, "subdivision level {levels} exceeds the configured maximum {max_levels}"),
            Self::TooManyRenderVertices { count } => write!(f, "subdivision output has {count} vertices, exceeding the 16-bit mesh index limit"),
        }
    }
}

impl std::error::Error for SubdivisionError {}
