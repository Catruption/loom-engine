//! Generic, data-driven animation channels.
//!
//! Tracks address named properties rather than humanoid bones. A character
//! rig, a door, a camera, and a mesh effect can all consume the same sampled
//! values through their own target adapters.

use prim_core::Entity;
use prim_math::{Pose, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

mod flow;

pub use flow::{
    pose_state_from_clip, sample_pose_flow, ArcHint, Ease, PoseState, PoseVelocity, TransitionSpec,
    TwistHint,
};

pub const ANIMATION_FORMAT_VERSION: u32 = 2;

/// Integer microseconds keep clip times stable in files and across platforms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnimTime(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TargetPath(String);

impl TargetPath {
    pub fn new(path: impl Into<String>) -> Result<Self, AnimationError> {
        let path = path.into();
        if path.trim().is_empty() {
            return Err(AnimationError::EmptyTargetPath);
        }
        Ok(Self(path))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Values supported by the base animation sampler. Additional types can be
/// added when they have well-defined interpolation semantics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChannelValue {
    Scalar(f32),
    Vector3(Vec3),
    Rotation(Quat),
    Pose(Pose),
}

impl ChannelValue {
    fn same_type(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Scalar(_), Self::Scalar(_))
                | (Self::Vector3(_), Self::Vector3(_))
                | (Self::Rotation(_), Self::Rotation(_))
                | (Self::Pose(_), Self::Pose(_))
        )
    }

    fn is_finite(self) -> bool {
        match self {
            Self::Scalar(value) => value.is_finite(),
            Self::Vector3(value) => value.is_finite(),
            Self::Rotation(value) => value.is_finite() && value.length_squared() > 1e-12,
            Self::Pose(value) => {
                let rotation = value.frame.to_quat();
                value.position.is_finite()
                    && rotation.is_finite()
                    && rotation.length_squared() > 1e-12
            }
        }
    }

    fn normalized(self) -> Self {
        match self {
            Self::Rotation(value) => Self::Rotation(value.normalize()),
            Self::Pose(value) => Self::Pose(Pose::from_quat(
                value.position,
                value.frame.to_quat().normalize(),
            )),
            value => value,
        }
    }

    fn interpolate(self, other: Self, alpha: f32) -> Result<Self, AnimationError> {
        match (self, other) {
            (Self::Scalar(a), Self::Scalar(b)) => Ok(Self::Scalar(a + (b - a) * alpha)),
            (Self::Vector3(a), Self::Vector3(b)) => Ok(Self::Vector3(a.lerp(b, alpha))),
            (Self::Rotation(a), Self::Rotation(b)) => {
                Ok(Self::Rotation(a.slerp(b, alpha).normalize()))
            }
            (Self::Pose(a), Self::Pose(b)) => {
                let rotation = a.frame.to_quat().slerp(b.frame.to_quat(), alpha).normalize();
                Ok(Self::Pose(Pose::from_quat(
                    a.position.lerp(b.position, alpha),
                    rotation,
                )))
            }
            _ => Err(AnimationError::MismatchedValueTypes),
        }
    }

    fn apply_additive(self, delta: Self, weight: f32) -> Result<Self, AnimationError> {
        match (self, delta) {
            (Self::Scalar(base), Self::Scalar(delta)) => {
                Ok(Self::Scalar(base + delta * weight))
            }
            (Self::Vector3(base), Self::Vector3(delta)) => {
                Ok(Self::Vector3(base + delta * weight))
            }
            (Self::Rotation(base), Self::Rotation(delta)) => {
                let weighted_delta = Quat::IDENTITY.slerp(delta, weight).normalize();
                Ok(Self::Rotation((base * weighted_delta).normalize()))
            }
            (Self::Pose(base), Self::Pose(delta)) => {
                let weighted_rotation = Quat::IDENTITY
                    .slerp(delta.frame.to_quat(), weight)
                    .normalize();
                Ok(Self::Pose(Pose::from_quat(
                    base.position + delta.position * weight,
                    (base.frame.to_quat() * weighted_rotation).normalize(),
                )))
            }
            _ => Err(AnimationError::MismatchedValueTypes),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Keyframe {
    pub time: AnimTime,
    pub value: ChannelValue,
    #[doc(hidden)]
    pub extensions: BTreeMap<String, Value>,
}

impl Keyframe {
    pub fn new(time: AnimTime, value: ChannelValue) -> Self {
        Self {
            time,
            value,
            extensions: BTreeMap::new(),
        }
    }
}

/// The smallest source that describes a property's motion.
#[derive(Clone, Debug, PartialEq)]
pub enum MotionSource {
    Hold(ChannelValue),
    Linear {
        start: AnimTime,
        end: AnimTime,
        from: ChannelValue,
        to: ChannelValue,
    },
    Keys(Vec<Keyframe>),
}

impl MotionSource {
    pub fn hold(value: ChannelValue) -> Self {
        Self::Hold(value)
    }

    pub fn linear(
        start: AnimTime,
        end: AnimTime,
        from: ChannelValue,
        to: ChannelValue,
    ) -> Self {
        Self::Linear { start, end, from, to }
    }

    fn duration(&self) -> AnimTime {
        match self {
            Self::Hold(_) => AnimTime::default(),
            Self::Linear { end, .. } => *end,
            Self::Keys(keys) => keys.last().map_or(AnimTime::default(), |key| key.time),
        }
    }

    fn validate(&mut self, target: &TargetPath) -> Result<(), AnimationError> {
        match self {
            Self::Hold(value) => {
                if !value.is_finite() {
                    return Err(AnimationError::NonFiniteValue(target.clone()));
                }
                *value = (*value).normalized();
            }
            Self::Linear { start, end, from, to } => {
                if *start >= *end {
                    return Err(AnimationError::InvalidSegment(target.clone()));
                }
                if !(*from).is_finite() || !(*to).is_finite() {
                    return Err(AnimationError::NonFiniteValue(target.clone()));
                }
                if !(*from).same_type(*to) {
                    return Err(AnimationError::MismatchedValueTypes);
                }
                *from = (*from).normalized();
                *to = (*to).normalized();
            }
            Self::Keys(keys) => validate_keys(target, keys)?,
        }
        Ok(())
    }

    fn sample(&self, time: AnimTime) -> Result<ChannelValue, AnimationError> {
        match self {
            Self::Hold(value) => Ok(*value),
            Self::Linear { start, end, from, to } => {
                if time <= *start {
                    return Ok(*from);
                }
                if time >= *end {
                    return Ok(*to);
                }
                let alpha = (time.0 - start.0) as f32 / (end.0 - start.0) as f32;
                (*from).interpolate(*to, alpha)
            }
            Self::Keys(keys) => sample_keys(keys, time),
        }
    }
}

/// One animated property addressed by a target path. A simple hold or linear
/// move stores only the values and times it needs; authored curves store keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub target: TargetPath,
    source: MotionSource,
    source_extensions: BTreeMap<String, Value>,
    extensions: BTreeMap<String, Value>,
}

pub type MotionTrack = Track;

impl Track {
    pub fn new(target: TargetPath, keys: Vec<Keyframe>) -> Result<Self, AnimationError> {
        Self::from_source(target, MotionSource::Keys(keys))
    }

    pub fn hold(target: TargetPath, value: ChannelValue) -> Result<Self, AnimationError> {
        Self::from_source(target, MotionSource::Hold(value))
    }

    pub fn linear(
        target: TargetPath,
        start: AnimTime,
        end: AnimTime,
        from: ChannelValue,
        to: ChannelValue,
    ) -> Result<Self, AnimationError> {
        Self::from_source(target, MotionSource::linear(start, end, from, to))
    }

    pub fn from_source(
        target: TargetPath,
        mut source: MotionSource,
    ) -> Result<Self, AnimationError> {
        source.validate(&target)?;
        Ok(Self {
            target,
            source,
            source_extensions: BTreeMap::new(),
            extensions: BTreeMap::new(),
        })
    }

    pub fn source(&self) -> &MotionSource {
        &self.source
    }

    pub fn keys(&self) -> Option<&[Keyframe]> {
        match &self.source {
            MotionSource::Keys(keys) => Some(keys),
            _ => None,
        }
    }

    pub fn sample(&self, time: AnimTime) -> Result<ChannelValue, AnimationError> {
        self.source.sample(time)
    }
}

fn validate_keys(target: &TargetPath, keys: &mut [Keyframe]) -> Result<(), AnimationError> {
    if keys.is_empty() {
        return Err(AnimationError::EmptyTrack(target.clone()));
    }
    let first_value = keys[0].value;
    let mut previous_time: Option<AnimTime> = None;
    for key in keys {
        if !key.value.is_finite() {
            return Err(AnimationError::NonFiniteValue(target.clone()));
        }
        if !key.value.same_type(first_value) {
            return Err(AnimationError::MismatchedValueTypes);
        }
        if previous_time.is_some_and(|previous| previous >= key.time) {
            return Err(AnimationError::UnorderedKeys(target.clone()));
        }
        previous_time = Some(key.time);
        key.value = key.value.normalized();
    }
    Ok(())
}

fn sample_keys(keys: &[Keyframe], time: AnimTime) -> Result<ChannelValue, AnimationError> {
    let first = &keys[0];
    let last = &keys[keys.len() - 1];
    if time <= first.time {
        return Ok(first.value);
    }
    if time >= last.time {
        return Ok(last.value);
    }
    let upper = keys.partition_point(|key| key.time < time);
    let left = &keys[upper - 1];
    let right = &keys[upper];
    let span = (right.time.0 - left.time.0) as f32;
    let alpha = (time.0 - left.time.0) as f32 / span;
    left.value.interpolate(right.value, alpha)
}

/// A clip is a collection of independent property tracks, with no rig shape
/// assumptions. Asset metadata can identify a suggested viewer or rig map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimationClip {
    tracks: Vec<Track>,
    extensions: BTreeMap<String, Value>,
}

/// Generic motion clips are also usable as animation clips; the alias keeps
/// old call sites readable while the primitive grows beyond pose animation.
pub type MotionClip = AnimationClip;

impl AnimationClip {
    pub fn new(tracks: Vec<Track>) -> Result<Self, AnimationError> {
        for (index, track) in tracks.iter().enumerate() {
            if tracks[..index].iter().any(|prior| prior.target == track.target) {
                return Err(AnimationError::DuplicateTarget(track.target.clone()));
            }
        }
        Ok(Self {
            tracks,
            extensions: BTreeMap::new(),
        })
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn duration(&self) -> AnimTime {
        self.tracks
            .iter()
            .map(|track| track.source.duration())
            .max()
            .unwrap_or_default()
    }

    pub fn sample(&self, time: AnimTime) -> Result<Vec<(&TargetPath, ChannelValue)>, AnimationError> {
        self.tracks
            .iter()
            .map(|track| Ok((&track.target, track.sample(time)?)))
            .collect()
    }

    /// Sample this reusable clip through entity-specific bindings. Binding a
    /// different entity lets the same motion asset drive another compatible
    /// object or rig.
    pub fn sample_bound(
        &self,
        time: AnimTime,
        bindings: &MotionBindings,
    ) -> Result<Vec<(BoundTarget, ChannelValue)>, AnimationError> {
        let mut output: Vec<(BoundTarget, ChannelValue)> =
            Vec::with_capacity(self.tracks.len());
        for track in &self.tracks {
            let target = bindings
                .get(&track.target)
                .ok_or_else(|| AnimationError::MissingBinding(track.target.clone()))?;
            if output.iter().any(|(existing, _)| existing == target) {
                return Err(AnimationError::DuplicateResolvedTarget(track.target.clone()));
            }
            output.push((target.clone(), track.sample(time)?));
        }
        Ok(output)
    }

    pub fn from_json(json: &str) -> Result<Self, AnimationError> {
        let document: AnimationClipDocument = serde_json::from_str(json)
            .map_err(|error| AnimationError::InvalidDocument(error.to_string()))?;
        document.into_clip()
    }

    pub fn to_json(&self) -> Result<String, AnimationError> {
        let document = AnimationClipDocument::from_clip(self);
        serde_json::to_string_pretty(&document)
            .map_err(|error| AnimationError::InvalidDocument(error.to_string()))
    }
}

/// Concrete property on an entity. Asset clips store semantic `TargetPath`s;
/// bindings resolve those paths for each entity instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundTarget {
    pub entity: Entity,
    pub property: TargetPath,
}

#[derive(Clone, Debug, Default)]
pub struct MotionBindings {
    targets: BTreeMap<TargetPath, BoundTarget>,
}

impl MotionBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bind(
        &mut self,
        semantic_target: TargetPath,
        entity: Entity,
        property: TargetPath,
    ) -> Option<BoundTarget> {
        self.targets.insert(
            semantic_target,
            BoundTarget { entity, property },
        )
    }

    pub fn get(&self, semantic_target: &TargetPath) -> Option<&BoundTarget> {
        self.targets.get(semantic_target)
    }

    pub fn remove(&mut self, semantic_target: &TargetPath) -> Option<BoundTarget> {
        self.targets.remove(semantic_target)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Override,
    Additive,
}

/// A sampled animation contribution. A mask limits the layer to named
/// targets, so held-item animation can affect arms while idle motion continues
/// on the torso and legs.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationLayer {
    pub priority: i32,
    pub weight: f32,
    pub mode: BlendMode,
    pub mask: Option<BTreeSet<TargetPath>>,
    pub clip: AnimationClip,
    pub time: AnimTime,
}

impl AnimationLayer {
    pub fn new(clip: AnimationClip, mode: BlendMode) -> Self {
        Self {
            priority: 0,
            weight: 1.0,
            mode,
            mask: None,
            clip,
            time: AnimTime::default(),
        }
    }

    pub fn applies_to(&self, target: &TargetPath) -> bool {
        self.mask
            .as_ref()
            .map_or(true, |mask| mask.contains(target))
    }
}

/// Apply animation layers in ascending priority over the supplied rest/base
/// values. Equal priorities retain caller order. Additive channels are deltas
/// from identity; override channels blend toward the sampled value.
pub fn blend_layers(
    base: &BTreeMap<TargetPath, ChannelValue>,
    layers: &[AnimationLayer],
) -> Result<BTreeMap<TargetPath, ChannelValue>, AnimationError> {
    let mut output = base.clone();
    let mut ordered: Vec<_> = layers.iter().collect();
    ordered.sort_by_key(|layer| layer.priority);

    for layer in ordered {
        if !layer.weight.is_finite() {
            return Err(AnimationError::NonFiniteWeight);
        }
        let weight = layer.weight.clamp(0.0, 1.0);
        if weight == 0.0 {
            continue;
        }
        for (target, value) in layer.clip.sample(layer.time)? {
            if !layer.applies_to(target) {
                continue;
            }
            match layer.mode {
                BlendMode::Override => {
                    let blended = match output.get(target).copied() {
                        Some(current) => current.interpolate(value, weight)?,
                        None => value,
                    };
                    output.insert(target.clone(), blended);
                }
                BlendMode::Additive => {
                    let current = output
                        .get(target)
                        .copied()
                        .ok_or_else(|| AnimationError::MissingBaseTarget(target.clone()))?;
                    output.insert(target.clone(), current.apply_additive(value, weight)?);
                }
            }
        }
    }
    Ok(output)
}

/// Readable, versioned JSON form suitable for a `.prim.zip` entry. Extension
/// fields survive load/save so newer authoring tools can add metadata safely.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnimationClipDocument {
    pub format_version: u32,
    pub tracks: Vec<AnimationTrackDocument>,
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnimationTrackDocument {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MotionSourceDocument>,
    /// Version 1 compatibility; version 2 writes `source` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<AnimationKeyDocument>>,
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum MotionSourceDocument {
    Hold {
        value: AnimationValueDocument,
        #[serde(default, flatten)]
        extensions: BTreeMap<String, Value>,
    },
    Linear {
        start_micros: u64,
        end_micros: u64,
        from: AnimationValueDocument,
        to: AnimationValueDocument,
        #[serde(default, flatten)]
        extensions: BTreeMap<String, Value>,
    },
    Keys {
        keys: Vec<AnimationKeyDocument>,
        #[serde(default, flatten)]
        extensions: BTreeMap<String, Value>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AnimationKeyDocument {
    pub time_micros: u64,
    pub value: AnimationValueDocument,
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum AnimationValueDocument {
    Scalar(f32),
    Vector3([f32; 3]),
    Rotation([f32; 4]),
    Pose { position: [f32; 3], rotation: [f32; 4] },
}

impl AnimationClipDocument {
    pub fn into_clip(self) -> Result<AnimationClip, AnimationError> {
        if self.format_version != 1 && self.format_version != ANIMATION_FORMAT_VERSION {
            return Err(AnimationError::UnsupportedVersion(self.format_version));
        }
        let mut tracks = Vec::with_capacity(self.tracks.len());
        for document in self.tracks {
            let target = TargetPath::new(document.target)?;
            let (source, source_extensions) = match (self.format_version, document.source, document.keys) {
                (1, None, Some(keys)) => (MotionSource::Keys(decode_keys(keys)), BTreeMap::new()),
                (ANIMATION_FORMAT_VERSION, Some(source), None) => source.into_source(),
                (ANIMATION_FORMAT_VERSION, Some(source), Some(keys)) if keys.is_empty() => {
                    source.into_source()
                }
                _ => return Err(AnimationError::InvalidDocument(
                    "track source does not match animation format version".into(),
                )),
            };
            let mut track = Track::from_source(target, source)?;
            track.source_extensions = source_extensions;
            track.extensions = document.extensions;
            tracks.push(track);
        }
        let mut clip = AnimationClip::new(tracks)?;
        clip.extensions = self.extensions;
        Ok(clip)
    }

    fn from_clip(clip: &AnimationClip) -> Self {
        Self {
            format_version: ANIMATION_FORMAT_VERSION,
            tracks: clip
                .tracks
                .iter()
                .map(|track| AnimationTrackDocument {
                    target: track.target.0.clone(),
                    source: Some(MotionSourceDocument::from_source(
                        &track.source,
                        &track.source_extensions,
                    )),
                    keys: None,
                    extensions: track.extensions.clone(),
                })
                .collect(),
            extensions: clip.extensions.clone(),
        }
    }
}

fn decode_keys(keys: Vec<AnimationKeyDocument>) -> Vec<Keyframe> {
    keys.into_iter()
        .map(|key| Keyframe {
            time: AnimTime(key.time_micros),
            value: key.value.into_value(),
            extensions: key.extensions,
        })
        .collect()
}

impl MotionSourceDocument {
    fn into_source(self) -> (MotionSource, BTreeMap<String, Value>) {
        match self {
            Self::Hold { value, extensions } => {
                (MotionSource::Hold(value.into_value()), extensions)
            }
            Self::Linear {
                start_micros,
                end_micros,
                from,
                to,
                extensions,
            } => (
                MotionSource::Linear {
                    start: AnimTime(start_micros),
                    end: AnimTime(end_micros),
                    from: from.into_value(),
                    to: to.into_value(),
                },
                extensions,
            ),
            Self::Keys { keys, extensions } => {
                (MotionSource::Keys(decode_keys(keys)), extensions)
            }
        }
    }

    fn from_source(source: &MotionSource, extensions: &BTreeMap<String, Value>) -> Self {
        match source {
            MotionSource::Hold(value) => Self::Hold {
                value: AnimationValueDocument::from_value(*value),
                extensions: extensions.clone(),
            },
            MotionSource::Linear {
                start,
                end,
                from,
                to,
            } => Self::Linear {
                start_micros: start.0,
                end_micros: end.0,
                from: AnimationValueDocument::from_value(*from),
                to: AnimationValueDocument::from_value(*to),
                extensions: extensions.clone(),
            },
            MotionSource::Keys(keys) => Self::Keys {
                keys: keys
                    .iter()
                    .map(|key| AnimationKeyDocument {
                        time_micros: key.time.0,
                        value: AnimationValueDocument::from_value(key.value),
                        extensions: key.extensions.clone(),
                    })
                    .collect(),
                extensions: extensions.clone(),
            },
        }
    }
}

impl AnimationValueDocument {
    fn into_value(self) -> ChannelValue {
        match self {
            Self::Scalar(value) => ChannelValue::Scalar(value),
            Self::Vector3([x, y, z]) => ChannelValue::Vector3(Vec3::new(x, y, z)),
            Self::Rotation([x, y, z, w]) => ChannelValue::Rotation(Quat::from_xyzw(x, y, z, w)),
            Self::Pose {
                position: [x, y, z],
                rotation: [rx, ry, rz, rw],
            } => ChannelValue::Pose(Pose::from_quat(
                Vec3::new(x, y, z),
                Quat::from_xyzw(rx, ry, rz, rw),
            )),
        }
    }

    fn from_value(value: ChannelValue) -> Self {
        match value {
            ChannelValue::Scalar(value) => Self::Scalar(value),
            ChannelValue::Vector3(value) => Self::Vector3(value.to_array()),
            ChannelValue::Rotation(value) => Self::Rotation(value.to_array()),
            ChannelValue::Pose(value) => Self::Pose {
                position: value.position.to_array(),
                rotation: value.frame.to_quat().to_array(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnimationError {
    EmptyTargetPath,
    EmptyTrack(TargetPath),
    UnorderedKeys(TargetPath),
    InvalidSegment(TargetPath),
    NonFiniteValue(TargetPath),
    DuplicateTarget(TargetPath),
    DuplicateResolvedTarget(TargetPath),
    MissingBinding(TargetPath),
    MismatchedValueTypes,
    NonFiniteWeight,
    MissingBaseTarget(TargetPath),
    InvalidFlowDuration,
    InvalidFlowWeight,
    InvalidFlowArc(TargetPath),
    InvalidFlowTwist(TargetPath),
    InvalidFlowMomentum(TargetPath),
    FlowTargetMismatch(TargetPath),
    UnsupportedVersion(u32),
    InvalidDocument(String),
}

impl fmt::Display for AnimationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyTargetPath => write!(f, "animation target path must be non-empty"),
            Self::EmptyTrack(target) => write!(f, "animation track {} has no keys", target.as_str()),
            Self::UnorderedKeys(target) => write!(f, "animation keys for {} must have strictly increasing times", target.as_str()),
            Self::InvalidSegment(target) => write!(f, "motion segment for {} must have an end after its start", target.as_str()),
            Self::NonFiniteValue(target) => write!(f, "motion track {} contains an invalid or non-finite value", target.as_str()),
            Self::DuplicateTarget(target) => write!(f, "animation clip has more than one track for {}", target.as_str()),
            Self::DuplicateResolvedTarget(target) => write!(f, "multiple motion tracks resolve to the same property at {}", target.as_str()),
            Self::MissingBinding(target) => write!(f, "animation target {} has no entity binding", target.as_str()),
            Self::MismatchedValueTypes => write!(f, "motion values have incompatible types"),
            Self::NonFiniteWeight => write!(f, "animation layer weight must be finite"),
            Self::MissingBaseTarget(target) => write!(f, "additive animation target {} has no base value", target.as_str()),
            Self::InvalidFlowDuration => write!(f, "pose flow duration must be at least one tick"),
            Self::InvalidFlowWeight => write!(f, "pose flow momentum weight must be finite and between 0 and 1"),
            Self::InvalidFlowArc(target) => write!(f, "pose flow arc for {} must be finite", target.as_str()),
            Self::InvalidFlowTwist(target) => write!(f, "pose flow twist for {} needs a finite axis and angle", target.as_str()),
            Self::InvalidFlowMomentum(target) => write!(f, "pose flow momentum for {} must be finite", target.as_str()),
            Self::FlowTargetMismatch(target) => write!(f, "pose flow targets do not match at {}", target.as_str()),
            Self::UnsupportedVersion(version) => write!(f, "unsupported animation format version {version}"),
            Self::InvalidDocument(message) => write!(f, "invalid animation document: {message}"),
        }
    }
}

impl std::error::Error for AnimationError {}
