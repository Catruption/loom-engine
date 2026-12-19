//! Loom-format `late` lowering.
//!
//! Notation is a source surface, not a second ontology. This module lowers
//! `λ...` entries into `LibraryDocument` / `RegistryEntry` primitives and
//! `π...` forms into action keyframe data. It is intentionally limited to the
//! subset used by the source-backed Sabre library.

use crate::{
    ActionCancel, ActionDef, ActionKeyframe, ActionTimeline, ActionVariant, BindingLayer,
    BindingScope, CancelPolicy, Capability, ConfigMap, ConfigPath, ConfigValue, EffectCleanup,
    EffectDef, EventId, InventoryDef, InventorySlotDef, KeyChord, KeyChordBinding, KeyId,
    LibraryDocument, LibraryError, LibraryId, LibraryResult, ModelDef, ModelPartDef, ModelShape,
    PrefabDef, RegistryEntry, RegistryKind, StateDef, StateGuard, StateId, StateKind,
    StateMachineDef, TextChannelDef, TextCommandDef, TransitionDef,
};
use std::collections::BTreeMap;

/// Value produced by the Loom format parser.
#[derive(Clone, Debug, PartialEq)]
pub enum LateValue {
    Bool(bool),
    I64(i64),
    F64(f64),
    Id(LibraryId),
    Name(String),
    List(Vec<LateValue>),
    Object(BTreeMap<String, LateValue>),
}

/// A `π...` primitive definition lowered from notation.
#[derive(Clone, Debug, PartialEq)]
pub struct LatePrimitive {
    pub name: String,
    pub parameters: Vec<String>,
    pub target: LibraryId,
    pub capability: LibraryId,
    pub mappings: BTreeMap<String, LateValue>,
}

/// Everything recovered from one Loom format source fragment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LateDocument {
    pub cells: BTreeMap<String, LateValue>,
    pub primitives: BTreeMap<String, LatePrimitive>,
    pub actions: BTreeMap<LibraryId, ActionDef>,
    pub library: LibraryDocument,
}

fn invalid(message: impl Into<String>) -> LibraryError {
    LibraryError::InvalidDocument(message.into())
}

fn scan_number(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
        i += 1;
    }
    if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
        let mut exponent = i + 1;
        if exponent < chars.len() && (chars[exponent] == '+' || chars[exponent] == '-') {
            exponent += 1;
        }
        if exponent < chars.len() && chars[exponent].is_ascii_digit() {
            i = exponent;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    i
}

fn lex(source: &str) -> LibraryResult<Vec<String>> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < chars.len() {
            let op = match (c, chars[i + 1]) {
                (':', '=') => Some(":="),
                ('-', '>') => Some("->"),
                ('|', '-') => Some("|-"),
                _ => None,
            };
            if let Some(op) = op {
                out.push(op.to_owned());
                i += 2;
                continue;
            }
        }

        match c {
            '→' => {
                out.push("->".to_owned());
                i += 1;
            }
            '⊢' => {
                out.push("|-".to_owned());
                i += 1;
            }
            '∈' => {
                out.push("∈".to_owned());
                i += 1;
            }
            '{' | '}' | '[' | ']' | '(' | ')' | ':' | ',' | '@' => {
                out.push(c.to_string());
                i += 1;
            }
            '"' | '\'' => {
                let quote = c;
                let start = i;
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    i += 1;
                }
                if i == chars.len() {
                    return Err(invalid("unterminated late string literal"));
                }
                i += 1;
                out.push(chars[start..i].iter().collect());
            }
            '-' if i + 1 < chars.len() && chars[i + 1].is_ascii_digit() => {
                let start = i;
                i = scan_number(&chars, i + 1);
                out.push(chars[start..i].iter().collect());
            }
            '0'..='9' => {
                let start = i;
                i = scan_number(&chars, i);
                out.push(chars[start..i].iter().collect());
            }
            _ => {
                let start = i;
                while i < chars.len() {
                    let d = chars[i];
                    if d.is_whitespace()
                        || matches!(d, '{' | '}' | '[' | ']' | '(' | ')' | ':' | ',' | '@')
                        || matches!(d, '∈' | '→' | '⊢')
                    {
                        break;
                    }
                    if (d == ':' && i + 1 < chars.len() && chars[i + 1] == '=')
                        || (d == '-' && i + 1 < chars.len() && chars[i + 1] == '>')
                        || (d == '|' && i + 1 < chars.len() && chars[i + 1] == '-')
                    {
                        break;
                    }
                    i += 1;
                }
                if start == i {
                    return Err(invalid("unrecognized character in late source"));
                }
                out.push(chars[start..i].iter().collect());
            }
        }
    }

    Ok(out)
}

struct Parser {
    tokens: Vec<String>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<String>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.pos).map(String::as_str)
    }

    fn next(&mut self) -> LibraryResult<String> {
        let token = self
            .peek()
            .ok_or_else(|| invalid("unexpected end of late source"))?
            .to_owned();
        self.pos += 1;
        Ok(token)
    }

    fn eat(&mut self, expected: &str) -> LibraryResult<()> {
        let found = self.next()?;
        if found == expected {
            Ok(())
        } else {
            Err(invalid(format!("expected `{expected}`, found `{found}`")))
        }
    }

    fn eat_optional(&mut self, expected: &str) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
}

fn strip_symbol<'a>(token: &'a str, symbol: char) -> LibraryResult<&'a str> {
    token
        .strip_prefix(symbol)
        .ok_or_else(|| invalid(format!("expected symbol `{symbol}`, found `{token}`")))
}

fn parse_id(token: &str) -> LibraryResult<LibraryId> {
    Ok(LibraryId::new(strip_symbol(token, 'λ')?))
}

fn parse_value(parser: &mut Parser) -> LibraryResult<LateValue> {
    let token = parser.next()?;
    match token.as_str() {
        "[" => {
            if parser.peek() == Some("+") {
                parser.next()?;
                parser.eat("]")?;
                return Ok(LateValue::Bool(true));
            }
            if parser.peek() == Some("-") {
                parser.next()?;
                parser.eat("]")?;
                return Ok(LateValue::Bool(false));
            }
            if parser.peek() == Some("]") {
                parser.next()?;
                return Ok(LateValue::List(Vec::new()));
            }
            let mut values = Vec::new();
            loop {
                values.push(parse_value(parser)?);
                if parser.eat_optional("]") {
                    break;
                }
                parser.eat(",")?;
            }
            Ok(LateValue::List(values))
        }
        "{" => {
            let mut values = BTreeMap::new();
            while parser.peek() != Some("}") {
                let key = parser.next()?;
                parser.eat(":=")?;
                values.insert(key, parse_value(parser)?);
            }
            parser.eat("}")?;
            Ok(LateValue::Object(values))
        }
        _ => {
            if (token.starts_with('"') && token.ends_with('"'))
                || (token.starts_with('\'') && token.ends_with('\''))
            {
                return Ok(LateValue::Name(token[1..token.len() - 1].to_owned()));
            }
            if let Some(id) = token.strip_prefix('λ') {
                return Ok(LateValue::Id(LibraryId::new(id)));
            }
            if let Ok(value) = token.parse::<i64>() {
                return Ok(LateValue::I64(value));
            }
            if let Ok(value) = token.parse::<f64>() {
                return Ok(LateValue::F64(value));
            }
            Ok(LateValue::Name(token))
        }
    }
}

fn parse_bool(parser: &mut Parser) -> LibraryResult<bool> {
    match parse_value(parser)? {
        LateValue::Bool(value) => Ok(value),
        other => Err(invalid(format!(
            "expected boolean cell value, found `{other:?}`"
        ))),
    }
}

fn parse_u32(parser: &mut Parser) -> LibraryResult<u32> {
    match parse_value(parser)? {
        LateValue::List(values) if values.len() == 1 => as_u32(&values[0]),
        value => as_u32(&value),
    }
}

#[allow(dead_code)]
fn parse_i32(parser: &mut Parser) -> LibraryResult<i32> {
    match parse_value(parser)? {
        LateValue::I64(value) => Ok(value as i32),
        other => Err(invalid(format!("expected integer, found `{other:?}`"))),
    }
}

fn skip_type(parser: &mut Parser) -> LibraryResult<()> {
    let mut depth = 0i32;
    loop {
        let token = parser
            .peek()
            .ok_or_else(|| invalid("unterminated primitive type"))?;
        if depth == 0 && (token == "," || token == "]") {
            return Ok(());
        }
        match token {
            "[" | "{" => depth += 1,
            "]" | "}" => depth -= 1,
            _ => {}
        }
        parser.next()?;
    }
}

fn parse_primitive(parser: &mut Parser) -> LibraryResult<LatePrimitive> {
    let token = parser.next()?;
    let name = strip_symbol(&token, 'π')?.to_owned();
    parser.eat(":=")?;
    parser.eat("[")?;

    let mut parameters = Vec::new();
    if parser.peek() != Some("]") {
        loop {
            parameters.push(parser.next()?);
            parser.eat("∈")?;
            skip_type(parser)?;
            if parser.eat_optional("]") {
                break;
            }
            parser.eat(",")?;
        }
    } else {
        parser.next()?;
    }

    parser.eat("->")?;
    let target = parse_id(&parser.next()?)?;
    parser.eat("|-")?;
    let capability = parse_id(&parser.next()?)?;
    parser.eat("{")?;

    let mut mappings = BTreeMap::new();
    while parser.peek() != Some("}") {
        let key = parser.next()?;
        if !(key.starts_with("λconfig/")
            || key.starts_with("λcancel/")
            || key.starts_with("λevent/")
            || key.starts_with("λeffect/"))
        {
            return Err(invalid(format!(
                "unsupported primitive mapping `{key}`"
            )));
        }
        parser.eat(":=")?;
        mappings.insert(key, parse_value(parser)?);
    }
    parser.eat("}")?;

    Ok(LatePrimitive {
        name,
        parameters,
        target,
        capability,
        mappings,
    })
}

fn substitute(
    value: &LateValue,
    environment: &BTreeMap<&str, &LateValue>,
) -> LibraryResult<LateValue> {
    match value {
        LateValue::Name(name) => Ok(environment
            .get(name.as_str())
            .map(|value| (*value).clone())
            .unwrap_or_else(|| LateValue::Name(name.clone()))),
        LateValue::List(values) => Ok(LateValue::List(
            values
                .iter()
                .map(|value| substitute(value, environment))
                .collect::<LibraryResult<Vec<_>>>()?,
        )),
        other => Ok(other.clone()),
    }
}

fn id_from_value(value: &LateValue) -> LibraryResult<LibraryId> {
    match value {
        LateValue::Id(id) => Ok(id.clone()),
        other => Err(invalid(format!("expected library id, found `{other:?}`"))),
    }
}

fn as_bool(value: &LateValue) -> LibraryResult<bool> {
    match value {
        LateValue::Bool(value) => Ok(*value),
        other => Err(invalid(format!("expected boolean, found `{other:?}`"))),
    }
}

fn as_u32(value: &LateValue) -> LibraryResult<u32> {
    match value {
        LateValue::I64(value) if *value >= 0 => Ok(*value as u32),
        other => Err(invalid(format!("expected non-negative integer, found `{other:?}`"))),
    }
}

fn strings_from_value(value: &LateValue) -> LibraryResult<Vec<String>> {
    match value {
        LateValue::List(values) => values
            .iter()
            .map(|value| match value {
                LateValue::Id(id) => Ok(id.as_str().to_owned()),
                LateValue::Name(name) => Ok(name.clone()),
                other => Err(invalid(format!(
                    "expected id or name, found `{other:?}`"
                ))),
            })
            .collect(),
        other => Err(invalid(format!("expected list, found `{other:?}`"))),
    }
}

fn string_from_value(value: &LateValue) -> LibraryResult<String> {
    match value {
        LateValue::Name(name) => Ok(name.clone()),
        LateValue::Id(id) => Ok(id.as_str().to_owned()),
        other => Err(invalid(format!("expected name, found `{other:?}`"))),
    }
}

fn number_as_f32(value: &LateValue) -> LibraryResult<f32> {
    match value {
        LateValue::I64(value) => Ok(*value as f32),
        LateValue::F64(value) => Ok(*value as f32),
        other => Err(invalid(format!("expected number, found `{other:?}`"))),
    }
}

fn f32_array<const N: usize>(value: &LateValue, label: &str) -> LibraryResult<[f32; N]> {
    let LateValue::List(values) = value else {
        return Err(invalid(format!("expected {label} list, found `{value:?}`")));
    };
    if values.len() != N {
        return Err(invalid(format!(
            "expected {N} {label} components, found {}",
            values.len()
        )));
    }
    let mut out = [0.0_f32; N];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = number_as_f32(value)?;
    }
    Ok(out)
}

fn u8_array<const N: usize>(value: &LateValue, label: &str) -> LibraryResult<[u8; N]> {
    let LateValue::List(values) = value else {
        return Err(invalid(format!("expected {label} list, found `{value:?}`")));
    };
    if values.len() != N {
        return Err(invalid(format!(
            "expected {N} {label} components, found {}",
            values.len()
        )));
    }
    let mut out = [0_u8; N];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = match value {
            LateValue::I64(value) if (0..=255).contains(value) => *value as u8,
            other => {
                return Err(invalid(format!(
                    "expected {label} byte value, found `{other:?}`"
                )))
            }
        };
    }
    Ok(out)
}

fn mesh_asset_from_value(value: &LateValue) -> LibraryResult<u64> {
    match value {
        LateValue::I64(value) if *value >= 0 => Ok(*value as u64),
        LateValue::Id(id) => id
            .as_str()
            .strip_prefix("asset/")
            .and_then(|rest| rest.parse().ok())
            .ok_or_else(|| invalid(format!("expected mesh asset id, found `{id}`"))),
        other => Err(invalid(format!("expected mesh asset id, found `{other:?}`"))),
    }
}

fn parse_model_part(value: LateValue) -> LibraryResult<ModelPartDef> {
    let LateValue::Object(mut fields) = value else {
        return Err(invalid("expected model part object"));
    };
    let name = fields
        .remove("name")
        .ok_or_else(|| invalid("model part is missing `name`"))
        .and_then(|value| string_from_value(&value))?;
    let shape_token = fields
        .remove("shape")
        .ok_or_else(|| invalid("model part is missing `shape`"))
        .and_then(|value| string_from_value(&value))?;
    let shape = match shape_token.to_ascii_lowercase().as_str() {
        "box" => ModelShape::Box,
        "sphere" => ModelShape::Sphere,
        "cylinder" => ModelShape::Cylinder,
        "wedge" => ModelShape::Wedge,
        "mesh" => ModelShape::Mesh,
        other => return Err(invalid(format!("unknown model part shape `{other}`"))),
    };
    let take = |fields: &mut BTreeMap<String, LateValue>, key: &str| {
        fields
            .remove(key)
            .ok_or_else(|| invalid(format!("model part is missing `{key}`")))
    };
    let size = f32_array::<3>(&take(&mut fields, "size")?, "size")?;
    let offset = f32_array::<3>(&take(&mut fields, "offset")?, "offset")?;
    let rotation = f32_array::<9>(&take(&mut fields, "rotation")?, "rotation")?;
    let color = u8_array::<3>(&take(&mut fields, "color")?, "color")?;
    let transparency = match fields.remove("transparency") {
        Some(value) => number_as_f32(&value)?,
        None => 0.0,
    };
    let reflectance = match fields.remove("reflectance") {
        Some(value) => number_as_f32(&value)?,
        None => 0.0,
    };
    let mesh_asset = match fields.remove("mesh") {
        Some(value) => Some(mesh_asset_from_value(&value)?),
        None => None,
    };
    let mesh_scale = match fields.remove("mesh_scale") {
        Some(value) => f32_array::<3>(&value, "mesh scale")?,
        None => [1.0, 1.0, 1.0],
    };
    if let Some((key, _)) = fields.into_iter().next() {
        return Err(invalid(format!("unknown model part field `{key}`")));
    }
    Ok(ModelPartDef {
        name,
        shape,
        size,
        offset,
        rotation,
        color,
        transparency,
        reflectance,
        mesh_asset,
        mesh_scale,
    })
}

fn config_value(value: LateValue) -> LibraryResult<ConfigValue> {
    match value {
        LateValue::Bool(value) => Ok(ConfigValue::Bool(value)),
        LateValue::I64(value) => Ok(ConfigValue::I64(value)),
        LateValue::F64(value) => Ok(ConfigValue::F64(value)),
        LateValue::Id(value) => Ok(ConfigValue::Id(value)),
        LateValue::Name(value) => Ok(ConfigValue::Text(value)),
        LateValue::List(_) | LateValue::Object(_) => {
            Err(invalid("lists and objects are not scalar config values"))
        }
    }
}

fn config_map(value: &LateValue) -> LibraryResult<ConfigMap> {
    let object = match value {
        LateValue::Object(object) => object,
        _ => return Err(invalid("expected config object")),
    };
    object
        .iter()
        .map(|(key, value)| {
            let path = key
                .strip_prefix("λconfig/")
                .ok_or_else(|| invalid(format!("expected config path, found `{key}`")))?;
            Ok((
                ConfigPath::new(path),
                config_value(value.clone())?,
            ))
        })
        .collect()
}

fn cancel_policy(
    primitive: &LatePrimitive,
    environment: &BTreeMap<&str, &LateValue>,
    value: &LateValue,
) -> LibraryResult<CancelPolicy> {
    let mode = match value {
        LateValue::Name(mode) => mode.as_str(),
        other => return Err(invalid(format!("expected cancel mode, found `{other:?}`"))),
    };
    let targets = match primitive.mappings.get("λcancel/targets") {
        Some(targets) => substitute(targets, environment)?,
        None => LateValue::List(Vec::new()),
    };
    let ids = match targets {
        LateValue::List(values) => values
            .iter()
            .map(id_from_value)
            .collect::<LibraryResult<Vec<_>>>()?,
        LateValue::Id(id) => vec![id],
        other => return Err(invalid(format!("expected target list, found `{other:?}`"))),
    };

    match mode {
        "None" => Ok(CancelPolicy::None),
        "Any" => Ok(CancelPolicy::Any),
        "Only" => {
            if ids.len() != 1 {
                return Err(invalid("Only cancel policy requires one target"));
            }
            Ok(CancelPolicy::Only(ids.into_iter().next().unwrap()))
        }
        "Include" => Ok(CancelPolicy::Include(ids)),
        "Exclude" => Ok(CancelPolicy::Exclude(ids)),
        other => Err(invalid(format!("unknown cancel mode `{other}`"))),
    }
}

fn effect_id_from_key(key: &str) -> LibraryId {
    let name = key.trim_start_matches("λeffect/");
    let name = name.split_once('/').map(|(_, tail)| tail).unwrap_or(name);
    LibraryId::new(format!("effect/{name}"))
}

fn event_id_from_library_id(id: &LibraryId) -> EventId {
    EventId::new(
        id.as_str()
            .strip_prefix("event/")
            .unwrap_or(id.as_str())
            .to_owned(),
    )
}

fn lower_application(
    primitive: &LatePrimitive,
    arguments: Vec<LateValue>,
) -> LibraryResult<ActionKeyframe> {
    if arguments.len() != primitive.parameters.len() {
        return Err(invalid(format!(
            "primitive `π{}` expects {} arguments, found {}",
            primitive.name,
            primitive.parameters.len(),
            arguments.len()
        )));
    }
    let environment: BTreeMap<&str, &LateValue> = primitive
        .parameters
        .iter()
        .zip(arguments.iter())
        .map(|(name, value)| (name.as_str(), value))
        .collect();

    let mut keyframe = ActionKeyframe {
        offset_ticks: 0,
        effects: Vec::new(),
        events: Vec::new(),
        config: BTreeMap::new(),
        cancel: None,
    };
    let target = primitive.target.as_str();
    if target.starts_with("effect/set/") {
        // Numbered `λeffect/NN/...` mappings provide the ordered effect set.
    } else if target.starts_with("effect/") {
        keyframe.effects.push(primitive.target.clone());
    } else if let Some(event) = target.strip_prefix("event/") {
        keyframe.events.push(EventId::new(event));
    } else if target != "action/cancel" && target != "action/result" {
        return Err(invalid(format!(
            "unsupported primitive target `{target}`"
        )));
    }

    let mut cancel = ActionCancel::default();
    let mut has_cancel = false;
    for (key, expression) in &primitive.mappings {
        let value = substitute(expression, &environment)?;
        if let Some(path) = key.strip_prefix("λconfig/") {
            keyframe
                .config
                .insert(ConfigPath::new(path), config_value(value)?);
        } else if let Some(field) = key.strip_prefix("λcancel/") {
            has_cancel = true;
            match field {
                "cancel" => cancel.cancel = cancel_policy(primitive, &environment, &value)?,
                "actionable" => cancel.actionable = cancel_policy(primitive, &environment, &value)?,
                "targets" => {}
                "modes" => cancel.modes = strings_from_value(&value)?,
                "until_request" => cancel.until_request = as_bool(&value)?,
                "ticks" => cancel.ticks = Some(as_u32(&value)?),
                other => return Err(invalid(format!("unknown cancel field `{other}`"))),
            }
        } else if key.starts_with("λevent/") {
            keyframe
                .events
                .push(event_id_from_library_id(&id_from_value(&value)?));
        } else if key.starts_with("λeffect/") {
            match value {
                LateValue::Id(id) => keyframe.effects.push(id),
                LateValue::Bool(true) => keyframe.effects.push(effect_id_from_key(key)),
                LateValue::Bool(false) => {}
                other => return Err(invalid(format!("expected effect id, found `{other:?}`"))),
            }
        }
    }
    if has_cancel {
        keyframe.cancel = Some(cancel);
    }
    Ok(keyframe)
}

fn parse_timeline(
    parser: &mut Parser,
    primitives: &BTreeMap<String, LatePrimitive>,
) -> LibraryResult<ActionTimeline> {
    let mut timeline = ActionTimeline::default();
    while parser.peek() != Some("}") {
        match parser.peek() {
            Some("startup") => {
                parser.next()?;
                parser.eat(":=")?;
                timeline.startup_ticks = parse_u32(parser)?;
            }
            Some("duration") => {
                parser.next()?;
                parser.eat(":=")?;
                timeline.duration_ticks = parse_u32(parser)?;
            }
            Some("@") => {
                parser.next()?;
                let tick = parser
                    .next()?
                    .parse::<u32>()
                    .map_err(|_| invalid("expected keyframe tick"))?;
                parser.eat(":")?;
                let application = parser.next()?;
                let name = strip_symbol(&application, 'π')?.to_owned();
                parser.eat("[")?;
                let mut arguments = Vec::new();
                if parser.peek() != Some("]") {
                    loop {
                        arguments.push(parse_value(parser)?);
                        if parser.eat_optional("]") {
                            break;
                        }
                        parser.eat(",")?;
                    }
                } else {
                    parser.next()?;
                }
                let primitive = primitives
                    .get(&name)
                    .ok_or_else(|| invalid(format!("unknown primitive `π{name}`")))?;
                let mut keyframe = lower_application(primitive, arguments)?;
                keyframe.offset_ticks = tick;
                timeline.keyframes.push(keyframe);
            }
            other => return Err(invalid(format!("unexpected timeline token `{other:?}`"))),
        }
    }
    parser.eat("}")?;
    Ok(timeline)
}

#[allow(dead_code)]
fn parse_action(
    parser: &mut Parser,
    primitives: &BTreeMap<String, LatePrimitive>,
) -> LibraryResult<ActionDef> {
    let token = parser.next()?;
    let mut action = ActionDef::new(parse_id(&token)?);
    parser.eat(":=")?;
    parser.eat("{")?;

    let mut scopes: BTreeMap<BindingScope, BindingLayer> = BTreeMap::new();
    let mut shortcuts = BTreeMap::new();

    while parser.peek() != Some("}") {
        let field = parser.next()?;
        parser.eat(":=")?;
        match field.as_str() {
            "attack" => action.attack = Some(parse_id(&parser.next()?)?),
            "animation" => action.animation = Some(parse_id(&parser.next()?)?),
            "cooldown" => action.cooldown_ticks = Some(parse_u32(parser)?),
            "queueable" => action.queueable = parse_bool(parser)?,
            "manual" => action.manual_cooldown = parse_bool(parser)?,
            "λarm_event" => {
                let event = id_from_value(&parse_value(parser)?)?;
                action.cooldown_arm_event = Some(event_id_from_library_id(&event));
            }
            "timeline" => {
                parser.eat("@")?;
                let _rate = parser.next()?;
                parser.eat("{")?;
                action.timeline = parse_timeline(parser, primitives)?;
            }
            "λtags" => {
                action.tags = strings_from_value(&parse_value(parser)?)?
                    .into_iter()
                    .collect();
            }
            "λshortcut" => match parse_value(parser)? {
                LateValue::List(values) if values.len() == 2 => {
                    let key = match &values[0] {
                        LateValue::Name(name) => KeyId::new(name.clone()),
                        other => return Err(invalid(format!("expected key, found `{other:?}`"))),
                    };
                    shortcuts.insert(key, id_from_value(&values[1])?);
                }
                other => return Err(invalid(format!("expected shortcut, found `{other:?}`"))),
            },
            "λbind" => match parse_value(parser)? {
                LateValue::List(values) => {
                    let mode = match &values[0] {
                        LateValue::Name(name) => name.clone(),
                        other => return Err(invalid(format!("expected mode, found `{other:?}`"))),
                    };
                    let form = match &values[1] {
                        LateValue::Name(name) => name.clone(),
                        other => return Err(invalid(format!("expected form, found `{other:?}`"))),
                    };
                    let scope = BindingScope::new(mode, form);
                    let layer = scopes
                        .entry(scope.clone())
                        .or_insert_with(|| BindingLayer::new(scope.clone()));
                    match values.get(2) {
                        Some(LateValue::Name(kind)) if kind == "single" && values.len() == 5 => {
                            let key = match &values[3] {
                                LateValue::Name(name) => KeyId::new(name.clone()),
                                other => {
                                    return Err(invalid(format!("expected key, found `{other:?}`")))
                                }
                            };
                            layer.singles.insert(key, id_from_value(&values[4])?);
                        }
                        Some(LateValue::Name(kind)) if kind == "vector" && values.len() == 6 => {
                            let first = match &values[3] {
                                LateValue::Name(name) => KeyId::new(name.clone()),
                                other => {
                                    return Err(invalid(format!("expected key, found `{other:?}`")))
                                }
                            };
                            let second = match &values[4] {
                                LateValue::Name(name) => KeyId::new(name.clone()),
                                other => {
                                    return Err(invalid(format!("expected key, found `{other:?}`")))
                                }
                            };
                            layer.chords.push(KeyChordBinding {
                                chord: KeyChord::new(first, second),
                                action: id_from_value(&values[5])?,
                            });
                        }
                        other => return Err(invalid(format!("expected binding, found `{other:?}`"))),
                    }
                }
                other => return Err(invalid(format!("expected binding, found `{other:?}`"))),
            },
            "λvariant" => match parse_value(parser)? {
                LateValue::List(values) if values.len() == 6 => {
                    let timeline = match &values[4] {
                        LateValue::List(pair) if pair.len() == 2 => ActionTimeline {
                            startup_ticks: as_u32(&pair[0])?,
                            duration_ticks: as_u32(&pair[1])?,
                            keyframes: Vec::new(),
                        },
                        other => {
                            return Err(invalid(format!("expected variant timeline, found `{other:?}`")))
                        }
                    };
                    let form = match &values[1] {
                        LateValue::Name(name) => Some(name.clone()),
                        LateValue::Id(id) => Some(id.as_str().to_owned()),
                        _ => None,
                    };
                    let alternate_group = match &values[5] {
                        LateValue::Name(name) if name != "-" => Some(name.clone()),
                        _ => None,
                    };
                    action.variants.push(ActionVariant {
                        id: id_from_value(&values[0])?,
                        form,
                        alternate_group,
                        attack: Some(id_from_value(&values[2])?),
                        animation: Some(id_from_value(&values[3])?),
                        timeline,
                    });
                }
                other => return Err(invalid(format!("expected variant, found `{other:?}`"))),
            },
            other => return Err(invalid(format!("unsupported action field `{other}`"))),
        }
    }
    parser.eat("}")?;
    action.bindings = scopes.into_values().collect();
    action.shortcuts = shortcuts;
    Ok(action)
}

#[allow(dead_code)]
fn parse_effect(parser: &mut Parser, id: LibraryId) -> LibraryResult<RegistryEntry> {
    let mut effect = EffectDef::new(id.clone());
    let mut entry = RegistryEntry::effect(id, effect.clone());
    while parser.peek() != Some("}") {
        let field = parser.next()?;
        parser.eat(":=")?;
        match field.as_str() {
            "λttl" => effect.ttl_ticks = Some(parse_u32(parser)?),
            "λcleanup" => {
                effect.cleanup = match parse_value(parser)? {
                    LateValue::List(values) => values
                        .iter()
                        .map(|value| match value {
                            LateValue::Id(id) => match id.as_str() {
                                "cleanup/OnOwnerDestroyed" => Ok(EffectCleanup::OnOwnerDestroyed),
                                "cleanup/OnOwnerEpochChange" => {
                                    Ok(EffectCleanup::OnOwnerEpochChange)
                                }
                                "cleanup/OnSourceStateExit" => Ok(EffectCleanup::OnSourceStateExit),
                                "cleanup/OnTtlExpired" => Ok(EffectCleanup::OnTtlExpired),
                                other => Err(invalid(format!("unknown cleanup `{other}`"))),
                            },
                            other => Err(invalid(format!("expected cleanup, found `{other:?}`"))),
                        })
                        .collect::<LibraryResult<Vec<_>>>()?,
                    other => return Err(invalid(format!("expected cleanup list, found `{other:?}`"))),
                };
            }
            "λmax_instances" => effect.max_instances = Some(parse_u32(parser)? as usize),
            other => return Err(invalid(format!("unsupported effect field `{other}`"))),
        }
    }
    parser.eat("}")?;
    effect.required_capabilities = entry.requirements.iter().cloned().collect();
    entry = entry.with_effect_def(effect);
    Ok(entry)
}

#[allow(dead_code)]
fn parse_state_machine(parser: &mut Parser, id: LibraryId) -> LibraryResult<RegistryEntry> {
    let mut machine = StateMachineDef::new(id.clone(), "Idle");
    while parser.peek() != Some("}") {
        let field = parser.next()?;
        parser.eat(":=")?;
        if let Some(name) = field.strip_prefix("λstate/") {
            let value = parse_value(parser)?;
            let object = match value {
                LateValue::Object(object) => object,
                other => return Err(invalid(format!("expected state object, found `{other:?}`"))),
            };
            let mut state = StateDef::traversal(StateId::new(name));
            for (key, value) in object {
                match key.as_str() {
                    "λkind" => match value {
                        LateValue::Name(kind) if kind == "Property" => {
                            state.kind = StateKind::Property
                        }
                        LateValue::Name(kind) if kind == "Traversal" => {
                            state.kind = StateKind::Traversal
                        }
                        other => return Err(invalid(format!("unknown state kind `{other:?}`"))),
                    },
                    "λtimeout" => state.timeout_ticks = Some(as_u32(&value)?),
                    "λterminal" => state.terminal = as_bool(&value)?,
                    "λprofile" => state.profile = config_map(&value)?,
                    "λenter_effects" => {
                        state.enter_effects = ids_from_value(&value)?
                    }
                    "λexit_effects" => state.exit_effects = ids_from_value(&value)?,
                    "λcleanup_effects" => state.cleanup_effects = ids_from_value(&value)?,
                    other => return Err(invalid(format!("unsupported state field `{other}`"))),
                }
            }
            machine = machine.with_state(state);
        } else if field == "λinitial" {
            machine.initial = StateId::new(id_from_value(&parse_value(parser)?)?.as_str());
        } else if field == "λtransition" {
            let values = match parse_value(parser)? {
                LateValue::List(values) => values,
                _other => return Err(invalid("expected transition list")),
            };
            if values.len() < 3 {
                return Err(invalid("transition requires event, from, and to"));
            }
            let event = match &values[0] {
                LateValue::Id(id) => EventId::new(id.as_str().trim_start_matches("event/")),
                other => return Err(invalid(format!("expected event, found `{other:?}`"))),
            };
            let from = match &values[1] {
                LateValue::Id(id) => StateId::new(id.as_str().trim_start_matches("state/")),
                other => return Err(invalid(format!("expected state, found `{other:?}`"))),
            };
            let to = match &values[2] {
                LateValue::Id(id) => StateId::new(id.as_str().trim_start_matches("state/")),
                other => return Err(invalid(format!("expected state, found `{other:?}`"))),
            };
            let mut transition = TransitionDef::new(event, from, to);
            if let Some(value) = values.get(3) {
                transition.priority = match value {
                    LateValue::I64(value) => *value as i32,
                    other => return Err(invalid(format!("expected priority, found `{other:?}`"))),
                };
            }
            machine = machine.with_transition(transition);
        } else {
            return Err(invalid(format!("unsupported state machine field `{field}`")));
        }
    }
    parser.eat("}")?;
    Ok(RegistryEntry::state_machine(id, machine))
}

fn ids_from_value(value: &LateValue) -> LibraryResult<Vec<LibraryId>> {
    match value {
        LateValue::List(values) => values.iter().map(id_from_value).collect(),
        other => Err(invalid(format!("expected id list, found `{other:?}`"))),
    }
}

fn capabilities_from_value(value: &LateValue) -> LibraryResult<Vec<Capability>> {
    let ids = ids_from_value(value)?;
    Ok(ids
        .into_iter()
        .map(|id| Capability::new(id.as_str().to_owned()))
        .collect())
}

fn entry_kind(id: &str) -> LibraryResult<RegistryKind> {
    if id.starts_with("config/") {
        Ok(RegistryKind::Config)
    } else if id.starts_with("state_machine/") {
        Ok(RegistryKind::StateMachine)
    } else if id.starts_with("effect/") {
        Ok(RegistryKind::Effect)
    } else if id.starts_with("action/") {
        Ok(RegistryKind::Action)
    } else if id.starts_with("model/") {
        Ok(RegistryKind::Model)
    } else if id.starts_with("slot/") {
        Ok(RegistryKind::Slot)
    } else if id.starts_with("instance/") {
        Ok(RegistryKind::Prefab)
    } else if id.starts_with("inventory/") {
        Ok(RegistryKind::Inventory)
    } else if id.starts_with("channel/") {
        Ok(RegistryKind::TextChannel)
    } else if id.starts_with("class/") {
        Ok(RegistryKind::Class)
    } else {
        Err(invalid(format!("unknown library namespace `{id}`")))
    }
}

fn parse_entry(
    parser: &mut Parser,
    primitives: &BTreeMap<String, LatePrimitive>,
) -> LibraryResult<(LibraryId, ActionDef, RegistryEntry)> {
    let token = parser.next()?;
    let id = parse_id(&token)?;
    let kind = entry_kind(id.as_str())?;
    let mut entry = match kind {
        RegistryKind::Config => RegistryEntry::config(id.clone(), ConfigMap::new()),
        RegistryKind::StateMachine => RegistryEntry::state_machine(id.clone(), StateMachineDef::new(id.clone(), "Idle")),
        RegistryKind::Effect => RegistryEntry::effect(id.clone(), EffectDef::new(id.clone())),
        RegistryKind::Action => RegistryEntry::action(id.clone(), ActionDef::new(id.clone())),
        RegistryKind::Prefab => RegistryEntry::prefab(id.clone(), PrefabDef {
            id: id.clone(),
            class: LibraryId::new("class/unset"),
            config_defaults: ConfigMap::new(),
            slots: BTreeMap::new(),
        }),
        RegistryKind::Model => RegistryEntry::model(id.clone(), ModelDef::new(id.clone())),
        RegistryKind::Slot => RegistryEntry::slot(id.clone()),
        RegistryKind::Inventory => {
            RegistryEntry::inventory(id.clone(), InventoryDef::new(id.clone()))
        }
        RegistryKind::TextChannel => {
            RegistryEntry::text_channel(id.clone(), TextChannelDef::new(id.clone()))
        }
        RegistryKind::Class => RegistryEntry::class(id.clone()),
    };
    parser.eat(":=")?;
    parser.eat("{")?;

    let mut action = None;
    let mut state_machine = None;
    let mut effect = None;
    let mut prefab = None;
    let mut model = None;
    let mut inventory = None;
    let mut text_channel = None;

    while parser.peek() != Some("}") {
        if parser.peek() == Some("|-") {
            parser.next()?;
            entry
                .requirements
                .extend(capabilities_from_value(&parse_value(parser)?)?);
            continue;
        }
        let field = parser.next()?;
        parser.eat(":=")?;
        match field.as_str() {
            "provides" => entry
                .provides
                .extend(capabilities_from_value(&parse_value(parser)?)?),
            "λstate_machine" => entry.state_machine = Some(id_from_value(&parse_value(parser)?)?),
            "λeffects" => entry.effects = ids_from_value(&parse_value(parser)?)?,
            "λactions" => entry.actions = ids_from_value(&parse_value(parser)?)?,
            "λanchor" if kind == RegistryKind::Model => {
                let def = model.get_or_insert_with(|| ModelDef::new(id.clone()));
                def.anchor = Some(string_from_value(&parse_value(parser)?)?);
            }
            "λpart" if kind == RegistryKind::Model => {
                let part = parse_model_part(parse_value(parser)?)?;
                model
                    .get_or_insert_with(|| ModelDef::new(id.clone()))
                    .parts
                    .push(part);
            }
            "λclass" if kind == RegistryKind::Prefab => {
                let class = id_from_value(&parse_value(parser)?)?;
                let def = prefab.get_or_insert_with(|| PrefabDef {
                    id: id.clone(),
                    class: LibraryId::new("class/unset"),
                    config_defaults: ConfigMap::new(),
                    slots: BTreeMap::new(),
                });
                def.class = class;
            }
            "λslot" if kind == RegistryKind::Prefab => {
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected slot pair")),
                };
                if values.len() != 2 {
                    return Err(invalid("slot pair requires slot and definition"));
                }
                prefab.get_or_insert_with(|| PrefabDef {
                    id: id.clone(),
                    class: LibraryId::new("class/unset"),
                    config_defaults: ConfigMap::new(),
                    slots: BTreeMap::new(),
                })
                .slots
                .insert(id_from_value(&values[0])?, id_from_value(&values[1])?);
            }
            "λslot" if kind == RegistryKind::Inventory => {
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected inventory slot")),
                };
                if values.len() != 5 {
                    return Err(invalid(
                        "inventory slot requires slot, capability, item, state, and allowed ids",
                    ));
                }
                let slot_id = id_from_value(&values[0])?;
                let accepts = Capability::new(id_from_value(&values[1])?.into_string());
                let initial = match &values[2] {
                    LateValue::Id(item) => Some(item.clone()),
                    LateValue::Name(name) if name == "-" => None,
                    other => return Err(invalid(format!("expected initial item, found `{other:?}`"))),
                };
                let initial_state = match &values[3] {
                    LateValue::Id(state) => Some(StateId::new(
                        state.as_str().trim_start_matches("state/"),
                    )),
                    LateValue::Name(name) if name == "-" => None,
                    other => return Err(invalid(format!("expected initial state, found `{other:?}`"))),
                };
                let def = inventory.get_or_insert_with(|| InventoryDef::new(id.clone()));
                def.slots.insert(
                    slot_id.clone(),
                    InventorySlotDef {
                        id: slot_id,
                        accepts,
                        initial,
                        initial_state,
                        allowed: ids_from_value(&values[4])?,
                    },
                );
            }
            "λcapacity" if kind == RegistryKind::TextChannel => {
                let def = text_channel.get_or_insert_with(|| TextChannelDef::new(id.clone()));
                def.capacity = parse_u32(parser)? as usize;
            }
            "λmax_text_bytes" if kind == RegistryKind::TextChannel => {
                let def = text_channel.get_or_insert_with(|| TextChannelDef::new(id.clone()));
                def.max_text_bytes = parse_u32(parser)? as usize;
            }
            "λcommand" if kind == RegistryKind::TextChannel => {
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected text command list")),
                };
                if values.len() < 3 || values.len() > 4 {
                    return Err(invalid(
                        "text command requires id, names, event, and optional capabilities",
                    ));
                }
                let command_id = id_from_value(&values[0])?;
                let names = strings_from_value(&values[1])?;
                let event = match &values[2] {
                    LateValue::Id(id) => EventId::new(id.as_str().to_owned()),
                    other => return Err(invalid(format!("expected command event, found `{other:?}`"))),
                };
                let mut command = TextCommandDef::new(command_id, event);
                command.names = names;
                if let Some(capabilities) = values.get(3) {
                    command.requires = capabilities_from_value(capabilities)?
                        .into_iter()
                        .collect();
                }
                text_channel
                    .get_or_insert_with(|| TextChannelDef::new(id.clone()))
                    .commands
                    .push(command);
            }
            _ if field.starts_with("λconfig/") => {
                let path = ConfigPath::new(field.trim_start_matches("λconfig/"));
                let value = config_value(parse_value(parser)?)?;
                if let Some(def) = prefab.as_mut() {
                    def.config_defaults.insert(path, value);
                } else {
                    entry.config_defaults.insert(path, value);
                }
            }
            _ if field.starts_with("λreference/") => {
                let path = field.trim_start_matches("λreference/");
                entry.references.insert(
                    ConfigPath::new(path),
                    id_from_value(&parse_value(parser)?)?,
                );
            }
            "timeline" if kind == RegistryKind::Action => {
                parser.eat("@")?;
                let _rate = parser.next()?;
                parser.eat("{")?;
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                def.timeline = parse_timeline(parser, primitives)?;
                action = Some(def);
            }
            "attack" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                def.attack = Some(parse_id(&parser.next()?)?);
                action = Some(def);
            }
            "animation" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                def.animation = Some(parse_id(&parser.next()?)?);
                action = Some(def);
            }
            "cooldown" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                def.cooldown_ticks = Some(parse_u32(parser)?);
                action = Some(def);
            }
            "queueable" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                def.queueable = parse_bool(parser)?;
                action = Some(def);
            }
            "manual" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                def.manual_cooldown = parse_bool(parser)?;
                action = Some(def);
            }
            "λarm_event" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                let event = id_from_value(&parse_value(parser)?)?;
                def.cooldown_arm_event = Some(event_id_from_library_id(&event));
                action = Some(def);
            }
            "λtags" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                def.tags = strings_from_value(&parse_value(parser)?)?.into_iter().collect();
                action = Some(def);
            }
            "λshortcut" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected shortcut pair")),
                };
                let key = match &values[0] {
                    LateValue::Name(name) => KeyId::new(name.clone()),
                    other => return Err(invalid(format!("expected key, found `{other:?}`"))),
                };
                def.shortcuts.insert(key, id_from_value(&values[1])?);
                action = Some(def);
            }
            "λbind" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected binding list")),
                };
                let mode = match &values[0] {
                    LateValue::Name(name) => name.clone(),
                    _other => return Err(invalid("expected mode")),
                };
                let form = match &values[1] {
                    LateValue::Name(name) => name.clone(),
                    _other => return Err(invalid("expected form")),
                };
                let scope = BindingScope::new(mode, form);
                let layer = def
                    .bindings
                    .iter_mut()
                    .find(|layer| layer.scope == scope);
                let layer = match layer {
                    Some(layer) => layer,
                    None => {
                        def.bindings.push(BindingLayer::new(scope.clone()));
                        def.bindings.last_mut().unwrap()
                    }
                };
                match values.get(2) {
                    Some(LateValue::Name(kind)) if kind == "single" => {
                        let key = match &values[3] {
                            LateValue::Name(name) => KeyId::new(name.clone()),
                            _other => return Err(invalid("expected key")),
                        };
                        layer.singles.insert(key, id_from_value(&values[4])?);
                    }
                    Some(LateValue::Name(kind)) if kind == "vector" => {
                        let first = match &values[3] {
                            LateValue::Name(name) => KeyId::new(name.clone()),
                            _other => return Err(invalid("expected key")),
                        };
                        let second = match &values[4] {
                            LateValue::Name(name) => KeyId::new(name.clone()),
                            _other => return Err(invalid("expected key")),
                        };
                        layer.chords.push(KeyChordBinding {
                            chord: KeyChord::new(first, second),
                            action: id_from_value(&values[5])?,
                        });
                    }
                    other => return Err(invalid(format!("expected binding, found `{other:?}`"))),
                }
                action = Some(def);
            }
            "λvariant" if kind == RegistryKind::Action => {
                let mut def = action.take().unwrap_or_else(|| ActionDef::new(id.clone()));
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected variant list")),
                };
                let pair = match &values[4] {
                    LateValue::List(pair) if pair.len() == 2 => pair,
                    _other => return Err(invalid("expected variant timeline")),
                };
                def.variants.push(ActionVariant {
                    id: id_from_value(&values[0])?,
                    form: match &values[1] {
                        LateValue::Name(name) => Some(name.clone()),
                        _ => None,
                    },
                    alternate_group: match &values[5] {
                        LateValue::Name(name) if name != "-" => Some(name.clone()),
                        _ => None,
                    },
                    attack: Some(id_from_value(&values[2])?),
                    animation: Some(id_from_value(&values[3])?),
                    timeline: ActionTimeline {
                        startup_ticks: as_u32(&pair[0])?,
                        duration_ticks: as_u32(&pair[1])?,
                        keyframes: Vec::new(),
                    },
                });
                action = Some(def);
            }
            "λrequires" if kind == RegistryKind::Effect => {
                let mut def = effect.take().unwrap_or_else(|| EffectDef::new(id.clone()));
                def.required_capabilities
                    .extend(capabilities_from_value(&parse_value(parser)?)?);
                effect = Some(def);
            }
            "λttl" if kind == RegistryKind::Effect => {
                let mut def = effect.take().unwrap_or_else(|| EffectDef::new(id.clone()));
                def.ttl_ticks = Some(parse_u32(parser)?);
                effect = Some(def);
            }
            "λcleanup" if kind == RegistryKind::Effect => {
                let mut def = effect.take().unwrap_or_else(|| EffectDef::new(id.clone()));
                def.cleanup = match parse_value(parser)? {
                    LateValue::List(values) => values
                        .iter()
                        .map(|value| match value {
                            LateValue::Id(id) => match id.as_str() {
                                "cleanup/OnOwnerDestroyed" => Ok(EffectCleanup::OnOwnerDestroyed),
                                "cleanup/OnOwnerEpochChange" => Ok(EffectCleanup::OnOwnerEpochChange),
                                "cleanup/OnSourceStateExit" => Ok(EffectCleanup::OnSourceStateExit),
                                "cleanup/OnTtlExpired" => Ok(EffectCleanup::OnTtlExpired),
                                other => Err(invalid(format!("unknown cleanup `{other}`"))),
                            },
                            other => Err(invalid(format!("expected cleanup, found `{other:?}`"))),
                        })
                        .collect::<LibraryResult<Vec<_>>>()?,
                    _other => return Err(invalid("expected cleanup list")),
                };
                effect = Some(def);
            }
            "λmax_instances" if kind == RegistryKind::Effect => {
                let mut def = effect.take().unwrap_or_else(|| EffectDef::new(id.clone()));
                def.max_instances = Some(parse_u32(parser)? as usize);
                effect = Some(def);
            }
            "λstate_guard" if kind == RegistryKind::Effect => {
                let mut def = effect.take().unwrap_or_else(|| EffectDef::new(id.clone()));
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected state guard")),
                };
                let machine = id_from_value(&values[0])?;
                let states = match &values[1] {
                    LateValue::List(values) => values
                        .iter()
                        .map(|value| {
                            let id = id_from_value(value)?;
                            Ok(StateId::new(
                                id.as_str().strip_prefix("state/").unwrap_or(id.as_str()),
                            ))
                        })
                        .collect::<LibraryResult<Vec<_>>>()?,
                    _other => return Err(invalid("expected guarded states")),
                };
                def.state_guards.push(StateGuard { machine, states });
                effect = Some(def);
            }
            _ if field.starts_with("λstate/") && kind == RegistryKind::StateMachine => {
                let name = field.trim_start_matches("λstate/");
                let mut machine = match state_machine.take() {
                    Some(machine) => machine,
                    None => StateMachineDef::new(id.clone(), "Idle"),
                };
                let object = match parse_value(parser)? {
                    LateValue::Object(object) => object,
                    _other => return Err(invalid("expected state object")),
                };
                let mut state = StateDef::traversal(StateId::new(name));
                for (key, value) in object {
                    match key.as_str() {
                        "λkind" => match value {
                            LateValue::Name(kind) if kind == "Property" => {
                                state.kind = StateKind::Property
                            }
                            _ => state.kind = StateKind::Traversal,
                        },
                        "λtimeout" => state.timeout_ticks = Some(as_u32(&value)?),
                        "λterminal" => state.terminal = as_bool(&value)?,
                        "λprofile" => state.profile = config_map(&value)?,
                        "λcleanup_effects" => state.cleanup_effects = ids_from_value(&value)?,
                        other => return Err(invalid(format!("unsupported state field `{other}`"))),
                    }
                }
                machine = machine.with_state(state);
                state_machine = Some(machine);
            }
            "λinitial" if kind == RegistryKind::StateMachine => {
                let mut machine = state_machine
                    .take()
                    .unwrap_or_else(|| StateMachineDef::new(id.clone(), "Idle"));
                let initial = id_from_value(&parse_value(parser)?)?;
                machine.initial = StateId::new(
                    initial
                        .as_str()
                        .strip_prefix("state/")
                        .unwrap_or(initial.as_str()),
                );
                state_machine = Some(machine);
            }
            "λtransition" if kind == RegistryKind::StateMachine => {
                let mut machine = state_machine
                    .take()
                    .unwrap_or_else(|| StateMachineDef::new(id.clone(), "Idle"));
                let values = match parse_value(parser)? {
                    LateValue::List(values) => values,
                    _other => return Err(invalid("expected transition list")),
                };
                let event = match &values[0] {
                    LateValue::Id(id) => EventId::new(id.as_str().to_owned()),
                    _other => return Err(invalid("expected event")),
                };
                let from = match &values[1] {
                    LateValue::Id(id) => StateId::new(id.as_str().trim_start_matches("state/")),
                    _other => return Err(invalid("expected from state")),
                };
                let to = match &values[2] {
                    LateValue::Id(id) => StateId::new(id.as_str().trim_start_matches("state/")),
                    _other => return Err(invalid("expected to state")),
                };
                let mut transition = TransitionDef::new(event, from, to);
                if let Some(value) = values.get(3) {
                    transition.priority = as_u32(value)? as i32;
                }
                machine = machine.with_transition(transition);
                state_machine = Some(machine);
            }
            other => return Err(invalid(format!("unsupported entry field `{other}`"))),
        }
    }
    parser.eat("}")?;

    if let Some(def) = action {
        entry = entry.with_action_def(def.clone());
        return Ok((id, def, entry));
    }
    if let Some(machine) = state_machine {
        entry = entry.with_state_machine_def(machine);
    }
    if let Some(mut def) = effect {
        def.required_capabilities
            .extend(entry.requirements.iter().cloned());
        entry = entry.with_effect_def(def);
    }
    if let Some(def) = prefab {
        entry = entry.with_prefab_def(def);
    }
    if let Some(def) = model {
        entry = entry.with_model_def(def);
    }
    if let Some(def) = inventory {
        entry = entry.with_inventory_def(def);
    }
    if let Some(def) = text_channel {
        entry = entry.with_text_channel_def(def);
    }
    let default_action = ActionDef::new(id.clone());
    Ok((id, default_action, entry))
}

/// Lower a Loom format fragment into existing library primitives.
pub fn lower_late(source: &str) -> LibraryResult<LateDocument> {
    let mut parser = Parser::new(lex(source)?);
    let mut document = LateDocument::default();

    while let Some(token) = parser.peek() {
        if token == "capabilities" {
            parser.next()?;
            parser.eat(":=")?;
            document.library.capabilities = capabilities_from_value(&parse_value(&mut parser)?)?;
        } else if token.starts_with('α') {
            let name = strip_symbol(&parser.next()?, 'α')?.to_owned();
            parser.eat(":=")?;
            document.cells.insert(name, parse_value(&mut parser)?);
        } else if token.starts_with('π') {
            let primitive = parse_primitive(&mut parser)?;
            document
                .primitives
                .insert(primitive.name.clone(), primitive);
        } else if token.starts_with('λ') {
            let (id, action, entry) = parse_entry(&mut parser, &document.primitives)?;
            document.actions.insert(id.clone(), action);
            document.library.entries.push(entry);
        } else {
            return Err(invalid(format!("unexpected late token `{token}`")));
        }
    }

    Ok(document)
}
