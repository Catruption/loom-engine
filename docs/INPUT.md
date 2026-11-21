# Input streams

`prim-input` separates device reading from gameplay meaning. A platform adapter reads keys, pointer motion, touch, a gamepad, or a remote packet and produces an `InputFrame`: a tick, sequence number, and named action values. Action names are open strings chosen by the project; the engine does not reserve shooter-specific or player-specific actions.

An `InputRouter` can assign a stream to any entity. Many streams can feed one entity, and a stream can be reassigned without changing the entity's type. The latest frame stays available by stream for local interface code; entity systems consume the frames assigned to them. Frames are ordered by tick and sequence, and stale frames are rejected.

## Keyboard binding identity and labels

Keyboard bindings are keyed by `PhysicalKeyId`, a canonical physical-position identifier supplied by the platform adapter. The active layout's `KeyLabel` is stored separately and used for display. `KeyboardBindings::frame` emits named digital actions, so gameplay code consumes actions such as `move.forward` without knowing either the key position or its printed label.

For a winit 0.30 adapter, map `PhysicalKey::Code(KeyCode::...)` to the stable physical ID and use the event's `logical_key` to update the displayed label. Map character keys to `Character`, named keys to `Named`, dead keys to `Dead`, and unknown keys to `Unknown`; preserve `PhysicalKey::Unidentified` as a namespaced native ID for nonstandard keys. This is an adapter contract, not a winit dependency in `prim-input`. A layout adapter should call `set_layout_label` when it detects a layout change, even if a key has not been pressed since the change. Keep the user's binding on the physical ID, so the same keyboard position continues to trigger the action while its displayed character changes with the layout. Provide rebinding for unusual keyboards whose hardware moves keys.

Do not use printed characters as binding IDs: on QWERTY, Colemak, and other layouts, the same physical position may send different logical characters. The binding follows the physical position; the label follows the active layout. Events from multiple keyboards should carry distinct stream/device IDs at the adapter boundary if the game needs to distinguish devices.

This gives multiplayer a common boundary: local hardware and remote packets both produce the same timestamped action frame. A controller system decides how those actions affect a body, vehicle, camera, tool, or UI. Ownership and simulation authority remain separate concerns for the network layer.
