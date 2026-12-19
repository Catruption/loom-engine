//! Harness-side wiring for the opt-in generic library runtime.
//!
//! This module owns only adapter state: console input, frame-scoped equipped
//! model rendering, and read-only trace presentation. It contains no class,
//! item, or game-kind semantics; all of those stay in library data.

#[cfg(feature = "library-runtime")]
use crate::held_model::{append_model, ModelMeshes};
#[cfg(feature = "library-runtime")]
use crate::layout_input::{Action, LayoutInput};
#[cfg(feature = "library-runtime")]
use crate::library_runtime::{
    inventory_slot_index, LibraryRuntime, LibraryRuntimeOptions, LibraryTrace,
};
#[cfg(feature = "library-runtime")]
use crate::text_console::TextConsole;
#[cfg(feature = "library-runtime")]
use macroquad::prelude::{is_mouse_button_down, MouseButton};
#[cfg(feature = "library-runtime")]
use prim_core::{Entity, Tick};
#[cfg(feature = "library-runtime")]
use prim_legacy_humanoid::{LegacyAnimation, LegacyHumanoid};
#[cfg(feature = "library-runtime")]
use prim_math::{Pose, Quat, Vec3};
#[cfg(feature = "library-runtime")]
use prim_render::{RenderObject, WorldLighting};
#[cfg(feature = "library-runtime")]
use std::collections::BTreeSet;

#[cfg(feature = "library-runtime")]
pub(crate) struct LibraryHarness {
    runtime: Option<LibraryRuntime>,
    trace: Option<LibraryTrace>,
    console: TextConsole,
    last_mouse_left: bool,
    action_preview: Option<(String, u64)>,
    hand_slots_bootstrapped: bool,
    model_meshes: ModelMeshes,
    reported_missing_meshes: BTreeSet<u64>,
}

#[cfg(feature = "library-runtime")]
impl LibraryHarness {
    pub(crate) fn load(
        options: Option<&LibraryRuntimeOptions>,
        viewer: Entity,
    ) -> Result<Self, String> {
        let runtime = match options {
            Some(options) => {
                let mut runtime = LibraryRuntime::load(options).map_err(|error| {
                    format!(
                        "Could not load library document {}: {error}",
                        options.document.display()
                    )
                })?;
                runtime.attach(viewer, options).map_err(|error| {
                    format!("Could not load library class {}: {error}", options.class)
                })?;
                eprintln!(
                    "library runtime: {} class {} inventory {} text {} capabilities {}",
                    options.document.display(),
                    options.class,
                    options
                        .inventory
                        .as_ref()
                        .map(|id| id.as_str())
                        .unwrap_or("-"),
                    options
                        .text_channel
                        .as_ref()
                        .map(|id| id.as_str())
                        .unwrap_or("-"),
                    options.capabilities.len()
                );
                Some(runtime)
            }
            None => None,
        };
        Ok(Self {
            runtime,
            trace: None,
            console: TextConsole::new(),
            last_mouse_left: false,
            action_preview: None,
            hand_slots_bootstrapped: false,
            model_meshes: ModelMeshes::new(),
            reported_missing_meshes: BTreeSet::new(),
        })
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.runtime.is_some()
    }

    pub(crate) fn trace(&self) -> Option<&LibraryTrace> {
        self.trace.as_ref()
    }

    /// One frame of library input. Text mode suspends gameplay key observation
    /// while it is active; physical IDs come from the layout adapter, never
    /// from active-layout labels.
    pub(crate) fn update_input(&mut self, viewer: Entity, input: &mut LayoutInput, tick: Tick) {
        let Some(runtime) = self.runtime.as_mut() else {
            return;
        };
        let open_message = input.pressed(Action::TextEntry);
        let open_command = input.pressed(Action::TextCommand);
        self.console
            .update(open_message, open_command, runtime, viewer);
        input.set_suspended(self.console.active());
        if self.console.active() {
            if self.last_mouse_left {
                // Don't leave a stuck mouse-down in the runtime when text mode opens.
                let event = prim_input::KeyboardEvent {
                    physical: prim_input::PhysicalKeyId::new("mouse.M1").unwrap(),
                    label: prim_input::KeyLabel::Named("Mouse1".to_owned()),
                    state: prim_input::KeyState::Released,
                    repeat: false,
                };
                let _ = runtime.observe_keyboard(viewer, &[event], tick);
                self.last_mouse_left = false;
            }
            return;
        }

        if let Err(error) = runtime.observe_keyboard(viewer, input.events(), tick) {
            eprintln!("Library input failed: {error}");
            std::process::exit(1);
        }

        // Digits select inventory slots by loaded slot order (1 -> first,
        // 0 -> tenth). Re-press toggles equip/unequip. Queueing is event-driven
        // and commits on the next simulation tick.
        for event in input.events() {
            if event.state != prim_input::KeyState::Pressed || event.repeat {
                continue;
            }
            let Some(index) = inventory_slot_index(event.physical.as_str()) else {
                continue;
            };
            match runtime.toggle_inventory_slot(viewer, index) {
                Ok(Some(_slot)) => {}
                Ok(None) => {}
                Err(error) => eprintln!("Library inventory input failed: {error}"),
            }
        }

        let mouse_left = is_mouse_button_down(MouseButton::Left);
        if mouse_left != self.last_mouse_left {
            let event = prim_input::KeyboardEvent {
                physical: prim_input::PhysicalKeyId::new("mouse.M1").unwrap(),
                label: prim_input::KeyLabel::Named("Mouse1".to_owned()),
                state: if mouse_left {
                    prim_input::KeyState::Pressed
                } else {
                    prim_input::KeyState::Released
                },
                repeat: false,
            };
            if let Err(error) = runtime.observe_keyboard(viewer, &[event], tick) {
                eprintln!("Library mouse input failed: {error}");
                std::process::exit(1);
            }
            self.last_mouse_left = mouse_left;
        }
    }

    pub(crate) fn respawn(&mut self, viewer: Entity) {
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.respawn(viewer);
        }
    }

    /// Advance exactly one owner tick. The one-time bootstrap equips stored
    /// hand slots; later digit input remains authoritative.
    pub(crate) fn step_owner(&mut self, viewer: Entity, tick: Tick) {
        let Some(runtime) = self.runtime.as_mut() else {
            return;
        };
        if !self.hand_slots_bootstrapped {
            if let Ok(slot_ids) = runtime.inventory_slot_ids(viewer) {
                for slot in slot_ids {
                    let stowed = runtime
                        .inventory_slot_state(viewer, &slot)
                        .map(|state| state.as_str() == "Stowed")
                        .unwrap_or(false);
                    if stowed {
                        let _ = runtime.queue_inventory_equip(viewer, &slot);
                    }
                }
                self.hand_slots_bootstrapped = true;
            }
        }
        match runtime.step_owner(viewer, tick) {
            Ok(step) => {
                if let Some(owner) = runtime.owners.get(viewer) {
                    self.trace = Some(LibraryTrace::from_step(owner, &step, tick));
                }
            }
            Err(error) => {
                eprintln!("Library runtime step failed: {error}");
                std::process::exit(1);
            }
        }
    }

    /// Harness-only visual while a library action is active. This previews the
    /// walk clip as a stand-in; it never writes library or gameplay state.
    pub(crate) fn preview_action(&mut self, rig: &mut LegacyHumanoid, tick: u64) {
        let action = self.trace.as_ref().and_then(|trace| {
            let action = trace.action.as_ref()?;
            let state = trace.state.as_str();
            if state == "Idle" || state == "Faulted" {
                return None;
            }
            Some(action.as_str().to_owned())
        });
        let Some(action) = action else {
            self.action_preview = None;
            return;
        };
        let start = match &self.action_preview {
            Some((previous, start)) if previous == &action => *start,
            _ => {
                self.action_preview = Some((action, tick));
                tick
            }
        };
        let local = tick.saturating_sub(start);
        rig.preview_animation(
            LegacyAnimation::Walk,
            ((local % 40) * (1_000_000 / 60)) as u64,
        );
    }

    /// Append equipped authored models at the legacy right-grip anchor. Model
    /// IDs and missing mesh IDs come from library data; only the anchor offset
    /// is a harness-side adapter policy.
    pub(crate) fn append_equipped_models(
        &mut self,
        viewer: Entity,
        arm_pose: Option<Pose>,
        objects: &mut Vec<RenderObject>,
        lighting: WorldLighting,
    ) {
        let equipped = {
            let Some(runtime) = self.runtime.as_ref() else {
                return;
            };
            runtime.equipped_models(viewer)
        };
        let Some(arm_pose) = arm_pose else {
            return;
        };
        // R6 carries RightGripAttachment one stud below the arm center with an
        // identity frame, and an authored tool Grip is identity too.
        let grip = arm_pose.compose(Pose::from_quat(Vec3::new(0.0, -1.0, 0.0), Quat::IDENTITY));
        for equipped in &equipped {
            let mut missing = BTreeSet::new();
            append_model(
                objects,
                &equipped.model,
                grip,
                lighting,
                &self.model_meshes,
                &mut missing,
            );
            for asset in missing.difference(&self.reported_missing_meshes) {
                eprintln!(
                    "held item {} in {} uses model {}, which needs authored mesh asset {asset} (bytes unavailable; drawing a bounding box)",
                    equipped.item, equipped.slot, equipped.model.id
                );
            }
            self.reported_missing_meshes.extend(missing);
        }
    }

    pub(crate) fn draw_console(&self) {
        if self.is_enabled() {
            self.console.draw(self.trace.as_ref());
        }
    }

    pub(crate) fn debug_summary(&self) -> String {
        self.trace
            .as_ref()
            .map(|trace| trace.summary())
            .unwrap_or_else(|| "library: no document supplied".to_owned())
    }

    pub(crate) fn hud_suffix(&self) -> String {
        self.trace
            .as_ref()
            .map(|trace| format!(" | {}", trace.summary()))
            .unwrap_or_default()
    }
}
