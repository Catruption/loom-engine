use prim_core::Tick;
use prim_library::*;
use std::collections::{BTreeMap, BTreeSet};

const INVENTORY_ID: &str = "inventory/test";
const SLOT_ID: &str = "slot/hand";
const ITEM_ID: &str = "item/tool";

fn config_map(values: &[(&str, ConfigValue)]) -> ConfigMap {
    values
        .iter()
        .map(|(path, value)| (ConfigPath::new(*path), value.clone()))
        .collect()
}

fn slot_machine() -> StateMachineDef {
    let mut faulted = StateDef::traversal("Faulted");
    faulted.timeout_ticks = Some(1);
    let mut recovering = StateDef::traversal("Recovering");
    recovering.timeout_ticks = Some(1);

    StateMachineDef::new("state_machine/test/inventory", "Empty")
        .with_state(StateDef::traversal("Empty"))
        .with_state(StateDef::traversal("Stowed"))
        .with_state(StateDef::traversal("Equipped"))
        .with_state(faulted)
        .with_state(recovering)
        .with_transition(TransitionDef::new(STORE_EVENT, "Empty", "Stowed").priority(100))
        .with_transition(TransitionDef::new(STORE_EVENT, "Stowed", "Stowed").priority(90))
        .with_transition(TransitionDef::new(EQUIP_EVENT, "Stowed", "Equipped").priority(100))
        .with_transition(TransitionDef::new(UNEQUIP_EVENT, "Equipped", "Stowed").priority(100))
        .with_transition(TransitionDef::new(REMOVE_EVENT, "Stowed", "Empty").priority(100))
        .with_transition(TransitionDef::new(REMOVE_EVENT, "Equipped", "Empty").priority(90))
        .with_transition(TransitionDef::new(RECOVER_EVENT, "Faulted", "Recovering").priority(100))
        .with_transition(TransitionDef::new(TIMEOUT_EVENT, "Faulted", "Recovering").priority(90))
        .with_transition(TransitionDef::new(TIMEOUT_EVENT, "Recovering", "Stowed").priority(90))
        .with_transition(TransitionDef::new(FAULT_EVENT, "Empty", "Faulted").priority(1_000))
        .with_transition(TransitionDef::new(FAULT_EVENT, "Stowed", "Faulted").priority(1_000))
        .with_transition(TransitionDef::new(FAULT_EVENT, "Equipped", "Faulted").priority(1_000))
}

fn inventory_def() -> InventoryDef {
    let mut slot = InventorySlotDef::new(SLOT_ID, "cap/item/tool");
    slot.initial = Some(LibraryId::new(ITEM_ID));
    slot.initial_state = Some(StateId::new("Stowed"));
    slot.allowed = vec![LibraryId::new(ITEM_ID)];
    InventoryDef::new(INVENTORY_ID).with_slot(slot)
}

fn build_registry(item_has_capability: bool) -> FrameworkRegistry {
    let item = RegistryEntry::prefab(
        ITEM_ID,
        PrefabDef {
            id: LibraryId::new(ITEM_ID),
            class: LibraryId::new("class/test"),
            config_defaults: ConfigMap::new(),
            slots: BTreeMap::new(),
        },
    );
    let item = if item_has_capability {
        item.provides("cap/item/tool")
    } else {
        item
    };

    FrameworkRegistry::new([
        Capability::new("cap/inventory"),
        Capability::new("cap/slot/hand"),
        Capability::new("cap/item/tool"),
    ])
    .with_entry(RegistryEntry::state_machine(
        "state_machine/test/inventory",
        slot_machine(),
    ))
    .with_entry(RegistryEntry::slot(SLOT_ID).provides("cap/slot/hand"))
    .with_entry(item)
    .with_entry(RegistryEntry::config(
        "config/test/inventory",
        config_map(&[("slot/label", ConfigValue::Text("hand".into()))]),
    ))
    .with_entry(
        RegistryEntry::inventory(INVENTORY_ID, inventory_def())
            .requires("cap/inventory")
            .reference("config", "config/test/inventory")
            .with_state_machine("state_machine/test/inventory"),
    )
    .finish()
    .unwrap()
}

fn granted_handle() -> RegistryHandle {
    RegistryHandle::restricted()
        .grant_capability("cap/inventory")
        .grant_capability("cap/slot/hand")
}

fn load_instance(registry: &FrameworkRegistry) -> InventoryInstance {
    registry
        .load_inventory(&LibraryId::new(INVENTORY_ID), &granted_handle())
        .unwrap()
        .instantiate()
        .unwrap()
}

fn empty_context() -> (BTreeMap<LibraryId, StateId>, BTreeSet<Capability>) {
    (BTreeMap::new(), BTreeSet::new())
}

#[test]
fn inventory_load_checks_capabilities_and_keeps_config_provenance() {
    let registry = build_registry(true);
    let loaded = registry
        .load_inventory(&LibraryId::new(INVENTORY_ID), &granted_handle())
        .unwrap();

    assert_eq!(loaded.state_machine_id.as_str(), "state_machine/test/inventory");
    assert_eq!(loaded.config.text("slot/label").unwrap(), Some("hand"));
    assert_eq!(
        loaded.config.provenance("slot/label"),
        Some(&LibraryId::new("config/test/inventory"))
    );
    assert!(loaded.requirements.contains(&Capability::new("cap/inventory")));
    assert!(loaded.requirements.contains(&Capability::new("cap/slot/hand")));

    let denied = registry
        .load_inventory(
            &LibraryId::new(INVENTORY_ID),
            &RegistryHandle::restricted().grant_capability("cap/inventory"),
        )
        .unwrap_err();
    assert_eq!(
        denied,
        LibraryError::CapabilityDenied {
            entry: LibraryId::new(INVENTORY_ID),
            capability: Capability::new("cap/slot/hand"),
        }
    );

    let missing_item_capability = build_registry(false)
        .load_inventory(&LibraryId::new(INVENTORY_ID), &granted_handle())
        .unwrap_err();
    assert_eq!(
        missing_item_capability,
        LibraryError::MissingCapability {
            entry: LibraryId::new(ITEM_ID),
            capability: Capability::new("cap/item/tool"),
        }
    );
}

#[test]
fn inventory_events_commit_on_simulation_ticks_and_never_write_items_early() {
    let registry = build_registry(true);
    let mut inventory = load_instance(&registry);
    let slot = LibraryId::new(SLOT_ID);
    let item = LibraryId::new(ITEM_ID);
    let (states, capabilities) = empty_context();

    assert_eq!(inventory.item(&slot), Some(&item));
    assert_eq!(inventory.state_id(&slot).unwrap().as_str(), "Stowed");

    inventory.equip(&slot).unwrap();
    assert_eq!(inventory.item(&slot), Some(&item));
    assert_eq!(inventory.state_id(&slot).unwrap().as_str(), "Stowed");
    assert_eq!(
        inventory.equip(&slot).unwrap_err(),
        LibraryError::InvalidInventoryRequest {
            inventory: LibraryId::new(INVENTORY_ID),
            slot: slot.clone(),
            reason: "another event is already queued for this slot",
        }
    );

    let equipped = inventory.step(Tick(1), &states, &capabilities);
    let equipped_slot = &equipped.slots[0];
    assert_eq!(equipped_slot.transition.as_ref().unwrap().to.as_str(), "Equipped");
    assert!(!equipped_slot.item_changed);
    assert_eq!(inventory.item(&slot), Some(&item));

    inventory.unequip(&slot).unwrap();
    let stowed = inventory.step(Tick(2), &states, &capabilities);
    assert_eq!(stowed.slots[0].transition.as_ref().unwrap().to.as_str(), "Stowed");
    assert!(!stowed.slots[0].item_changed);

    inventory.remove(&slot).unwrap();
    let removed = inventory.step(Tick(3), &states, &capabilities);
    assert_eq!(removed.slots[0].transition.as_ref().unwrap().to.as_str(), "Empty");
    assert!(removed.slots[0].item_changed);
    assert_eq!(inventory.item(&slot), None);

    let rejected = inventory.store(&slot, &LibraryId::new("item/not-allowed")).unwrap_err();
    assert_eq!(
        rejected,
        LibraryError::ItemNotAllowed {
            inventory: LibraryId::new(INVENTORY_ID),
            slot: slot.clone(),
            item: LibraryId::new("item/not-allowed"),
            capability: Capability::new("cap/item/tool"),
        }
    );
    assert_eq!(inventory.item(&slot), None);

    inventory.store(&slot, &item).unwrap();
    assert_eq!(inventory.item(&slot), None);
    let stored = inventory.step(Tick(4), &states, &capabilities);
    assert_eq!(stored.slots[0].transition.as_ref().unwrap().to.as_str(), "Stowed");
    assert!(stored.slots[0].item_changed);
    assert_eq!(inventory.item(&slot), Some(&item));

    let idle = inventory.step(Tick(5), &states, &capabilities);
    assert!(idle.slots[0].transition.is_none());
    assert!(!idle.slots[0].item_changed);
    assert_eq!(inventory.item(&slot), Some(&item));
}

#[test]
fn inventory_faults_recover_without_losing_or_inventing_items() {
    let registry = build_registry(true);
    let slot = LibraryId::new(SLOT_ID);
    let item = LibraryId::new(ITEM_ID);
    let (states, capabilities) = empty_context();

    let mut timeout = load_instance(&registry);
    timeout.fault(&slot, "forced failure").unwrap();
    assert_eq!(timeout.item(&slot), Some(&item));
    assert_eq!(
        timeout.step(Tick(1), &states, &capabilities).slots[0]
            .transition
            .as_ref()
            .unwrap()
            .to
            .as_str(),
        "Faulted"
    );
    assert_eq!(
        timeout.step(Tick(2), &states, &capabilities).slots[0]
            .transition
            .as_ref()
            .unwrap()
            .to
            .as_str(),
        "Recovering"
    );
    let restored = timeout.step(Tick(3), &states, &capabilities);
    assert_eq!(restored.slots[0].transition.as_ref().unwrap().to.as_str(), "Stowed");
    assert!(!restored.slots[0].item_changed);
    assert_eq!(timeout.item(&slot), Some(&item));

    let mut explicit = load_instance(&registry);
    explicit.fault(&slot, "forced failure").unwrap();
    explicit.step(Tick(1), &states, &capabilities);
    explicit.recover(&slot).unwrap();
    let recovering = explicit.step(Tick(2), &states, &capabilities);
    assert_eq!(recovering.slots[0].transition.as_ref().unwrap().to.as_str(), "Recovering");
    let restored = explicit.step(Tick(3), &states, &capabilities);
    assert_eq!(restored.slots[0].transition.as_ref().unwrap().to.as_str(), "Stowed");
    assert_eq!(explicit.item(&slot), Some(&item));
}

#[test]
fn inventory_unknown_slots_are_rejected_without_mutating_state() {
    let registry = build_registry(true);
    let mut inventory = load_instance(&registry);
    let unknown = LibraryId::new("slot/hand/left");

    assert_eq!(inventory.item(&unknown), None);
    assert!(inventory.state_id(&unknown).is_none());
    assert_eq!(
        inventory.equip(&unknown).unwrap_err(),
        LibraryError::UnknownSlot {
            inventory: LibraryId::new(INVENTORY_ID),
            slot: unknown,
        }
    );
}
