use prim_core::{EntityAllocator, Tick};
use prim_library::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

fn config_map(values: &[(&str, ConfigValue)]) -> ConfigMap {
    values
        .iter()
        .map(|(path, value)| (ConfigPath::new(*path), value.clone()))
        .collect()
}

fn build_registry() -> FrameworkRegistry {
    let mut idle = StateDef::traversal("Idle");
    idle.profile = config_map(&[
        ("movement_mode", ConfigValue::Text("Normal".into())),
        ("allow_attack", ConfigValue::Bool(true)),
    ]);

    let mut startup = StateDef::traversal("Startup");
    startup.profile = config_map(&[("movement_mode", ConfigValue::Text("Locked".into()))]);
    startup.timeout_ticks = Some(2);
    startup.enter_effects.push(LibraryId::new("effect/trail"));
    startup.cleanup_effects.push(LibraryId::new("effect/trail"));

    let mut active = StateDef::traversal("Active");
    active.profile = config_map(&[("movement_mode", ConfigValue::Text("Restricted".into()))]);
    active.timeout_ticks = Some(4);

    let mut faulted = StateDef::traversal("Faulted");
    faulted.timeout_ticks = Some(2);

    let machine = StateMachineDef::new("state_machine/actions", "Idle")
        .with_state(idle)
        .with_state(startup)
        .with_state(active)
        .with_state(faulted)
        .with_transition(
            TransitionDef::new("AttackRequested", "Idle", "Startup")
                .priority(100)
                .guard(TransitionGuard::ConfigBool {
                    path: ConfigPath::new("allow_attack"),
                    value: true,
                })
                .effect("effect/trail"),
        )
        .with_transition(TransitionDef::new("WaitRequested", "Idle", "Active").priority(10))
        .with_transition(TransitionDef::new("TimelineAdvanced", "Startup", "Active").priority(100))
        .with_transition(
            TransitionDef::new(TIMEOUT_EVENT, "Startup", "Active").priority(90),
        )
        .with_transition(
            TransitionDef::new(FAULT_EVENT, "Active", "Faulted").priority(1_000),
        )
        .with_transition(TransitionDef::new(TIMEOUT_EVENT, "Faulted", "Idle").priority(100))
        .with_transition(
            TransitionDef::new("RespawnRequested", "Active", "Idle")
                .priority(200)
                .guard(TransitionGuard::StateEq {
                    machine: LibraryId::new("state/life"),
                    state: StateId::new("Alive"),
                }),
        )
        .with_transition(TransitionDef::new("RecoveryFinished", "Active", "Idle").priority(100));

    let mut trail = EffectDef::new("effect/trail");
    trail.ttl_ticks = Some(4);
    trail.cleanup = vec![
        EffectCleanup::OnOwnerDestroyed,
        EffectCleanup::OnOwnerEpochChange,
        EffectCleanup::OnSourceStateExit,
        EffectCleanup::OnTtlExpired,
    ];
    trail.state_guards = vec![StateGuard {
        machine: LibraryId::new("state/action"),
        states: vec![StateId::new("Active")],
    }];
    trail.required_capabilities.insert(Capability::new("cap/effect"));
    trail.max_instances = Some(1);

    FrameworkRegistry::new([
        Capability::new("cap/action"),
        Capability::new("cap/effect"),
    ])
    .with_entry(RegistryEntry::state_machine("state_machine/actions", machine))
    .with_entry(RegistryEntry::effect("effect/trail", trail))
    .with_entry(RegistryEntry::config(
        "config/sabre_defaults",
        config_map(&[
            ("cooldown", ConfigValue::F64(0.5)),
            ("animation", ConfigValue::Text("swing".into())),
        ]),
    ))
    .with_entry(RegistryEntry::config(
        "config/player/akira",
        config_map(&[("cooldown", ConfigValue::F64(0.25))]),
    ))
    .with_entry(RegistryEntry::config(
        "config/other_defaults",
        config_map(&[("cooldown", ConfigValue::F64(0.8))]),
    ))
    .with_entry(
        RegistryEntry::class("class/sabre")
            .requires("cap/action")
            .reference("config", "config/sabre_defaults")
            .with_state_machine("state_machine/actions")
            .with_effect("effect/trail"),
    )
    .with_entry(
        RegistryEntry::class("class/other")
            .requires("cap/action")
            .reference("config", "config/other_defaults")
            .with_state_machine("state_machine/actions")
            .with_effect("effect/trail"),
    )
    .finish()
    .unwrap()
}

#[test]
fn config_loads_with_provenance_and_instance_overrides_win() {
    let registry = build_registry();

    let descriptors = RegistryHandle::new().query(&registry, Some(RegistryKind::Class));
    let ids: Vec<LibraryId> = descriptors.into_iter().map(|descriptor| descriptor.id).collect();
    assert_eq!(
        ids,
        vec![LibraryId::new("class/other"), LibraryId::new("class/sabre")]
    );

    let handle = RegistryHandle::new()
        .select_class("class/sabre")
        .select_profile("config/player/akira")
        .set_override("cooldown", 0.1_f64);

    let loaded = handle.load(&registry).unwrap();
    assert_eq!(loaded.config.f64("cooldown").unwrap(), Some(0.1));
    assert_eq!(
        loaded.config.provenance("cooldown"),
        Some(&LibraryId::new(CONFIG_INSTANCE_OVERRIDES))
    );
    assert_eq!(
        loaded.config.text("animation").unwrap(),
        Some("swing")
    );
    assert_eq!(
        loaded.config.provenance("animation"),
        Some(&LibraryId::new("config/sabre_defaults"))
    );
    assert_eq!(loaded.effect_ids, vec![LibraryId::new("effect/trail")]);
}

#[test]
fn handle_capability_grants_gate_class_loading() {
    let registry = build_registry();
    let restricted = RegistryHandle::restricted().select_class("class/sabre");
    assert_eq!(restricted.capabilities(), Some(&BTreeSet::new()));

    let denied = restricted.grant_capability("cap/action");
    assert_eq!(
        denied.load(&registry).unwrap_err(),
        LibraryError::CapabilityDenied {
            entry: LibraryId::new("class/sabre"),
            capability: Capability::new("cap/effect"),
        }
    );

    let granted = denied.grant_capability("cap/effect");
    assert!(granted.load(&registry).is_ok());
    assert_eq!(
        granted.capabilities().unwrap(),
        &BTreeSet::from([
            Capability::new("cap/action"),
            Capability::new("cap/effect"),
        ])
    );
}

#[test]
fn state_is_authoritative_and_only_one_transition_commits_per_tick() {
    let registry = build_registry();
    let handle = RegistryHandle::new().select_class("class/sabre");
    let loaded = handle.load(&registry).unwrap();
    let mut machine = loaded.new_machine().unwrap();

    let states = BTreeMap::new();
    let capabilities = BTreeSet::new();
    let context = StateContext::new(&loaded.config, &states, &capabilities);

    assert_eq!(machine.state_id().as_str(), "Idle");

    machine.dispatch("WaitRequested").unwrap();
    machine.dispatch("AttackRequested").unwrap();
    let step = machine.step(Tick(1), &context);

    assert_eq!(step.transition.as_ref().unwrap().to.as_str(), "Startup");
    assert_eq!(machine.state_id().as_str(), "Startup");
    assert_eq!(machine.transition_sequence(), 1);
    assert_eq!(step.spawn_effects, vec![LibraryId::new("effect/trail")]);
    assert!(
        step.rejected
            .iter()
            .any(|rejected| rejected.event.as_str() == "WaitRequested"
                && rejected.reason == RejectionReason::LowerPriorityTransitionCommitted)
    );

    let view = machine.view(&loaded.config);
    assert_eq!(view.state_id().as_str(), "Startup");
    assert_eq!(
        view.config().text("movement_mode").unwrap(),
        Some("Locked")
    );
    assert_eq!(view.profile().len(), 1);
}

#[test]
fn timeout_guard_and_fault_recovery_use_simulation_ticks() {
    let registry = build_registry();
    let handle = RegistryHandle::new().select_class("class/sabre");
    let loaded = handle.load(&registry).unwrap();
    let mut machine = loaded.new_machine().unwrap();

    let mut states = BTreeMap::new();
    states.insert(LibraryId::new("state/life"), StateId::new("Alive"));
    let capabilities = BTreeSet::new();
    let context = StateContext::new(&loaded.config, &states, &capabilities);

    machine.dispatch("AttackRequested").unwrap();
    machine.step(Tick(1), &context);
    assert_eq!(machine.state_id().as_str(), "Startup");

    let idle_step = machine.step(Tick(2), &context);
    assert!(idle_step.transition.is_none());
    assert_eq!(machine.state_id().as_str(), "Startup");

    let timeout_step = machine.step(Tick(3), &context);
    assert_eq!(timeout_step.transition.unwrap().event.as_str(), TIMEOUT_EVENT);
    assert_eq!(machine.state_id().as_str(), "Active");

    states.insert(LibraryId::new("state/life"), StateId::new("Dead"));
    let dead_context = StateContext::new(&loaded.config, &states, &capabilities);
    machine.dispatch("RespawnRequested").unwrap();
    let blocked = machine.step(Tick(4), &dead_context);
    assert!(blocked.transition.is_none());
    assert!(
        matches!(
            &blocked.rejected[0].reason,
            RejectionReason::GuardFailed(_)
        )
    );

    states.insert(LibraryId::new("state/life"), StateId::new("Alive"));
    let alive_context = StateContext::new(&loaded.config, &states, &capabilities);
    machine.dispatch("RespawnRequested").unwrap();
    let respawn = machine.step(Tick(5), &alive_context);
    assert_eq!(respawn.transition.unwrap().to.as_str(), "Idle");

    machine.dispatch("AttackRequested").unwrap();
    machine.step(Tick(6), &alive_context);
    machine.step(Tick(7), &alive_context);
    let active = machine.step(Tick(8), &alive_context);
    assert_eq!(active.transition.unwrap().to.as_str(), "Active");

    machine.fault("bad action").unwrap();
    let fault = machine.step(Tick(9), &alive_context);
    assert_eq!(fault.transition.unwrap().to.as_str(), "Faulted");

    let recovered = machine.step(Tick(11), &alive_context);
    assert_eq!(recovered.transition.unwrap().to.as_str(), "Idle");
}

#[test]
fn effects_cleanup_instead_of_becoming_stuck_state() {
    let registry = build_registry();
    let defs = registry.effect_defs();
    let mut runtime = EffectRuntime::new();

    let mut allocator = EntityAllocator::new();
    let owner = allocator.spawn();

    let mut owner_epochs = HashMap::new();
    owner_epochs.insert(owner, 0_u64);
    let mut states = BTreeMap::new();
    states.insert(LibraryId::new("state/action"), StateId::new("Active"));
    let capabilities = BTreeSet::from([Capability::new("cap/effect")]);

    let request = |epoch: u64| {
        EffectRequest::new("effect/trail", owner, epoch, "state/action", "Active")
            .from_transition(7)
    };

    let context = EffectContext::new(&states, &owner_epochs, &capabilities);
    let first = runtime
        .spawn(request(0), defs, &context, Tick(1))
        .unwrap();
    assert_eq!(runtime.len(), 1);
    assert!(
        runtime
            .spawn(request(0), defs, &context, Tick(1))
            .is_err_and(|error| matches!(error, LibraryError::EffectLimitReached { .. }))
    );

    states.insert(LibraryId::new("state/action"), StateId::new("Idle"));
    let context = EffectContext::new(&states, &owner_epochs, &capabilities);
    let cleaned = runtime.tick(defs, &context, Tick(2));
    assert_eq!(cleaned.len(), 1);
    assert_eq!(cleaned[0].token, first);
    assert_eq!(
        cleaned[0].reason,
        EffectCleanupReason::SourceStateExited
    );
    assert!(runtime.is_empty());

    states.insert(LibraryId::new("state/action"), StateId::new("Active"));
    let context = EffectContext::new(&states, &owner_epochs, &capabilities);
    let second = runtime
        .spawn(request(0), defs, &context, Tick(3))
        .unwrap();
    owner_epochs.insert(owner, 1);
    let context = EffectContext::new(&states, &owner_epochs, &capabilities);
    let cleaned = runtime.tick(defs, &context, Tick(4));
    assert_eq!(cleaned[0].token, second);
    assert_eq!(
        cleaned[0].reason,
        EffectCleanupReason::OwnerEpochChanged
    );

    let third = runtime
        .spawn(request(1), defs, &context, Tick(5))
        .unwrap();
    let cleaned = runtime.tick(defs, &context, Tick(9));
    assert_eq!(cleaned[0].token, third);
    assert_eq!(cleaned[0].reason, EffectCleanupReason::TtlExpired);
    assert!(runtime.is_empty());
}

#[test]
fn multiple_classes_are_loaded_without_copying_the_backend() {
    let registry = build_registry();

    let sabre = RegistryHandle::new()
        .select_class("class/sabre")
        .load(&registry)
        .unwrap();
    let other = RegistryHandle::new()
        .select_class("class/other")
        .load(&registry)
        .unwrap();

    assert!(Arc::ptr_eq(&sabre.state_machine, &other.state_machine));
    assert_ne!(sabre.class_id, other.class_id);
    assert_eq!(sabre.config.f64("cooldown").unwrap(), Some(0.5));
    assert_eq!(other.config.f64("cooldown").unwrap(), Some(0.8));

    let mut sabre_machine = sabre.new_machine().unwrap();
    let mut other_machine = other.new_machine().unwrap();
    let states = BTreeMap::new();
    let capabilities = BTreeSet::new();
    let sabre_context = StateContext::new(&sabre.config, &states, &capabilities);
    let other_context = StateContext::new(&other.config, &states, &capabilities);

    sabre_machine.dispatch("AttackRequested").unwrap();
    sabre_machine.step(Tick(1), &sabre_context);
    other_machine.step(Tick(1), &other_context);
    assert_eq!(sabre_machine.state_id().as_str(), "Startup");
    assert_eq!(other_machine.state_id().as_str(), "Idle");
}

#[test]
fn invalid_machines_and_missing_capabilities_fail_at_load_time() {
    let machine = StateMachineDef::new("state_machine/bad", "Idle")
        .with_state(StateDef::traversal("Idle"))
        .with_state(StateDef::traversal("Orphan"));
    assert!(matches!(
        machine.validate(),
        Err(LibraryError::UnreachableState { .. })
    ));

    let mut idle = StateDef::traversal("Idle");
    idle.terminal = true;
    let registry = FrameworkRegistry::new([])
        .with_entry(RegistryEntry::state_machine(
            "state_machine/actions",
            StateMachineDef::new("state_machine/actions", "Idle").with_state(idle),
        ))
        .with_entry(RegistryEntry::class("class/sabre").requires("cap/missing"))
        .finish()
        .unwrap();

    let error = RegistryHandle::new()
        .select_class("class/sabre")
        .load(&registry)
        .unwrap_err();
    assert!(matches!(error, LibraryError::MissingCapability { .. }));
}
