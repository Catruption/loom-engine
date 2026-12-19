use crate::error::{LibraryError, LibraryResult};
use crate::ids::{ConfigPath, LibraryId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type ConfigKey = ConfigPath;
pub type ConfigMap = BTreeMap<ConfigPath, ConfigValue>;

pub const CONFIG_INSTANCE_OVERRIDES: &str = "instance/overrides";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ConfigValue {
    Bool(bool),
    I64(i64),
    F64(f64),
    Text(String),
    Id(LibraryId),
}

impl ConfigValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::I64(_) => "i64",
            Self::F64(_) => "f64",
            Self::Text(_) => "text",
            Self::Id(_) => "id",
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::I64(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::F64(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_id(&self) -> Option<&LibraryId> {
        match self {
            Self::Id(value) => Some(value),
            _ => None,
        }
    }
}

impl From<bool> for ConfigValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for ConfigValue {
    fn from(value: i64) -> Self {
        Self::I64(value)
    }
}

impl From<f64> for ConfigValue {
    fn from(value: f64) -> Self {
        Self::F64(value)
    }
}

impl From<&str> for ConfigValue {
    fn from(value: &str) -> Self {
        Self::Text(value.into())
    }
}

impl From<String> for ConfigValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<LibraryId> for ConfigValue {
    fn from(value: LibraryId) -> Self {
        Self::Id(value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigLayer {
    pub source: LibraryId,
    pub values: ConfigMap,
}

impl ConfigLayer {
    pub fn new(source: impl Into<LibraryId>, values: ConfigMap) -> Self {
        Self { source: source.into(), values }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedConfig {
    values: ConfigMap,
    provenance: BTreeMap<ConfigPath, LibraryId>,
}

impl ResolvedConfig {
    pub fn resolve(layers: &[ConfigLayer]) -> Self {
        let mut resolved = Self::default();
        for layer in layers {
            resolved = resolved.overlay(layer);
        }
        resolved
    }

    pub fn overlay(mut self, layer: &ConfigLayer) -> Self {
        for (path, value) in &layer.values {
            self.values.insert(path.clone(), value.clone());
            self.provenance.insert(path.clone(), layer.source.clone());
        }
        self
    }

    pub fn get(&self, path: &ConfigPath) -> Option<&ConfigValue> {
        self.values.get(path)
    }

    pub fn bool(&self, path: &str) -> LibraryResult<Option<bool>> {
        let path = ConfigPath::new(path);
        match self.get(&path) {
            None => Ok(None),
            Some(ConfigValue::Bool(value)) => Ok(Some(*value)),
            Some(value) => Err(Self::mismatch(path, "bool", value)),
        }
    }

    pub fn i64(&self, path: &str) -> LibraryResult<Option<i64>> {
        let path = ConfigPath::new(path);
        match self.get(&path) {
            None => Ok(None),
            Some(ConfigValue::I64(value)) => Ok(Some(*value)),
            Some(value) => Err(Self::mismatch(path, "i64", value)),
        }
    }

    pub fn f64(&self, path: &str) -> LibraryResult<Option<f64>> {
        let path = ConfigPath::new(path);
        match self.get(&path) {
            None => Ok(None),
            Some(ConfigValue::F64(value)) => Ok(Some(*value)),
            Some(value) => Err(Self::mismatch(path, "f64", value)),
        }
    }

    pub fn text(&self, path: &str) -> LibraryResult<Option<&str>> {
        let path = ConfigPath::new(path);
        match self.get(&path) {
            None => Ok(None),
            Some(ConfigValue::Text(value)) => Ok(Some(value.as_str())),
            Some(value) => Err(Self::mismatch(path, "text", value)),
        }
    }

    pub fn id(&self, path: &str) -> LibraryResult<Option<&LibraryId>> {
        let path = ConfigPath::new(path);
        match self.get(&path) {
            None => Ok(None),
            Some(ConfigValue::Id(value)) => Ok(Some(value)),
            Some(value) => Err(Self::mismatch(path, "id", value)),
        }
    }

    pub fn provenance(&self, path: &str) -> Option<&LibraryId> {
        self.provenance.get(&ConfigPath::new(path))
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&ConfigPath, &ConfigValue)> {
        self.values.iter()
    }

    fn mismatch(path: ConfigPath, expected: &'static str, found: &ConfigValue) -> LibraryError {
        LibraryError::ConfigTypeMismatch { path, expected, found: found.type_name() }
    }
}
