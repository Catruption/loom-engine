//! The math primitives. Re-exports glam for the common types,
//! adds `Frame` (the orientation primitive) on top.

pub use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};

/// A local coordinate frame: three orthogonal unit vectors.
///
/// This is the primitive for "orientation." It is not a quaternion,
/// not Euler angles, not a matrix. It is the *meaning* that all of
/// those are parameterizations of.
///
/// A body's `LocalSpace` (used for gravity, wall-climbing, portal
/// gravity flips) is a `Frame`. The player's "up" is `frame.up`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
}

impl Frame {
    /// The default frame: +X right, +Y up, -Z forward (right-handed).
    pub const IDENTITY: Frame = Frame {
        right: Vec3::X,
        up: Vec3::Y,
        forward: Vec3::NEG_Z,
    };

    pub fn from_quat(q: Quat) -> Self {
        let m = Mat3::from_quat(q);
        Self {
            right: m.x_axis,
            up: m.y_axis,
            forward: -m.z_axis,
        }
    }

    pub fn to_quat(self) -> Quat {
        let m = Mat3::from_cols(self.right, self.up, -self.forward);
        Quat::from_mat3(&m)
    }

    pub fn to_mat4(self, translation: Vec3) -> Mat4 {
        Mat4::from_cols(
            self.right.extend(0.0),
            self.up.extend(0.0),
            (-self.forward).extend(0.0),
            translation.extend(1.0),
        )
    }

    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let f = (target - eye).normalize_or_zero();
        let r = f.cross(up).normalize_or_zero();
        let u = r.cross(f);
        Self { right: r, up: u, forward: f }
    }

    /// Compose this frame with a rotation (in world space).
    pub fn rotate(self, q: Quat) -> Self {
        Self::from_quat(q * self.to_quat())
    }
}

/// A position and orientation used for local anchors and world transforms.
///
/// Roblox joints store two endpoint frames (`C0` and `C1`). A `Pose` is the
/// backend-neutral equivalent: it can describe a hand grip, hat offset,
/// attachment point, or physics constraint endpoint without a special class.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub position: Vec3,
    pub frame: Frame,
}

impl Pose {
    pub const IDENTITY: Pose = Pose {
        position: Vec3::ZERO,
        frame: Frame::IDENTITY,
    };

    pub const fn new(position: Vec3, frame: Frame) -> Self {
        Self { position, frame }
    }

    pub fn from_quat(position: Vec3, rotation: Quat) -> Self {
        Self {
            position,
            frame: Frame::from_quat(rotation),
        }
    }

    /// Transform a point from this pose's local space into its parent space.
    pub fn transform_point(self, point: Vec3) -> Vec3 {
        self.position + self.frame.to_quat() * point
    }

    /// Transform a direction, without applying this pose's translation.
    pub fn transform_vector(self, vector: Vec3) -> Vec3 {
        self.frame.to_quat() * vector
    }

    /// Compose this parent pose with a pose expressed in its local space.
    pub fn compose(self, local: Pose) -> Pose {
        let parent_rotation = self.frame.to_quat();
        Pose {
            position: self.position + parent_rotation * local.position,
            frame: Frame::from_quat(parent_rotation * local.frame.to_quat()),
        }
    }

    /// Return this pose expressed as a transform from its parent back to local.
    pub fn inverse(self) -> Pose {
        let inverse_rotation = self.frame.to_quat().conjugate();
        Pose {
            position: inverse_rotation * -self.position,
            frame: Frame::from_quat(inverse_rotation),
        }
    }

    /// Express a world/parent-space pose relative to this pose.
    pub fn relative_to(self, parent: Pose) -> Pose {
        parent.inverse().compose(self)
    }
}

impl Default for Pose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Default for Frame {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_round_trips_through_quat() {
        let f = Frame::IDENTITY;
        let q = f.to_quat();
        let f2 = Frame::from_quat(q);
        assert!((f2.right - f.right).length() < 1e-5);
        assert!((f2.up - f.up).length() < 1e-5);
        assert!((f2.forward - f.forward).length() < 1e-5);
    }

    #[test]
    fn look_at_z_is_forward() {
        let f = Frame::look_at(Vec3::ZERO, Vec3::new(0.0, 0.0, -5.0), Vec3::Y);
        assert!((f.forward - Vec3::NEG_Z).length() < 1e-5);
        assert!((f.up - Vec3::Y).length() < 1e-5);
    }

    #[test]
    fn to_mat4_is_orthogonal() {
        let f = Frame::look_at(Vec3::new(1.0, 2.0, 3.0), Vec3::ZERO, Vec3::Y);
        let m = f.to_mat4(Vec3::new(1.0, 2.0, 3.0));
        let inv = m.inverse();
        let prod = m * inv;
        let id = Mat4::IDENTITY;
        for i in 0..4 {
            for j in 0..4 {
                assert!((prod.col(i)[j] - id.col(i)[j]).abs() < 1e-4);
            }
        }
    }
}
