use prim_core::Tick;
use prim_library::*;
use std::collections::BTreeSet;

const CHANNEL_ID: &str = "channel/local";
const COMMAND_ID: &str = "command/local/help";
const CONFIG_ID: &str = "config/local/text";

fn granted_handle() -> RegistryHandle {
    RegistryHandle::restricted()
        .grant_capability("cap/text")
        .grant_capability("cap/text/admin")
}

fn build_registry() -> FrameworkRegistry {
    let mut help = TextCommandDef::new(COMMAND_ID, "event/local/help")
        .with_name("help")
        .with_name("/h");
    help.requires.insert(Capability::new("cap/text/admin"));
    let channel = TextChannelDef::new(CHANNEL_ID)
        .with_capacity(3)
        .with_max_text_bytes(32)
        .with_command(help);

    FrameworkRegistry::new([
        Capability::new("cap/text"),
        Capability::new("cap/text/admin"),
    ])
    .with_entry(RegistryEntry::config(
        CONFIG_ID,
        [(
            ConfigPath::new("text/label"),
            ConfigValue::Text("local".into()),
        )]
        .into_iter()
        .collect(),
    ))
    .with_entry(
        RegistryEntry::text_channel(CHANNEL_ID, channel)
            .requires("cap/text")
            .reference("config", CONFIG_ID),
    )
    .finish()
    .unwrap()
}

fn loaded(registry: &FrameworkRegistry) -> LoadedTextChannel {
    registry
        .load_text_channel(&LibraryId::new(CHANNEL_ID), &granted_handle())
        .unwrap()
}

fn capabilities(values: &[&str]) -> BTreeSet<Capability> {
    values.iter().map(|value| Capability::new(*value)).collect()
}

#[test]
fn channel_load_checks_capabilities_and_keeps_config_provenance() {
    let registry = build_registry();
    let channel = loaded(&registry);

    assert_eq!(channel.id.as_str(), CHANNEL_ID);
    assert_eq!(channel.config.text("text/label").unwrap(), Some("local"));
    assert_eq!(
        channel.config.provenance("text/label"),
        Some(&LibraryId::new(CONFIG_ID))
    );
    assert!(channel
        .requirements
        .contains(&Capability::new("cap/text")));
    assert!(channel.command("HELP").is_some());
    assert!(channel.command("/h").is_some());

    let denied = registry
        .load_text_channel(&LibraryId::new(CHANNEL_ID), &RegistryHandle::restricted())
        .unwrap_err();
    assert_eq!(
        denied,
        LibraryError::CapabilityDenied {
            entry: LibraryId::new(CHANNEL_ID),
            capability: Capability::new("cap/text"),
        }
    );

    let limited = registry
        .load_text_channel(
            &LibraryId::new(CHANNEL_ID),
            &RegistryHandle::restricted().grant_capability("cap/text"),
        )
        .unwrap();
    assert!(limited.command("help").is_some());
}

#[test]
fn duplicate_names_and_zero_capacity_fail_before_load() {
    let duplicate = TextChannelDef::new(CHANNEL_ID).with_command(
        TextCommandDef::new(COMMAND_ID, "event/local/help")
            .with_name("help")
            .with_name("HELP"),
    );
    let error = FrameworkRegistry::new([Capability::new("cap/text")])
        .with_entry(RegistryEntry::text_channel(CHANNEL_ID, duplicate))
        .finish()
        .err()
        .unwrap();
    assert_eq!(
        error,
        LibraryError::DuplicateTextCommand {
            channel: LibraryId::new(CHANNEL_ID),
            command: "HELP".into(),
        }
    );

    let zero = TextChannelDef::new(CHANNEL_ID).with_capacity(0);
    let error = FrameworkRegistry::new([Capability::new("cap/text")])
        .with_entry(RegistryEntry::text_channel(CHANNEL_ID, zero))
        .finish()
        .err()
        .unwrap();
    assert!(matches!(error, LibraryError::InvalidDocument(_)));
}

#[test]
fn messages_commit_on_ticks_in_order_and_retain_capacity() {
    let registry = build_registry();
    let mut runtime = loaded(&registry).instantiate().unwrap();
    let sender = LibraryId::new("principal/alice");
    let tag = LibraryId::new(TAG_USER);
    let grants = capabilities(&["cap/text"]);

    assert_eq!(runtime.definition().id.as_str(), CHANNEL_ID);
    assert_eq!(runtime.commands().count(), 1);
    assert!(runtime.command("/H").is_some());

    runtime
        .queue_message(&sender, "first", std::slice::from_ref(&tag))
        .unwrap();
    runtime.queue_message(&sender, "second", &[]).unwrap();
    assert!(runtime.messages().is_empty());
    assert_eq!(runtime.pending_count(), 2);

    let step = runtime.step(Tick(1), &grants);
    assert_eq!(step.tick, Tick(1));
    assert_eq!(step.committed.len(), 2);
    assert_eq!(step.committed[0].body, "first");
    assert_eq!(step.committed[0].id, TextMessageId(1));
    assert!(step.committed[0].has_tag(&tag));
    assert_eq!(step.committed[1].body, "second");
    assert_eq!(step.committed[1].id, TextMessageId(2));
    assert_eq!(runtime.pending_count(), 0);

    runtime.queue_message(&sender, "third", &[]).unwrap();
    runtime.queue_message(&sender, "fourth", &[]).unwrap();
    runtime.step(Tick(2), &grants);

    let bodies: Vec<&str> = runtime.messages().iter().map(|m| m.body.as_str()).collect();
    assert_eq!(bodies, vec!["second", "third", "fourth"]);
    assert_eq!(runtime.messages().front().unwrap().id, TextMessageId(2));
}

#[test]
fn commands_dispatch_only_when_capabilities_are_present_at_the_tick() {
    let registry = build_registry();
    let mut runtime = loaded(&registry).instantiate().unwrap();
    let sender = LibraryId::new("principal/alice");

    runtime.queue_command(&sender, "/help one two").unwrap();
    let rejected = runtime.step(Tick(1), &capabilities(&["cap/text"]));
    assert!(rejected.commands.is_empty());
    assert_eq!(rejected.rejected.len(), 1);
    assert_eq!(rejected.rejected[0].sender, sender);
    assert_eq!(
        rejected.rejected[0].reason,
        TextRejectionReason::MissingCapability {
            command: LibraryId::new(COMMAND_ID),
            capability: Capability::new("cap/text/admin"),
        }
    );

    runtime.queue_command(&sender, "h three").unwrap();
    let dispatched = runtime.step(
        Tick(2),
        &capabilities(&["cap/text", "cap/text/admin"]),
    );
    assert!(dispatched.rejected.is_empty());
    assert_eq!(dispatched.commands.len(), 1);
    let command = &dispatched.commands[0];
    assert_eq!(command.command.as_str(), COMMAND_ID);
    assert_eq!(command.event.as_str(), "event/local/help");
    assert_eq!(command.text, "h three");
    assert_eq!(command.args, vec!["three"]);
    assert_eq!(command.tick, Tick(2));
    assert!(runtime.messages().is_empty());
}

#[test]
fn invalid_text_is_rejected_before_it_is_queued() {
    let registry = build_registry();
    let mut runtime = loaded(&registry).instantiate().unwrap();
    let sender = LibraryId::new("principal/alice");

    assert_eq!(
        runtime.queue_message(&sender, "   ", &[]).unwrap_err(),
        LibraryError::EmptyText {
            channel: LibraryId::new(CHANNEL_ID),
        }
    );
    let long = "x".repeat(33);
    assert_eq!(
        runtime.queue_message(&sender, &long, &[]).unwrap_err(),
        LibraryError::TextTooLong {
            channel: LibraryId::new(CHANNEL_ID),
            bytes: 33,
            max: 32,
        }
    );
    assert_eq!(
        runtime.queue_command(&sender, "missing").unwrap_err(),
        LibraryError::UnknownTextCommand {
            channel: LibraryId::new(CHANNEL_ID),
            command: "missing".into(),
        }
    );
    assert_eq!(runtime.pending_count(), 0);
}

#[test]
fn late_channel_source_lowers_into_the_same_channel() {
    let source = r#"
capabilities := [λcap/text, λcap/text/admin]

λchannel/local := {
    provides := [λcap/text]
    λcapacity := 3
    λmax_text_bytes := 32
    λcommand := [
        λcommand/local/help,
        ["help", "/h"],
        λevent/local/help,
        [λcap/text/admin]
    ]
}
"#;
    let lowered = lower_late(source).unwrap().library;
    let json = serde_json::to_string(&lowered).unwrap();
    let registry = FrameworkRegistry::from_json(&json).unwrap();
    let channel = registry
        .load_text_channel(&LibraryId::new(CHANNEL_ID), &granted_handle())
        .unwrap();

    assert_eq!(channel.definition.capacity, 3);
    assert_eq!(channel.definition.max_text_bytes, 32);
    assert_eq!(channel.definition.commands.len(), 1);
    let command = channel.command("/h").unwrap();
    assert_eq!(command.event.as_str(), "event/local/help");
    assert!(command
        .requires
        .contains(&Capability::new("cap/text/admin")));
}
