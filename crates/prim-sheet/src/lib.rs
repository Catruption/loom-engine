//! A small retained interface surface. Nodes combine local layout, generic
//! paint data, and optional named actions instead of inheriting button, label,
//! or player-GUI classes.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn contains(self, point: [f32; 2]) -> bool {
        point[0] >= self.x && point[1] >= self.y
            && point[0] <= self.x + self.width
            && point[1] <= self.y + self.height
    }

    pub fn translated(self, offset: [f32; 2]) -> Self {
        Self { x: self.x + offset[0], y: self.y + offset[1], ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Fill { color: Color },
    Stroke { color: Color, width: f32 },
    Text { value: String, color: Color, size: f32 },
    Image { asset_id: String, tint: Color },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionBinding {
    pub button: PointerButton,
    pub action: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Interaction {
    pub enabled: bool,
    pub actions: Vec<ActionBinding>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    /// Position and extent relative to the parent node.
    pub layout: Rect,
    pub visible: bool,
    pub paint: Vec<Paint>,
    pub interaction: Option<Interaction>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(id: impl Into<String>, layout: Rect) -> Self {
        Self { id: id.into(), layout, visible: true, paint: Vec::new(), interaction: None, children: Vec::new() }
    }

    pub fn with_paint(mut self, paint: Paint) -> Self {
        self.paint.push(paint);
        self
    }

    pub fn with_child(mut self, child: Node) -> Self {
        self.children.push(child);
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InterfaceSheet {
    /// Input stream that owns this private interface surface, if any.
    pub owner_stream: Option<u64>,
    pub roots: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DrawCommand {
    pub node_id: String,
    pub rect: Rect,
    pub paint: Paint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiAction {
    pub owner_stream: Option<u64>,
    pub node_id: String,
    pub action: String,
}

impl InterfaceSheet {
    /// Flatten the tree into paint commands. Parent positions compose with the
    /// child's local rectangle; visibility suppresses an entire subtree.
    pub fn draw_commands(&self) -> Vec<DrawCommand> {
        let mut output = Vec::new();
        for node in &self.roots {
            collect_draw(node, [0.0, 0.0], &mut output);
        }
        output
    }

    /// Resolve a pointer press to the topmost enabled named action. A frontend
    /// can route the returned action to the owning input stream's script.
    pub fn pointer_action(&self, point: [f32; 2], button: PointerButton) -> Option<UiAction> {
        for node in self.roots.iter().rev() {
            if let Some(action) = hit_node(node, [0.0, 0.0], point, button, self.owner_stream) {
                return Some(action);
            }
        }
        None
    }
}

fn collect_draw(node: &Node, parent_offset: [f32; 2], output: &mut Vec<DrawCommand>) {
    if !node.visible {
        return;
    }
    let rect = node.layout.translated(parent_offset);
    for paint in &node.paint {
        output.push(DrawCommand { node_id: node.id.clone(), rect, paint: paint.clone() });
    }
    let offset = [rect.x, rect.y];
    for child in &node.children {
        collect_draw(child, offset, output);
    }
}

fn hit_node(
    node: &Node,
    parent_offset: [f32; 2],
    point: [f32; 2],
    button: PointerButton,
    owner_stream: Option<u64>,
) -> Option<UiAction> {
    if !node.visible {
        return None;
    }
    let rect = node.layout.translated(parent_offset);
    let offset = [rect.x, rect.y];
    for child in node.children.iter().rev() {
        if let Some(action) = hit_node(child, offset, point, button, owner_stream) {
            return Some(action);
        }
    }
    if !rect.contains(point) {
        return None;
    }
    let interaction = node.interaction.as_ref().filter(|interaction| interaction.enabled)?;
    let binding = interaction.actions.iter().find(|binding| binding.button == button)?;
    Some(UiAction { owner_stream, node_id: node.id.clone(), action: binding.action.clone() })
}
