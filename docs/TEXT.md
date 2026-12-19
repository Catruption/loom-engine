# Text as a library primitive

> Text is library data and authoritative ordered state, not a new engine kind.
> Chat, terminal output, authored object text, and NPC dialogue all consume the
> same substrate instead of each inventing a message type.

## What exists

`prim-library` owns a generic text substrate:

- `TextChannelDef` lives at library root with a stable `LibraryId`, bounded
  retention capacity, a maximum text size, and authored commands.
- `TextCommandDef` maps exact names and aliases to a stable `EventId` and an
  optional set of required capabilities. Commands are declarations, not
  executable code.
- `LoadedTextChannel` is an immutable, resolved view with config provenance, a
  normalized command index, and the union of required capabilities.
- `TextRuntime` is per-holder authoritative state. Callers read the transcript
  and queue messages or command text; one simulation-tick `step` commits them.

There is deliberately no public method that rewrites a transcript record or
fabricates a message ID.

## Load-time checks

`FrameworkRegistry::load_text_channel` fails before a runtime exists when:

- the entry is not a `TextChannel` kind or has no `TextChannelDef`;
- capacity or `max_text_bytes` is zero;
- a command has no names or an empty event;
- command names contain whitespace or normalize to the same name within one
  channel, including aliases;
- the entry or a referenced definition does not satisfy a capability
  requirement;
- a config reference is missing.

Command matching trims, removes one leading `/`, and lowercases. The authored
spelling is preserved in the definition; normalization is only for lookup.

Config is resolved through the same layers used by classes and inventories:
entry defaults, referenced configs, authoring layers, profiles, then instance
overrides. Every value keeps its provenance.

## Tick semantics

`queue_message` and `queue_command` validate text immediately but do not change
the transcript. On `step(tick, capabilities)`:

1. pending requests commit in submission order;
2. each message receives the next stable `TextMessageId` for that runtime and
   is appended to the transcript;
3. retention drops the oldest records beyond `capacity`;
4. each command checks its required capabilities against the grants supplied to
   that tick;
5. a permitted command emits a `TextCommandDispatch` containing the stable
   command ID, event, sender, tick, exact text, and split arguments;
6. a denied command emits a `TextRejection` and produces no dispatch;
7. committed messages, dispatches, and rejections are returned as data.

Only simulation ticks advance time. Queueing more than `capacity` messages
before a step is allowed; retention is applied at commit, not at queue time.

## Commands never mutate the world

A committed command is an event. The caller decides whether that event drives a
state machine, effect, text reply, or nothing at all. This one rule is what lets
terminal commands, chat slash-commands, dialogue choices, and admin tools share
a path without turning the command parser into a privileged scripting host.

Capability guards are checked at commit, not at queue time, so a grant change
between input and simulation is respected.

## Consumers and non-goals

The substrate is intentionally narrower than any of its consumers:

| Consumer | What it adds |
| --- | --- |
| Terminal | A transcript view plus command dispatch onto local output |
| Chat | Membership, visibility, moderation, delivery, persistence, transport |
| Object text | A persisted entity property with owner and revision history |
| NPC dialogue | A dialogue graph that emits lines and accepts choices or input |
| System notices | One-way visibility and retention policy |

Those additions are adapters or recipes. They do not belong in the shared
channel type. In particular, this primitive does **not** implement:

- principals, sessions, authentication, or reconnect identity;
- networking, replication, ordering across peers, or deduplication;
- persistence, history beyond the bounded in-memory transcript, or search;
- moderation, rate limiting, spam policy, or permissions beyond capability
  grants;
- text input focus, IME, scrollback, styled runs, or any UI;
- game-specific channels or game-kind IDs in shared paths.

Those are the first things a real chat adapter must supply, and they are exactly
why chat should not be the engine type.

## `late` authoring shape

Text channels use the existing `late` lowering path:

```text
λchannel/local := {
    provides := [λcap/text]
    λcapacity := 128
    λmax_text_bytes := 1024
    λcommand := [
        λcommand/local/help,
        ["help", "/h"],
        λevent/local/help,
        [λcap/text/admin]
    ]
}
```

A `λcommand` list is `[command id, names, event, optional capabilities]`.
`λcapacity` and `λmax_text_bytes` are optional and default to 256 records and
4096 bytes.

## Harness status

The generic primitive is implemented and regression-tested in
`crates/prim-library/tests/text.rs`. It is not yet wired into `play-classic`; the
harness has no text panel, keyboard capture, or command consumer. That is
deliberate: observation-only wiring comes first, exactly as it did for
inventory.

The first adapter should stay local and prove four things before adding online
transport:

1. a transcript panel renders one channel;
2. command text emits an event and local text output;
3. denial is visible and does not mutate the transcript;
4. object text and NPC dialogue reuse the same formatting and entry path.
