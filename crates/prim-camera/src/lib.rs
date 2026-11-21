//! Player-owned viewpoints and render-job outputs.
//!
//! A camera is not a free-floating director here. One `PlayerSlot` owns one
//! `Viewpoint`; the viewpoint has a `ViewTarget` relation and a reusable
//! behavior. Retargeting the relation is all that is needed to follow another
//! entity, ride a physics body, use a named anchor, or become a freecam.
//!
//! `ClassicView` is the source-backed 2016 ClassicCamera behavior: focus,
//! zoom, pitch/yaw, input sensitivity, and placement are the same operations in
//! the same order. Roblox has no Cinemachine-style virtual-camera stack, and
//! Prim does not use one as its primary camera model. Other visual passes
//! borrow the resulting `CameraOutput`; they do not become competing cameras.

use prim_core::Entity;
use prim_math::{Frame, Pose, Quat, Vec2, Vec3};
use std::f32::consts::PI;

/// Default camera field of view from `Camera.cpp`.
pub const ROBLOX_FOV_DEGREES: f32 = 70.0;
/// Character camera spawn zoom and first-person cutoff from the Lua script.
pub const ROBLOX_SPAWN_ZOOM: f32 = 12.5;
pub const ROBLOX_FIRST_PERSON_ZOOM: f32 = 2.0;
/// Source `HEAD_OFFSET`: torso/root focus plus this local vector.
pub const ROBLOX_HEAD_OFFSET: Vec3 = Vec3::new(0.0, 1.5, 0.0);
/// Source shift-lock third-person shoulder offset.
pub const ROBLOX_SHOULDER_OFFSET: f32 = 1.75;
/// `PopperCam` pulls the camera toward the focus by this amount each frame
/// after an obstruction clears.
pub const ROBLOX_POP_RESTORE_RATE: f32 = 0.3;
/// Source near-clip depth used both for ray targets and the focus-side offset.
pub const ROBLOX_NEAR_CLIP_OFFSET: f32 = 0.5;
/// Source zoom-change epsilon that resets the pop history.
pub const ROBLOX_ZOOM_CHANGE_EPSILON: f32 = 0.001;
/// Source `TransparencyController.MAX_TWEEN_RATE` in per-second units.
pub const ROBLOX_LOCAL_FADE_RATE: f32 = 2.8;
/// Source non-inertial `OnMouseWheel`: one whole notch is `1.4` zoom units.
pub const ROBLOX_WHEEL_ZOOM_PER_NOTCH: f32 = 1.4;

/// Source `CAST_SCREEN_SCALES`: center, top-left, top-right, bottom-right,
/// bottom-left. The order is kept even though the maximum is order-independent.
pub const fn classic_occlusion_screen_scales() -> [Vec2; 5] {
    [
        Vec2::new(0.5, 0.5),
        Vec2::new(0.0, 0.0),
        Vec2::new(1.0, 0.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(0.0, 1.0),
    ]
}

/// Source `TransparencyController` target for the local subject: zero unless
/// the camera is closer than 7 studs, then one extra opacity step per 5 studs.
/// The `0.5` cutoff prevents a barely visible half-fade at medium zoom.
pub fn local_subject_transparency(camera_distance: f32) -> f32 {
    let target = (7.0 - camera_distance) / 5.0;
    if target < 0.5 {
        return 0.0;
    }
    target.clamp(0.0, 1.0)
}

/// Advance a local subject fade toward its target with the source rate limit.
/// The value is rounded to two decimals, as in the traced Lua controller.
pub fn step_local_subject_fade(current: f32, target: f32, dt: f32) -> f32 {
    let max_delta = ROBLOX_LOCAL_FADE_RATE * dt.max(0.0);
    let delta = (target - current).clamp(-max_delta, max_delta);
    ((current + delta).clamp(0.0, 1.0) * 100.0).round() / 100.0
}

/// Source `rk4Integrator()` from `characterCameraScript.rbxmx`.
///
/// `ZoomCameraBy()` does not add the wheel scale directly. It treats the scale
/// as a velocity and integrates it over `t = 1` with an acceleration that grows
/// with distance. The returned velocity is discarded by the Lua script; only
/// the position is stored as the new camera zoom.
pub fn classic_zoom_integrate(position: f32, velocity: f32, time_step: f32) -> f32 {
    if velocity == 0.0 || time_step == 0.0 {
        return position;
    }
    let direction = if velocity < 0.0 { -1.0 } else { 1.0 };
    let acceleration = |p: f32| direction * (p / 3.3 + 0.5).max(1.0);

    let p1 = position;
    let v1 = velocity;
    let a1 = acceleration(p1);
    let p2 = p1 + v1 * (time_step * 0.5);
    let v2 = v1 + a1 * (time_step * 0.5);
    let a2 = acceleration(p2);
    let p3 = p1 + v2 * (time_step * 0.5);
    let v3 = v1 + a2 * (time_step * 0.5);
    let a3 = acceleration(p3);
    let p4 = p1 + v3 * time_step;
    let v4 = v1 + a3 * time_step;
    // Source also computes a4 for the discarded velocity result.
    let _a4 = acceleration(p4);

    p1 + (v1 + 2.0 * v2 + 2.0 * v3 + v4) * (time_step / 6.0)
}

/// Convert a platform wheel value into source-style notch units.
///
/// Roblox treats a whole wheel notch as `±1`. X11 reports that directly, while
/// KDE/Wayland can report fractions of a notch. A fractional event must change
/// zoom immediately: waiting for a threshold makes smooth scrolling move only
/// on every other event. `fractional_notch` is the caller's device scale, i.e.
/// how much raw axis value equals one source notch.
pub fn wheel_zoom_notches(raw: f32, fractional_notch: f32) -> f32 {
    if !raw.is_finite() || !fractional_notch.is_finite() || fractional_notch <= 0.0 {
        return 0.0;
    }
    if raw.abs() >= 0.5 {
        raw.signum()
    } else {
        raw / fractional_notch
    }
}

/// What a viewpoint is currently observing. This is a relation target, not a
/// parent transform: a camera observes bodies without becoming a body.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewTarget {
    /// Follow a scene entity's current pose.
    Entity(Entity),
    /// Follow a physics body slot directly.
    Body(usize),
    /// Follow a named anchor on an entity, composed with that entity's pose.
    Anchor(Entity, String),
    /// A world-space pose owned by the player slot, used for freecam or fixed
    /// observation. Moving it is just retargeting the same viewpoint.
    Free(Pose),
}

impl ViewTarget {
    /// Convenience for anchor labels that are static strings.
    pub fn anchor(entity: Entity, id: impl Into<String>) -> Self {
        Self::Anchor(entity, id.into())
    }
}

/// Tuning data for the source-backed orbit behavior. Nothing here names a
/// player or character; a subject is only a `Pose` with a local focus offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitConfig {
    pub min_pitch: f32,
    pub max_pitch: f32,
    pub min_zoom: f32,
    pub max_zoom: f32,
    /// Reference pixels used by the mouse sensitivity pair.
    pub mouse_reference: Vec2,
    /// Total radians applied when the mouse moves the full reference width or
    /// height. Source mouse values are `(4*pi, 1.9*pi)` over `(1920, 1200)`.
    pub mouse_sensitivity: Vec2,
    pub head_offset: Vec3,
    pub shoulder_offset: f32,
    pub fov_degrees: f32,
}

impl OrbitConfig {
    /// Desktop ClassicCamera constants from `characterCameraScript.rbxmx`.
    pub fn classic_roblox() -> Self {
        Self {
            min_pitch: -80.0_f32.to_radians(),
            max_pitch: 80.0_f32.to_radians(),
            min_zoom: 0.5,
            max_zoom: 400.0,
            mouse_reference: Vec2::new(1920.0, 1200.0),
            mouse_sensitivity: Vec2::new(4.0 * PI, 1.9 * PI),
            head_offset: ROBLOX_HEAD_OFFSET,
            shoulder_offset: ROBLOX_SHOULDER_OFFSET,
            fov_degrees: ROBLOX_FOV_DEGREES,
        }
    }
}

/// One frame's camera intent. Mouse deltas are in pixels, yaw/pitch are
/// radians, and `zoom_delta` is the source `ZoomCameraBy` velocity, not a
/// direct stud offset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraInput {
    pub mouse_delta: Vec2,
    pub yaw_delta: f32,
    pub pitch_delta: f32,
    pub zoom_delta: f32,
    pub shift_lock: bool,
}

impl CameraInput {
    pub fn mouse(delta: Vec2) -> Self {
        Self { mouse_delta: delta, ..Self::default() }
    }
}

/// Source `Enum.MouseBehavior` states used by ClassicCamera. These are output
/// policy from the viewpoint, not window-system calls in the camera crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseBehavior {
    Default,
    LockCurrentPosition,
    LockCenter,
}

/// `RootCamera.UpdateMouseBehavior()`: first person or shift lock locks the
/// cursor to center, right/middle drag locks it where the drag began, and the
/// ordinary third-person state leaves it alone.
pub fn classic_mouse_behavior(
    first_person: bool,
    shift_lock: bool,
    mouse_panning: bool,
) -> MouseBehavior {
    if first_person || shift_lock {
        MouseBehavior::LockCenter
    } else if mouse_panning {
        MouseBehavior::LockCurrentPosition
    } else {
        MouseBehavior::Default
    }
}

/// Retained ClassicCamera state. Input writes this state; it never writes a
/// render output directly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClassicView {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub config: OrbitConfig,
}

impl ClassicView {
    pub fn classic_roblox() -> Self {
        Self {
            yaw: 0.0,
            // Source `setLookBehindCharacter()` uses the torso lookVector minus
            // (0, 0.23, 0). The source torso CFrame has yaw 180, so its
            // lookVector is +Z; this harness uses the same frame yawed 180 as a
            // whole, which makes the equivalent default look -Z. No input flip
            // is needed: camera look, character front, and W all share the one
            // global frame choice.
            pitch: -0.226,
            zoom: ROBLOX_SPAWN_ZOOM,
            config: OrbitConfig::classic_roblox(),
        }
    }

    /// Rotate and zoom from one frame of intent. The update order matches the
    /// source: rotate the previous look, then store the new zoom.
    pub fn apply_input(&mut self, input: CameraInput) {
        self.apply_input_with_actual_zoom(input, self.zoom);
    }

    /// Apply intent using the camera's current rendered distance as the RK4
    /// starting point, matching source `GetCameraActualZoom()`. Callers without
    /// an occlusion post-pass can pass `self.zoom` instead.
    pub fn apply_input_with_actual_zoom(&mut self, input: CameraInput, actual_zoom: f32) {
        let reference = self.config.mouse_reference.max(Vec2::ONE);
        let mouse_yaw = input.mouse_delta.x / reference.x * self.config.mouse_sensitivity.x;
        let mouse_pitch = input.mouse_delta.y / reference.y * self.config.mouse_sensitivity.y;
        self.yaw += mouse_yaw + input.yaw_delta;
        self.pitch = (self.pitch - mouse_pitch + input.pitch_delta)
            .clamp(self.config.min_pitch, self.config.max_pitch);
        if input.zoom_delta != 0.0 {
            let start = actual_zoom.max(self.config.min_zoom);
            self.zoom = classic_zoom_integrate(start, input.zoom_delta, 1.0)
                .clamp(self.config.min_zoom, self.config.max_zoom);
        }
    }

    /// World-space look direction derived from yaw and pitch.
    pub fn look(&self) -> Vec3 {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        Vec3::new(sin_yaw * cos_pitch, sin_pitch, -cos_yaw * cos_pitch).normalize()
    }

    pub fn is_first_person(&self) -> bool {
        self.zoom < ROBLOX_FIRST_PERSON_ZOOM
    }

    /// Compute the output from the resolved subject pose. The result is a
    /// value; it does not own an entity or mutate the world.
    pub fn output(&self, subject: Pose, shift_lock: bool) -> CameraOutput {
        let mut focus = subject.transform_point(self.config.head_offset);
        let look = self.look();
        if shift_lock && !self.is_first_person() {
            let flat = Vec3::new(look.x, 0.0, look.z).normalize_or_zero();
            let right = flat.cross(Vec3::Y).normalize_or_zero();
            if right.length_squared() > 0.0 {
                focus += right * self.config.shoulder_offset;
            }
        }
        let position = focus - look * self.zoom;
        let rotation = Frame::look_at(position, focus, Vec3::Y).to_quat();
        CameraOutput { position, focus, rotation, fov_degrees: self.config.fov_degrees }
    }
}

/// A posed camera result. Renderers consume this value and know nothing about
/// player slots, targets, or orbit state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraOutput {
    pub position: Vec3,
    pub focus: Vec3,
    pub rotation: Quat,
    pub fov_degrees: f32,
}

/// One obstruction query. The camera crate does not know what a physics body
/// is; it asks the owner for the first accepted hit along a finite segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OcclusionRay {
    pub origin: Vec3,
    pub direction: Vec3,
    pub max_distance: f32,
}

/// Tuning data for the traced classic occlusion pull-in. No character class is
/// named here; a caller decides which bodies are part of the followed subject
/// and which are transparent enough to see through.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OcclusionConfig {
    pub near_clip_offset: f32,
    pub restore_rate: f32,
    pub zoom_change_epsilon: f32,
}

impl OcclusionConfig {
    pub fn classic_roblox() -> Self {
        Self {
            near_clip_offset: ROBLOX_NEAR_CLIP_OFFSET,
            restore_rate: ROBLOX_POP_RESTORE_RATE,
            zoom_change_epsilon: ROBLOX_ZOOM_CHANGE_EPSILON,
        }
    }
}

/// Retained state for a pull-in post-pass. It is a capability of the same
/// player-owned viewpoint, not another camera with its own transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OcclusionState {
    pub enabled: bool,
    pub last_pop: f32,
    pub last_zoom: f32,
    pub config: OcclusionConfig,
}

impl OcclusionState {
    pub fn classic_roblox() -> Self {
        Self {
            enabled: true,
            last_pop: 0.0,
            last_zoom: 0.0,
            config: OcclusionConfig::classic_roblox(),
        }
    }

    /// Apply the source five-ray near-plane obstruction test to a placed
    /// camera. `cast` returns the distance to the first visible obstruction or
    /// `None` for a clear ray. The focus is intentionally not moved; only the
    /// camera translation advances along its own look, as in `PopperCam`.
    pub fn step<F>(&mut self, output: &mut CameraOutput, screen_size: Vec2, mut cast: F)
    where
        F: FnMut(OcclusionRay) -> Option<f32>,
    {
        if !self.enabled {
            self.last_pop = 0.0;
            self.last_zoom = (output.position - output.focus).length();
            return;
        }

        let look = prim_math::Frame::from_quat(output.rotation).forward.normalize_or_zero();
        let right = look.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(look).normalize_or_zero();
        let size = screen_size.max(Vec2::ONE);
        let half_fov = (output.fov_degrees * PI / 180.0) * 0.5;
        let image_plane_depth = size.y / (2.0 * half_fov.tan());
        let camera_front = output.position + look * self.config.near_clip_offset;
        let mut largest = 0.0_f32;

        for screen_scale in classic_occlusion_screen_scales() {
            let screen = size * screen_scale;
            let local = Vec3::new(
                screen.x - size.x * 0.5,
                size.y * 0.5 - screen.y,
                -image_plane_depth,
            );
            // Camera local -Z is forward. This is the same ScreenToWorld
            // construction as the 2016 PopperCam, without a CFrame type.
            let world = (right * local.x + up * local.y + look * (-local.z)).normalize_or_zero();
            let facing = world.dot(look).max(1.0e-6);
            let clip = output.position + world * (self.config.near_clip_offset / facing);
            let start = output.focus + (clip - camera_front);
            let delta = clip - start;
            let max_distance = delta.length();
            if max_distance <= 0.0 {
                continue;
            }
            let ray = OcclusionRay {
                origin: start,
                direction: delta / max_distance,
                max_distance,
            };
            if let Some(distance) = cast(ray) {
                largest = largest.max((max_distance - distance).max(0.0));
            }
        }

        let zoom_level = (output.position - output.focus).length();
        if (zoom_level - self.last_zoom).abs() > self.config.zoom_change_epsilon {
            self.last_pop = 0.0;
        }
        let pop = largest.max(self.last_pop);
        if pop > 0.0 {
            output.position += look * pop;
            self.last_pop = (pop - self.config.restore_rate).max(0.0);
        } else {
            self.last_pop = 0.0;
        }
        self.last_zoom = zoom_level;
    }
}

/// One player's owned viewpoint. This is a capability of a player slot, not a
/// world body and not one of several competing virtual cameras.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewpoint {
    pub owner: Entity,
    pub target: ViewTarget,
    pub behavior: ClassicView,
    pub occlusion: OcclusionState,
}

impl Viewpoint {
    pub fn new(owner: Entity, target: ViewTarget) -> Self {
        Self {
            owner,
            target,
            behavior: ClassicView::classic_roblox(),
            occlusion: OcclusionState::classic_roblox(),
        }
    }

    /// Retarget the same viewpoint. Following a vehicle, a ragdoll root, a
    /// named grip, or a freecam pose is a relation change, not a new system.
    pub fn retarget(&mut self, target: ViewTarget) {
        self.target = target;
    }

    pub fn apply_input(&mut self, input: CameraInput) {
        self.behavior.apply_input(input);
    }

    /// Apply input with the last rendered camera distance, the source
    /// `GetCameraActualZoom()` input to the RK4 zoom step.
    pub fn apply_input_with_actual_zoom(&mut self, input: CameraInput, actual_zoom: f32) {
        self.behavior.apply_input_with_actual_zoom(input, actual_zoom);
    }

    pub fn look(&self) -> Vec3 {
        self.behavior.look()
    }

    /// Resolve the current target through caller-owned world data, then derive
    /// this slot's single output. A missing target produces no output rather
    /// than a fabricated fallback camera position.
    pub fn output<F>(&self, resolve: F, shift_lock: bool) -> Option<CameraOutput>
    where
        F: FnOnce(&ViewTarget) -> Option<Pose>,
    {
        let subject = resolve(&self.target)?;
        Some(self.behavior.output(subject, shift_lock))
    }

    /// Place the viewpoint and then run the borrowed occlusion post-pass. The
    /// screen size and ray queries come from the owner; the camera crate only
    /// keeps the retained pop state.
    pub fn output_with_occlusion<F, C>(
        &mut self,
        resolve: F,
        shift_lock: bool,
        screen_size: Vec2,
        cast: C,
    ) -> Option<CameraOutput>
    where
        F: FnOnce(&ViewTarget) -> Option<Pose>,
        C: FnMut(OcclusionRay) -> Option<f32>,
    {
        let subject = resolve(&self.target)?;
        let mut output = self.behavior.output(subject, shift_lock);
        self.occlusion.step(&mut output, screen_size, cast);
        Some(output)
    }

    /// Obstruction traces are a relation policy: a freecam has no followed
    /// subject to protect, while a followed body can be ignored by its owner.
    pub fn set_occlusion_enabled(&mut self, enabled: bool) {
        self.occlusion.enabled = enabled;
    }
}

/// Player-slot ownership root. The slot entity can also own control, input,
/// replication, and team state; the camera is just one of its capabilities.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerSlot {
    pub entity: Entity,
    pub viewpoint: Viewpoint,
}

impl PlayerSlot {
    pub fn new(entity: Entity, target: ViewTarget) -> Self {
        Self { entity, viewpoint: Viewpoint::new(entity, target) }
    }

    pub fn view(&self) -> &Viewpoint {
        &self.viewpoint
    }

    pub fn view_mut(&mut self) -> &mut Viewpoint {
        &mut self.viewpoint
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_core::EntityAllocator;

    fn slot(target: ViewTarget) -> PlayerSlot {
        let mut entities = EntityAllocator::new();
        PlayerSlot::new(entities.spawn(), target)
    }

    fn subject() -> Pose {
        Pose::from_quat(Vec3::new(0.0, 4.0, 10.0), Quat::IDENTITY)
    }

    #[test]
    fn classic_view_uses_source_focus_and_placement() {
        let view = ClassicView::classic_roblox();
        let output = view.output(subject(), false);
        assert!((output.focus - Vec3::new(0.0, 5.5, 10.0)).length() < 1e-5);
        let expected_position = output.focus - view.look() * ROBLOX_SPAWN_ZOOM;
        assert!((output.position - expected_position).length() < 1e-5);
        assert!((output.fov_degrees - 70.0).abs() < 1e-5);
    }

    #[test]
    fn default_look_is_the_source_behind_torso_frame_rotated_180() {
        let view = ClassicView::classic_roblox();
        let look = view.look();
        let expected = Vec3::new(0.0, (-0.226_f32).sin(), -(-0.226_f32).cos()).normalize();
        assert!((look - expected).length() < 1.0e-6);

        let output = view.output(subject(), false);
        let flat = Vec3::new(look.x, 0.0, look.z).normalize();
        // W projects onto `flat`, which runs from the camera through the focus
        // and onward. That is the source "move away from the camera" direction
        // after the same global yaw-180 frame change as the source torso.
        assert!(flat.dot(output.position - output.focus) < -ROBLOX_SPAWN_ZOOM * 0.9);
    }

    #[test]
    fn pitch_clamps_and_zoom_stays_in_range() {
        let mut view = ClassicView::classic_roblox();
        view.apply_input(CameraInput { pitch_delta: 10.0, zoom_delta: -1000.0, ..CameraInput::default() });
        assert!((view.pitch - view.config.max_pitch).abs() < 1e-5);
        assert!((view.zoom - view.config.min_zoom).abs() < 1e-5);

        view.apply_input(CameraInput { pitch_delta: -10.0, zoom_delta: 1000.0, ..CameraInput::default() });
        assert!((view.pitch - view.config.min_pitch).abs() < 1e-5);
        assert!((view.zoom - view.config.max_zoom).abs() < 1e-5);
    }

    #[test]
    fn mouse_delta_uses_source_sensitivity() {
        let mut view = ClassicView::classic_roblox();
        // A quarter of the reference height stays inside the source pitch
        // clamp, so the raw sensitivity can be checked directly.
        view.apply_input(CameraInput::mouse(Vec2::new(480.0, 150.0)));
        assert!((view.yaw - PI).abs() < 1e-4);
        assert!((view.pitch - (-0.226 - 0.2375 * PI)).abs() < 1e-4);
    }

    #[test]
    fn retargeting_moves_the_same_player_owned_viewpoint() {
        let mut slot = slot(ViewTarget::Body(3));
        let body_pose = subject();
        let free_pose = Pose::from_quat(Vec3::new(100.0, 20.0, -5.0), Quat::IDENTITY);
        let resolve = |target: &ViewTarget| match target {
            ViewTarget::Body(3) => Some(body_pose),
            ViewTarget::Free(pose) => Some(*pose),
            _ => None,
        };

        let following = slot.view().output(resolve, false).unwrap();
        slot.view_mut().retarget(ViewTarget::Free(free_pose));
        let freecam = slot.view().output(resolve, false).unwrap();

        assert_eq!(following.focus, body_pose.position + ROBLOX_HEAD_OFFSET);
        assert_eq!(freecam.focus, free_pose.position + ROBLOX_HEAD_OFFSET);
        assert_eq!(slot.view().owner, slot.entity);
    }

    #[test]
    fn occlusion_pulls_camera_toward_focus_without_moving_focus() {
        let view = ClassicView::classic_roblox();
        let look = view.look();
        let mut output = view.output(subject(), false);
        let before = output.position;
        let focus = output.focus;
        let mut state = OcclusionState::classic_roblox();

        state.step(&mut output, Vec2::new(1920.0, 1200.0), |ray| {
            Some(ray.max_distance * 0.5)
        });

        assert!((output.focus - focus).length() < 1e-6);
        assert!((output.position - before).dot(look) > 0.0);
        assert!(state.last_pop > 0.0);
    }

    #[test]
    fn source_zoom_uses_rk4_acceleration() {
        let zoomed_in = classic_zoom_integrate(ROBLOX_SPAWN_ZOOM, -1.4, 1.0);
        let zoomed_out = classic_zoom_integrate(ROBLOX_SPAWN_ZOOM, 1.4, 1.0);
        assert!(zoomed_in < ROBLOX_SPAWN_ZOOM - 2.5);
        assert!(zoomed_out > ROBLOX_SPAWN_ZOOM + 2.5);
        assert_eq!(classic_zoom_integrate(12.5, 0.0, 1.0), 12.5);
    }

    #[test]
    fn wheel_zoom_keeps_fractional_events() {
        assert_eq!(wheel_zoom_notches(1.0, 0.25), 1.0);
        assert_eq!(wheel_zoom_notches(-1.0, 0.25), -1.0);
        assert!((wheel_zoom_notches(0.125, 0.25) - 0.5).abs() < 1e-6);
        assert!((wheel_zoom_notches(-0.125, 0.25) + 0.5).abs() < 1e-6);
        assert_eq!(wheel_zoom_notches(f32::NAN, 0.25), 0.0);
        assert_eq!(wheel_zoom_notches(0.25, 0.0), 0.0);
    }

    #[test]
    fn classic_mouse_behavior_follows_source_states() {
        assert_eq!(classic_mouse_behavior(false, false, false), MouseBehavior::Default);
        assert_eq!(classic_mouse_behavior(false, false, true), MouseBehavior::LockCurrentPosition);
        assert_eq!(classic_mouse_behavior(false, true, false), MouseBehavior::LockCenter);
        assert_eq!(classic_mouse_behavior(true, false, true), MouseBehavior::LockCenter);
    }

    #[test]
    fn local_fade_uses_source_distance_curve() {
        assert_eq!(local_subject_transparency(ROBLOX_SPAWN_ZOOM), 0.0);
        assert_eq!(local_subject_transparency(5.0), 0.0);
        assert!((local_subject_transparency(4.5) - 0.5).abs() < 1e-6);
        assert_eq!(local_subject_transparency(2.0), 1.0);
    }

    #[test]
    fn local_fade_tween_is_rate_limited() {
        assert!((step_local_subject_fade(0.0, 1.0, 1.0 / 60.0) - 0.05).abs() < 1e-6);
        assert_eq!(step_local_subject_fade(0.4, 0.0, 1.0), 0.0);
    }

    #[test]
    fn occlusion_respects_relation_policy() {
        let view = ClassicView::classic_roblox();
        let mut output = view.output(subject(), false);
        let before = output.position;
        let mut state = OcclusionState::classic_roblox();
        state.enabled = false;

        state.step(&mut output, Vec2::new(1920.0, 1200.0), |_| Some(0.0));

        assert_eq!(output.position, before);
        assert_eq!(state.last_pop, 0.0);
    }
}
