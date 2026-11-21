# Interface surfaces

`InterfaceSheet` is a retained tree of generic `Node`s. Each node has a stable ID, a rectangle relative to its parent, paint data, optional interaction bindings, and children. A node becomes a button by combining paint with an enabled interaction and a named action; there is no separate engine button class.

The sheet can be owned by an input stream. `pointer_action` hit-tests children in reverse draw order and returns the owner stream, node ID, and action name for scripts to handle. `draw_commands` flattens paint into rectangles for a frontend renderer. This first layer supports absolute parent-relative rectangles; flex/grid layout, keyboard focus, clipping, accessibility metadata, and a renderer adapter remain future extensions.
