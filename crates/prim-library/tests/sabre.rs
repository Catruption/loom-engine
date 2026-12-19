use prim_core::{EntityAllocator, Tick};
use prim_library::*;
use std::collections::{BTreeMap, BTreeSet};

const SABRE_JSON: &str = include_str!("../data/class/sabre.json");

fn sabre_registry() -> FrameworkRegistry {
    FrameworkRegistry::from_json(SABRE_JSON).expect("authored Sabre library must load")
}

fn sabre_runtime() -> ActionRuntime {
    let registry = sabre_registry();
    let loaded = RegistryHandle::new()
        .select_class("class/sabre")
        .load(&registry)
        .expect("class/sabre must resolve");
    ActionRuntime::with_tick_rate(loaded, 60).expect("Sabre action machine must instantiate")
}

fn empty_context() -> (BTreeMap<LibraryId, StateId>, BTreeSet<Capability>) {
    (BTreeMap::new(), BTreeSet::new())
}

#[test]
fn sabre_class_loads_from_authored_source_data() {
    let registry = sabre_registry();
    let loaded = RegistryHandle::new()
        .select_class("class/sabre")
        .load(&registry)
        .unwrap();

    assert_eq!(loaded.config.text("source/class_id").unwrap(), Some("sabre"));
    assert_eq!(loaded.config.text("source/assets").unwrap(), Some("assets"));
    assert_eq!(loaded.config.f64("queue_window").unwrap(), Some(1.0));
    assert_eq!(loaded.config.f64("modes.PvP.queue_window").unwrap(), Some(0.3));
    assert_eq!(loaded.config.f64("modes.PvE.queue_window").unwrap(), Some(0.5));
    assert_eq!(loaded.config.f64("vector.update_rate").unwrap(), Some(0.04));
    assert_eq!(
        loaded.config.provenance("queue_window"),
        Some(&LibraryId::new("config/sabre/source"))
    );
    assert_eq!(
        loaded.config.text("actions.toggle_form").unwrap(),
        Some("qwerty.leftcontrol")
    );
    assert_eq!(
        loaded.config.f64("modes.PvE.vectorInput.reset_timeout").unwrap(),
        Some(0.6)
    );
    assert_eq!(
        loaded.config.text("actions.unequip").unwrap(),
        Some("qwerty.u")
    );

    assert_eq!(loaded.actions.len(), 15);
    let taunt = loaded.actions.get(&LibraryId::new("action/Taunt")).unwrap();
    assert!(taunt.tags.contains("taunt"));
    let dreaming = loaded.actions.get(&LibraryId::new("action/Dreaming")).unwrap();
    assert_eq!(dreaming.cooldown_ticks, Some(60));
    assert_eq!(dreaming.timeline.startup_ticks, 29);
    assert_eq!(dreaming.timeline.duration_ticks, 44);
    assert_eq!(
        dreaming.attack.as_ref().map(|id| id.as_str()),
        Some("attack/sabreDawn")
    );
    assert_eq!(
        dreaming.animation.as_ref().map(|id| id.as_str()),
        Some("animation/sabre/SabreDawn")
    );
    assert_eq!(
        dreaming.shortcuts.get(&KeyId::new("mouse.M1")),
        Some(&LibraryId::new("action/BlueHour"))
    );

    let upper = loaded.actions.get(&LibraryId::new("action/UpperSlash")).unwrap();
    assert!(upper
        .bindings
        .iter()
        .any(|layer| layer.scope.mode == "PvP"
            && layer.scope.form == "art"
            && layer.singles.get(&KeyId::new("qwerty.x"))
                == Some(&LibraryId::new("action/UpperSlash"))));

    let salvo = loaded.actions.get(&LibraryId::new("action/SalvoMisery")).unwrap();
    assert!(salvo.manual_cooldown);
    assert_eq!(salvo.cooldown_ticks, Some(600));
}

#[test]
fn sabre_captures_source_runtime_constants_as_data() {
    let registry = sabre_registry();
    let loaded = RegistryHandle::new()
        .select_class("class/sabre")
        .load(&registry)
        .unwrap();

    assert_eq!(loaded.config.text("source/rate_expression").unwrap(), Some("1/60"));
    assert_eq!(loaded.config.f64("source/runtime.hitbox_scale_mult").unwrap(), Some(1.0));
    assert_eq!(loaded.config.f64("source/runtime.knockback_mult").unwrap(), Some(0.6));
    assert_eq!(loaded.config.f64("source/runtime.damage_mult").unwrap(), Some(1.0));
    assert_eq!(loaded.config.f64("source/runtime.default_walk_speed").unwrap(), Some(16.0));
    assert_eq!(loaded.config.text("source/runtime.combat_mode").unwrap(), Some("PvP"));
    assert_eq!(loaded.config.bool("source/runtime.force_sabre_ownership").unwrap(), Some(false));
    assert_eq!(
        loaded.config.text("source/runtime.no_cooldown_expression").unwrap(),
        Some("RunService:IsStudio()")
    );
    assert_eq!(loaded.config.bool("source/runtime.force_ugc").unwrap(), Some(false));
    assert_eq!(loaded.config.f64("source/runtime.palette_swap_cooldown").unwrap(), Some(0.15));
    assert_eq!(loaded.config.f64("source/runtime.animation_speed.pvp").unwrap(), Some(1.0));
    assert_eq!(loaded.config.f64("source/runtime.animation_speed.pve").unwrap(), Some(1.5));

    assert_eq!(loaded.config.bool("source/runtime.attack_direction.flatten_y").unwrap(), Some(true));
    assert_eq!(
        loaded.config.f64("source/runtime.attack_direction.min_flat_magnitude").unwrap(),
        Some(0.1)
    );
    assert_eq!(loaded.config.f64("source/runtime.attack_direction.fallback_x").unwrap(), Some(0.0));
    assert_eq!(loaded.config.f64("source/runtime.attack_direction.fallback_y").unwrap(), Some(0.0));
    assert_eq!(loaded.config.f64("source/runtime.attack_direction.fallback_z").unwrap(), Some(1.0));

    assert_eq!(loaded.config.text("source/runtime.raycast.filter_type").unwrap(), Some("Exclude"));
    assert_eq!(loaded.config.bool("source/runtime.raycast.respect_can_collide").unwrap(), Some(true));

    assert_eq!(loaded.config.i64("source/runtime.audio.slash.0").unwrap(), Some(17_772_894_570));
    assert_eq!(loaded.config.i64("source/runtime.audio.slash.1").unwrap(), Some(4_766_120_930));
    assert_eq!(loaded.config.i64("source/runtime.audio.slash.2").unwrap(), Some(4_766_121_030));
    assert_eq!(loaded.config.i64("source/runtime.audio.slash.3").unwrap(), Some(4_766_121_138));

    assert_eq!(
        loaded.config.provenance("source/runtime.hitbox_scale_mult"),
        Some(&LibraryId::new("config/sabre/source"))
    );
}

#[test]
fn sabre_runs_one_committed_timeline_from_startup_to_idle() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();

    let request = runtime
        .request_action("action/Dreaming", Tick(0))
        .unwrap();
    assert_eq!(request.outcome, ActionOutcome::Launched);
    assert_eq!(runtime.state_id().as_str(), IDLE_STATE);
    assert_eq!(runtime.current_action(), None);

    let first = runtime.step(Tick(1), &states, &capabilities).unwrap();
    assert_eq!(first.state.transition.as_ref().unwrap().to.as_str(), STARTUP_STATE);
    assert_eq!(first.launched.as_ref().map(|id| id.as_str()), Some("action/Dreaming"));
    assert_eq!(
        runtime.cooldown_ready_at(&LibraryId::new("action/Dreaming")),
        Some(Tick(61))
    );

    let mut groundcracks = None;
    let mut startup_finished = None;
    let mut active = None;
    let mut hitbox_effects = Vec::new();
    let mut hitbox_config = None;
    let mut cancel_event = None;
    let mut timeline_finished = None;
    let mut recovery = None;
    let mut idle = None;

    for tick in 2..=47 {
        let step = runtime.step(Tick(tick), &states, &capabilities).unwrap();
        if tick == 5 {
            groundcracks = Some(step.effects.clone());
        }
        if tick == 30 {
            startup_finished = Some(step.state.transition.clone());
        }
        if tick == 31 {
            active = Some(step.state.transition.clone());
        }
        if (30..=45).contains(&tick) {
            if step
                .effects
                .contains(&LibraryId::new("effect/sabre/sabredawn/hitbox"))
            {
                hitbox_effects = step.effects.clone();
                hitbox_config = step.configs.last().cloned();
            }
            if step.events.contains(&EventId::new("action/cancel/BlueHour")) {
                cancel_event = Some(step.events.clone());
            }
        }
        if tick == 46 {
            timeline_finished = Some(step.state.transition.clone());
            recovery = Some((step.state.transition.clone(), runtime.state_id().clone()));
        }
        if tick == 47 {
            idle = Some(step.state.transition.clone());
        }
    }

    assert_eq!(
        groundcracks.as_deref(),
        Some([LibraryId::new("effect/sabre/sabredawn/groundcracks")].as_slice())
    );
    assert_eq!(startup_finished.and_then(|record| record), None);
    assert_eq!(
        active.as_ref().and_then(|record| record.as_ref()).map(|record| record.to.as_str()),
        Some(ACTIVE_STATE)
    );
    assert!(hitbox_effects.contains(&LibraryId::new("effect/sabre/sabredawn/hitbox")));
    let hitbox_config = hitbox_config.expect("source hitbox keyframe must be emitted");
    assert_eq!(hitbox_config.get(&ConfigPath::new("hitbox/radius")), Some(&ConfigValue::F64(15.0)));
    assert_eq!(hitbox_config.get(&ConfigPath::new("hitbox/damage")), Some(&ConfigValue::I64(15)));
    assert_eq!(hitbox_config.get(&ConfigPath::new("dash/speed")), Some(&ConfigValue::F64(60.0)));
    assert!(cancel_event
        .as_ref()
        .unwrap()
        .contains(&EventId::new("action/cancel/BlueHour")));
    assert_eq!(
        timeline_finished
            .as_ref()
            .and_then(|record| record.as_ref())
            .map(|record| record.to.as_str()),
        Some("Recovery")
    );
    assert_eq!(
        recovery.as_ref().map(|(_, state)| state.as_str()),
        Some("Recovery")
    );
    let idle = idle.as_ref().and_then(|record| record.as_ref()).unwrap();
    assert_eq!(idle.from.as_str(), "Recovery");
    assert_eq!(idle.to.as_str(), IDLE_STATE);
    assert_eq!(runtime.state_id().as_str(), IDLE_STATE);
    assert_eq!(runtime.current_action(), None);
}

#[test]
fn sabre_interrupts_into_queued_action_without_losing_the_machine() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();

    assert_eq!(
        runtime.request_action("action/Dreaming", Tick(0)).unwrap().outcome,
        ActionOutcome::Launched
    );
    runtime.step(Tick(1), &states, &capabilities).unwrap();
    assert_eq!(runtime.state_id().as_str(), STARTUP_STATE);

    let queued = runtime.request_action("action/UpperSlash", Tick(2)).unwrap();
    assert_eq!(queued.outcome, ActionOutcome::Queued);
    assert_eq!(runtime.queued_action().map(|id| id.as_str()), Some("action/UpperSlash"));

    runtime.interrupt().unwrap();
    let interrupted = runtime.step(Tick(3), &states, &capabilities).unwrap();
    assert_eq!(
        interrupted.state.transition.as_ref().unwrap().to.as_str(),
        IDLE_STATE
    );
    assert_eq!(
        interrupted.queued_consumed.as_ref().map(|id| id.as_str()),
        Some("action/UpperSlash")
    );

    let relaunched = runtime.step(Tick(4), &states, &capabilities).unwrap();
    assert_eq!(
        relaunched.launched.as_ref().map(|id| id.as_str()),
        Some("action/UpperSlash")
    );
    assert_eq!(runtime.state_id().as_str(), STARTUP_STATE);
}

#[test]
fn sabre_fault_recovers_to_idle_instead_of_softlocking() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();

    runtime.request_action("action/Dreaming", Tick(0)).unwrap();
    runtime.step(Tick(1), &states, &capabilities).unwrap();
    runtime.step(Tick(30), &states, &capabilities).unwrap();
    runtime.step(Tick(31), &states, &capabilities).unwrap();
    assert_eq!(runtime.state_id().as_str(), ACTIVE_STATE);

    runtime.fault("forced failure").unwrap();
    let faulted = runtime.step(Tick(32), &states, &capabilities).unwrap();
    assert_eq!(faulted.state.transition.as_ref().unwrap().to.as_str(), FAULTED_STATE);
    assert_eq!(runtime.current_action(), None);

    let recovered = runtime.step(Tick(33), &states, &capabilities).unwrap();
    assert_eq!(recovered.state.transition.as_ref().unwrap().to.as_str(), IDLE_STATE);
    assert_eq!(runtime.state_id().as_str(), IDLE_STATE);
}

#[test]
fn sabre_bindings_are_ordered_vectors_with_physical_identities() {
    let mut forms = sabre_runtime();
    assert_eq!(forms.form(), "art");
    forms.toggle_form();
    assert_eq!(forms.form(), "aberrant");
    forms.toggle_form();
    assert_eq!(forms.form(), "art");

    let mut pvp_art = sabre_runtime();
    let request = pvp_art.press("qwerty.x", Tick(0)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/UpperSlash");
    assert_eq!(request.outcome, ActionOutcome::Launched);

    let mut pvp_aberrant = sabre_runtime();
    pvp_aberrant.set_form("aberrant");
    let request = pvp_aberrant.press("qwerty.x", Tick(0)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/Bringer");
    assert_eq!(request.outcome, ActionOutcome::Launched);

    let mut pve_art = sabre_runtime();
    pve_art.set_mode("PvE");
    assert!(pve_art.press("mouse.M1", Tick(0)).unwrap().is_none());
    assert!(pve_art.press("qwerty.s", Tick(1)).unwrap().is_none());
    let request = pve_art.press("qwerty.a", Tick(2)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/Dreaming");
    assert_eq!(request.outcome, ActionOutcome::Launched);

    let mut reverse = sabre_runtime();
    reverse.set_mode("PvE");
    reverse.press("mouse.M1", Tick(0)).unwrap();
    reverse.press("qwerty.w", Tick(1)).unwrap();
    let request = reverse.press("qwerty.s", Tick(2)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/SalvoMisery");

    let mut upper = sabre_runtime();
    upper.set_mode("PvE");
    upper.press("mouse.M1", Tick(0)).unwrap();
    upper.press("qwerty.s", Tick(1)).unwrap();
    let request = upper.press("qwerty.w", Tick(2)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/UpperSlash");
}

#[test]
fn sabre_vector_sequence_expires_after_source_reset_timeout() {
    let mut runtime = sabre_runtime();
    runtime.set_mode("PvE");
    runtime.press("mouse.M1", Tick(0)).unwrap();
    runtime.press("qwerty.s", Tick(1)).unwrap();
    runtime.release("qwerty.s");

    // resetTimeout = 0.6s at 60Hz, so the first direction expires after tick 37.
    assert!(runtime.press("qwerty.a", Tick(38)).unwrap().is_none());
    let request = runtime.press("qwerty.s", Tick(39)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/Teatime");
}

#[test]
fn sabre_taunt_variants_follow_form_and_alternate() {
    let (states, capabilities) = empty_context();

    let mut art = sabre_runtime();
    art.request_action("action/Taunt", Tick(0)).unwrap();
    let art_step = art.step(Tick(1), &states, &capabilities).unwrap();
    assert_eq!(
        art_step.variant.as_ref().map(|id| id.as_str()),
        Some("action/Taunt/art")
    );
    assert_eq!(
        art.current_variant_def()
            .unwrap()
            .animation
            .as_ref()
            .unwrap()
            .as_str(),
        "animation/sabre/ItemTaunt"
    );

    let mut aberrant = sabre_runtime();
    aberrant.set_form("aberrant");
    let mut tick = 0u64;
    let expected = [
        (
            "action/Taunt/aberrant/1",
            "animation/sabre/AberrantTaunt",
        ),
        (
            "action/Taunt/aberrant/2",
            "animation/sabre/AberrantTaunt2",
        ),
        (
            "action/Taunt/aberrant/1",
            "animation/sabre/AberrantTaunt",
        ),
    ];
    for (variant_id, animation_id) in expected {
        aberrant.request_action("action/Taunt", Tick(tick)).unwrap();
        let launched = loop {
            tick += 1;
            let step = aberrant.step(Tick(tick), &states, &capabilities).unwrap();
            if step.launched.is_some() {
                break step;
            }
            assert!(tick < 500, "taunt failed to launch");
        };
        assert_eq!(launched.variant.as_ref().unwrap().as_str(), variant_id);
        assert_eq!(
            aberrant
                .current_variant_def()
                .unwrap()
                .animation
                .as_ref()
                .unwrap()
                .as_str(),
            animation_id
        );
        loop {
            tick += 1;
            aberrant.step(Tick(tick), &states, &capabilities).unwrap();
            if aberrant.state_id().as_str() == IDLE_STATE {
                break;
            }
            assert!(tick < 500, "taunt failed to return to idle");
        }
    }
}

#[test]
fn sabre_releasing_chord_modifier_clears_vector_sequence() {
    use prim_input::{KeyLabel, KeyState, KeyboardEvent, PhysicalKeyId};

    let mut runtime = sabre_runtime();
    runtime.set_mode("PvE");
    runtime.press("mouse.M1", Tick(0)).unwrap();
    runtime.press("qwerty.s", Tick(1)).unwrap();

    let released = KeyboardEvent {
        physical: PhysicalKeyId::new("mouse.M1").unwrap(),
        label: KeyLabel::Named("M1".into()),
        state: KeyState::Released,
        repeat: false,
    };
    assert!(runtime.observe_keyboard(&released, Tick(2)).unwrap().is_none());
    assert!(runtime.press("qwerty.a", Tick(3)).unwrap().is_none());
}

#[test]
fn sabre_current_action_shortcut_force_interrupts_into_fallback() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();
    runtime.request_action("action/Dreaming", Tick(0)).unwrap();
    runtime.step(Tick(1), &states, &capabilities).unwrap();
    assert_eq!(runtime.state_id().as_str(), STARTUP_STATE);

    runtime.request_action("action/UpperSlash", Tick(2)).unwrap();
    assert_eq!(
        runtime.queued_action().map(|id| id.as_str()),
        Some("action/UpperSlash")
    );

    let request = runtime.press("mouse.M1", Tick(2)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/BlueHour");
    assert_eq!(request.outcome, ActionOutcome::Launched);
    assert_eq!(runtime.queued_action(), None);

    let interrupted = runtime.step(Tick(3), &states, &capabilities).unwrap();
    assert_eq!(
        interrupted.state.transition.as_ref().unwrap().to.as_str(),
        IDLE_STATE
    );
    assert_eq!(runtime.current_action(), None);

    let relaunched = runtime.step(Tick(4), &states, &capabilities).unwrap();
    assert_eq!(
        relaunched.launched.as_ref().map(|id| id.as_str()),
        Some("action/BlueHour")
    );
    assert_eq!(runtime.state_id().as_str(), STARTUP_STATE);
}

#[test]
fn sabre_cooling_action_shortcut_uses_fallback_without_interrupt() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();
    runtime.request_action("action/Dreaming", Tick(0)).unwrap();
    for tick in 1..=50 {
        runtime.step(Tick(tick), &states, &capabilities).unwrap();
    }
    assert_eq!(runtime.state_id().as_str(), IDLE_STATE);
    assert!(runtime.cooldown_ready_at(&LibraryId::new("action/Dreaming")).unwrap() > Tick(50));

    let request = runtime.press("mouse.M1", Tick(50)).unwrap().unwrap();
    assert_eq!(request.action.as_str(), "action/BlueHour");
    assert_eq!(request.outcome, ActionOutcome::Launched);
    assert_eq!(runtime.current_action(), None);
}

#[test]
fn sabre_action_effects_observe_state_and_clean_up_on_scope_exit() {
    let mut runtime = sabre_runtime();
    let owner = EntityAllocator::new().spawn();
    let mut bridge = ActionEffectBridge::from_class(owner, 0, runtime.loaded());
    let states = BTreeMap::new();
    let capabilities = BTreeSet::from([Capability::new("cap/effect")]);

    runtime.request_action("action/Dreaming", Tick(0)).unwrap();

    let mut groundcracks = None;
    let mut hit_frame = None;
    let mut recovery = None;
    for tick in 1..=47 {
        let step = runtime.step(Tick(tick), &states, &capabilities).unwrap();
        let effects = bridge
            .apply(&runtime, &step, Tick(tick), &states, &capabilities)
            .unwrap();
        assert!(effects.failed.is_empty());
        if tick == 5 {
            let definition = bridge
                .effects()
                .get(effects.spawned[0])
                .unwrap()
                .definition
                .clone();
            groundcracks = Some((definition, effects.spawned.clone(), bridge.effects().len()));
        }
        if tick == 30 {
            hit_frame = Some((effects.clone(), bridge.effects().len()));
        }
        if tick == 46 {
            recovery = Some(effects);
        }
    }

    let (definition, spawned, live) = groundcracks.unwrap();
    assert_eq!(spawned.len(), 1);
    assert_eq!(live, 1);
    assert_eq!(definition, LibraryId::new("effect/sabre/sabredawn/groundcracks"));

    let (hit, hit_live) = hit_frame.unwrap();
    assert_eq!(hit.spawned.len(), 4);
    assert_eq!(hit.cleaned.len(), 1);
    assert_eq!(
        hit.cleaned[0].definition,
        LibraryId::new("effect/sabre/sabredawn/groundcracks")
    );
    assert_eq!(hit.cleaned[0].reason, EffectCleanupReason::TtlExpired);
    assert_eq!(hit_live, 4);
    for instance in bridge.effects().iter() {
        assert_eq!(instance.owner, owner);
        assert_eq!(instance.owner_epoch, 0);
        assert_eq!(
            instance.source_machine,
            LibraryId::new("state_machine/sabre/action")
        );
        assert_eq!(instance.source_state.as_str(), STARTUP_STATE);
        assert_eq!(instance.source_transition, Some(1));
    }

    let recovered = recovery.unwrap();
    assert!(recovered.spawned.is_empty());
    assert_eq!(recovered.cleaned.len(), 4);
    assert!(recovered
        .cleaned
        .iter()
        .all(|event| matches!(event.reason, EffectCleanupReason::StateGuardFailed { .. })));
    assert!(bridge.effects().is_empty());
    assert_eq!(runtime.state_id().as_str(), IDLE_STATE);
    assert_eq!(runtime.current_action(), None);
}

#[test]
fn sabre_effects_cleanup_on_respawn_epoch_and_owner_destruction() {
    let mut runtime = sabre_runtime();
    let owner = EntityAllocator::new().spawn();
    let mut bridge = ActionEffectBridge::from_class(owner, 0, runtime.loaded());
    let states = BTreeMap::new();
    let capabilities = BTreeSet::from([Capability::new("cap/effect")]);

    runtime.request_action("action/Dreaming", Tick(0)).unwrap();
    for tick in 1..=5 {
        let step = runtime.step(Tick(tick), &states, &capabilities).unwrap();
        bridge
            .apply(&runtime, &step, Tick(tick), &states, &capabilities)
            .unwrap();
    }
    assert_eq!(bridge.effects().len(), 1);

    bridge.set_owner_epoch(1);
    let step = runtime.step(Tick(6), &states, &capabilities).unwrap();
    let epoch_step = bridge
        .apply(&runtime, &step, Tick(6), &states, &capabilities)
        .unwrap();
    assert_eq!(epoch_step.cleaned.len(), 1);
    assert_eq!(
        epoch_step.cleaned[0].reason,
        EffectCleanupReason::OwnerEpochChanged
    );
    assert!(bridge.effects().is_empty());

    let step = runtime.step(Tick(30), &states, &capabilities).unwrap();
    bridge
        .apply(&runtime, &step, Tick(30), &states, &capabilities)
        .unwrap();
    assert_eq!(bridge.effects().len(), 4);
    let cleaned = bridge.cleanup_owner(Tick(31));
    assert_eq!(cleaned.len(), 4);
    assert!(cleaned
        .iter()
        .all(|event| event.reason == EffectCleanupReason::OwnerDestroyed));
    assert!(bridge.effects().is_empty());
}

#[test]
fn sabre_tool_instance_references_class_and_hand_slot() {
    let registry = sabre_registry();
    let prefab = registry
        .load_prefab(&LibraryId::new("instance/sabre/tool"), &RegistryHandle::new())
        .unwrap();

    assert_eq!(prefab.class.as_str(), "class/sabre");
    assert_eq!(prefab.loaded.class_id.as_str(), "class/sabre");
    assert!(prefab.validate_attachment(
        &LibraryId::new("slot/hand/right"),
        &LibraryId::new("model/sabre/tool")
    ));
    assert_eq!(
        prefab.loaded.config.text("source/instance").unwrap(),
        Some("instance/sabre/tool")
    );
    assert_eq!(
        prefab.loaded.config.provenance("source/instance"),
        Some(&LibraryId::new("instance/sabre/tool"))
    );

    let runtime = prefab.action_runtime().unwrap();
    assert_eq!(runtime.state_id().as_str(), IDLE_STATE);
}

#[test]
fn manual_cooldown_is_not_installed_automatically() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();

    assert_eq!(
        runtime.request_action("action/SalvoMisery", Tick(0)).unwrap().outcome,
        ActionOutcome::Launched
    );
    runtime.step(Tick(1), &states, &capabilities).unwrap();

    assert_eq!(
        runtime.cooldown_ready_at(&LibraryId::new("action/SalvoMisery")),
        None
    );

    runtime
        .arm_cooldown("action/SalvoMisery", Tick(5))
        .unwrap();
    assert_eq!(
        runtime.cooldown_ready_at(&LibraryId::new("action/SalvoMisery")),
        Some(Tick(605))
    );
}

#[test]
fn manual_cooldown_arms_from_the_authored_result_event() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();
    let landed = EventId::new("attack/salvoMisery_SABRE_ARTS/marked_followup_consumed");
    let unrelated = EventId::new("event/attack/sabreDawn/hitbox_hit");
    let salvo = runtime
        .loaded()
        .actions
        .get(&LibraryId::new("action/SalvoMisery"))
        .unwrap();
    assert_eq!(salvo.cooldown_arm_event.as_ref(), Some(&landed));
    assert!(salvo.timeline.keyframes.iter().any(|keyframe| {
        keyframe.offset_ticks == 61
            && keyframe.events.contains(&EventId::new(
                "attack/salvoMisery_SABRE_ARTS/check_followup",
            ))
    }));

    runtime
        .request_action("action/SalvoMisery", Tick(0))
        .unwrap();
    runtime.step(Tick(1), &states, &capabilities).unwrap();

    assert!(runtime.observe_cooldown_event(&unrelated, Tick(2)).is_empty());
    assert_eq!(
        runtime.observe_cooldown_event(&landed, Tick(5)),
        vec![LibraryId::new("action/SalvoMisery")]
    );
    assert_eq!(
        runtime.cooldown_ready_at(&LibraryId::new("action/SalvoMisery")),
        Some(Tick(605))
    );
    assert_eq!(
        runtime.cooldown_ready_at(&LibraryId::new("attack/salvoMisery_SABRE_ARTS")),
        Some(Tick(605))
    );
}

#[test]
fn sabre_cooldown_is_keyed_by_attack() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();

    runtime
        .request_action("action/UpperSlash", Tick(0))
        .unwrap();
    runtime.step(Tick(1), &states, &capabilities).unwrap();

    assert_eq!(
        runtime.cooldown_key(&LibraryId::new("action/UpperSlash")),
        LibraryId::new("attack/forwardSlash")
    );
    assert_eq!(
        runtime.cooldown_ready_at(&LibraryId::new("attack/forwardSlash")),
        Some(Tick(121))
    );
    assert_eq!(
        runtime.cooldown_ready_at(&LibraryId::new("action/UpperSlash")),
        Some(Tick(121))
    );

    for tick in 2..=60 {
        runtime.step(Tick(tick), &states, &capabilities).unwrap();
    }
    assert_eq!(runtime.state_id().as_str(), IDLE_STATE);
    assert_eq!(
        runtime
            .request_action("action/UpperSlash", Tick(61))
            .unwrap()
            .outcome,
        ActionOutcome::RejectedCooldown
    );
}

#[test]
fn sabre_cancel_inc_window_only_accepts_bluehour() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();
    runtime.request_action("action/Dreaming", Tick(0)).unwrap();

    let mut tick = 0u64;
    while runtime.cancel_policy() == &CancelPolicy::None {
        tick += 1;
        assert!(tick < 100, "Dreaming cancel window never opened");
        runtime.step(Tick(tick), &states, &capabilities).unwrap();
    }
    let only_bluehour = CancelPolicy::Only(LibraryId::new("action/BlueHour"));
    assert_eq!(runtime.cancel_policy(), &only_bluehour);
    assert_eq!(runtime.actionable_policy(), &only_bluehour);

    let rejected = runtime
        .request_action("action/UpperSlash", Tick(tick))
        .unwrap();
    assert_eq!(rejected.outcome, ActionOutcome::Queued);

    let accepted = runtime
        .request_action("action/BlueHour", Tick(tick))
        .unwrap();
    assert_eq!(accepted.outcome, ActionOutcome::Launched);
    assert_eq!(runtime.queued_action(), None);
}

#[test]
fn sabre_pve_actionable_window_accepts_one_followup() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();
    runtime.set_mode("PvE");
    runtime.set_form("aberrant");
    runtime.request_action("action/LastDawn", Tick(0)).unwrap();

    let mut tick = 0u64;
    while runtime.actionable_policy() == &CancelPolicy::None {
        tick += 1;
        assert!(tick < 140, "LastDawn actionable window never opened");
        runtime.step(Tick(tick), &states, &capabilities).unwrap();
    }
    assert_eq!(runtime.cancel_policy(), &CancelPolicy::None);
    assert_eq!(runtime.actionable_policy(), &CancelPolicy::Any);

    let first = runtime
        .request_action("action/UpperSlash", Tick(tick))
        .unwrap();
    assert_eq!(first.outcome, ActionOutcome::AcceptedFollowup);
    let second = runtime
        .request_action("action/BlueHour", Tick(tick))
        .unwrap();
    assert_eq!(second.outcome, ActionOutcome::RejectedBusy);

    let mut consumed = None;
    for next in (tick + 1)..=140 {
        let step = runtime.step(Tick(next), &states, &capabilities).unwrap();
        if let Some(action) = step.followup_consumed {
            consumed = Some((action, next));
            break;
        }
    }
    assert_eq!(
        consumed.as_ref().map(|(action, _)| action.as_str()),
        Some("action/UpperSlash")
    );
}

#[test]
fn sabre_cancel_exc_window_only_excludes_salvomisery() {
    let mut runtime = sabre_runtime();
    let (states, capabilities) = empty_context();
    runtime.request_action("action/SalvoMisery", Tick(0)).unwrap();

    let mut tick = 0u64;
    while runtime.cancel_policy() == &CancelPolicy::None {
        tick += 1;
        assert!(tick < 100, "SalvoMisery cancel window never opened");
        runtime.step(Tick(tick), &states, &capabilities).unwrap();
    }
    let expected = CancelPolicy::Exclude(vec![LibraryId::new("action/SalvoMisery")]);
    assert_eq!(runtime.cancel_policy(), &expected);
    assert_eq!(runtime.actionable_policy(), &expected);

    let excluded = runtime
        .request_action("action/SalvoMisery", Tick(tick))
        .unwrap();
    assert_eq!(excluded.outcome, ActionOutcome::Queued);

    let included = runtime
        .request_action("action/UpperSlash", Tick(tick))
        .unwrap();
    assert_eq!(included.outcome, ActionOutcome::Launched);
}

#[test]
fn sabre_inventory_owns_the_tool_and_recovers_to_a_safe_slot() {
    let registry = sabre_registry();
    let inventory_id = LibraryId::new("inventory/sabre/hands");
    let slot = LibraryId::new("slot/hand/right");
    let tool = LibraryId::new("instance/sabre/tool");

    let denied = registry
        .load_inventory(
            &inventory_id,
            &RegistryHandle::restricted().grant_capability("cap/inventory"),
        )
        .unwrap_err();
    assert_eq!(
        denied,
        LibraryError::CapabilityDenied {
            entry: inventory_id.clone(),
            capability: Capability::new("cap/slot/hand"),
        }
    );

    let handle = RegistryHandle::restricted()
        .grant_capability("cap/inventory")
        .grant_capability("cap/slot/hand");
    let loaded = registry.load_inventory(&inventory_id, &handle).unwrap();
    assert_eq!(loaded.state_machine_id.as_str(), "state_machine/sabre/inventory");
    assert!(loaded.requirements.contains(&Capability::new("cap/inventory")));
    assert!(loaded.requirements.contains(&Capability::new("cap/slot/hand")));

    let mut inventory = loaded.instantiate().unwrap();
    let (states, capabilities) = empty_context();
    assert_eq!(inventory.item(&slot), Some(&tool));
    assert_eq!(inventory.state_id(&slot).unwrap().as_str(), "Stowed");

    inventory.equip(&slot).unwrap();
    let equipped = inventory.step(Tick(1), &states, &capabilities);
    assert_eq!(equipped.slots[0].transition.as_ref().unwrap().to.as_str(), "Equipped");
    assert!(!equipped.slots[0].item_changed);

    inventory.unequip(&slot).unwrap();
    let stowed = inventory.step(Tick(2), &states, &capabilities);
    assert_eq!(stowed.slots[0].transition.as_ref().unwrap().to.as_str(), "Stowed");
    assert_eq!(inventory.item(&slot), Some(&tool));

    inventory.remove(&slot).unwrap();
    let removed = inventory.step(Tick(3), &states, &capabilities);
    assert_eq!(removed.slots[0].transition.as_ref().unwrap().to.as_str(), "Empty");
    assert!(removed.slots[0].item_changed);
    assert_eq!(inventory.item(&slot), None);

    let rejected = inventory
        .store(&slot, &LibraryId::new("instance/sabre/not-a-tool"))
        .unwrap_err();
    assert_eq!(
        rejected,
        LibraryError::ItemNotAllowed {
            inventory: inventory_id.clone(),
            slot: slot.clone(),
            item: LibraryId::new("instance/sabre/not-a-tool"),
            capability: Capability::new("cap/inventory/item/sabre"),
        }
    );

    inventory.store(&slot, &tool).unwrap();
    let stored = inventory.step(Tick(4), &states, &capabilities);
    assert_eq!(stored.slots[0].transition.as_ref().unwrap().to.as_str(), "Stowed");
    assert!(stored.slots[0].item_changed);
    assert_eq!(inventory.item(&slot), Some(&tool));

    inventory.fault(&slot, "forced failure").unwrap();
    let faulted = inventory.step(Tick(5), &states, &capabilities);
    assert_eq!(faulted.slots[0].transition.as_ref().unwrap().to.as_str(), "Faulted");
    let recovering = inventory.step(Tick(6), &states, &capabilities);
    assert_eq!(recovering.slots[0].transition.as_ref().unwrap().to.as_str(), "Recovering");
    let restored = inventory.step(Tick(7), &states, &capabilities);
    assert_eq!(restored.slots[0].transition.as_ref().unwrap().to.as_str(), "Stowed");
    assert!(!restored.slots[0].item_changed);
    assert_eq!(inventory.item(&slot), Some(&tool));
}

#[test]
fn sabre_system_text_channel_loads_as_generic_local_command_channel() {
    let registry = sabre_registry();
    let handle = RegistryHandle::new().with_capabilities([Capability::new("cap/text")]);
    let loaded = registry
        .load_text_channel(&LibraryId::new("channel/sabre/system"), &handle)
        .expect("Sabre system text channel must load");
    let mut runtime = loaded.instantiate().expect("text channel instantiates");
    let sender = LibraryId::new("principal/local");

    runtime
        .queue_command(&sender, "/help")
        .expect("command must queue");

    let step = runtime.step(Tick(1), &BTreeSet::new());
    assert_eq!(step.committed.len(), 0);
    assert_eq!(step.commands.len(), 1);
    assert_eq!(step.commands[0].command.as_str(), "command/sabre/help");
    assert_eq!(step.rejected.len(), 0);
    assert_eq!(runtime.messages().len(), 0);
}

