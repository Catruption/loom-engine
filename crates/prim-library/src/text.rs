//! Generic text channels, ordered messages, and command dispatch.
//!
//! Text is library data, not an engine kind. A channel definition names stable
//! IDs, retention limits, and generic commands. Runtime state is private:
//! callers queue a message or command text, and one simulation tick commits
//! ordered records and command events. Chat, terminal output, dialogue, and
//! authored object text are adapters over this substrate, not separate engine
//! ontologies.

use crate::config::{ConfigLayer, ConfigMap, ResolvedConfig};
use crate::error::{LibraryError, LibraryResult};
use crate::ids::{Capability, ConfigPath, EventId, LibraryId};
use prim_core::Tick;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

/// Generic message tags. Consumers may define their own stable tags.
pub const TAG_USER: &str = "text/tag/user";
pub const TAG_SYSTEM: &str = "text/tag/system";
pub const TAG_COMMAND: &str = "text/tag/command";
pub const TAG_DIALOGUE: &str = "text/tag/dialogue";
pub const TAG_OBJECT: &str = "text/tag/object";

fn default_capacity() -> usize {
    256
}

fn default_max_text_bytes() -> usize {
    4096
}

/// One command shape. Commands are declarations, not executable code: a
/// committed command emits `event` and the caller decides what it means.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextCommandDef {
    pub id: LibraryId,
    /// Exact names and aliases. Matching normalizes case and one leading `/`.
    pub names: Vec<String>,
    pub event: EventId,
    #[serde(default)]
    pub requires: BTreeSet<Capability>,
}

impl TextCommandDef {
    pub fn new(id: impl Into<LibraryId>, event: impl Into<EventId>) -> Self {
        Self {
            id: id.into(),
            names: Vec::new(),
            event: event.into(),
            requires: BTreeSet::new(),
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.names.push(name.into());
        self
    }

    pub fn requires(mut self, capability: impl Into<Capability>) -> Self {
        self.requires.insert(capability.into());
        self
    }
}

/// Stable channel policy. The runtime instance owns the mutable transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextChannelDef {
    pub id: LibraryId,
    #[serde(default = "default_capacity")]
    pub capacity: usize,
    #[serde(default = "default_max_text_bytes")]
    pub max_text_bytes: usize,
    #[serde(default)]
    pub commands: Vec<TextCommandDef>,
}

impl TextChannelDef {
    pub fn new(id: impl Into<LibraryId>) -> Self {
        Self {
            id: id.into(),
            capacity: default_capacity(),
            max_text_bytes: default_max_text_bytes(),
            commands: Vec::new(),
        }
    }

    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity;
        self
    }

    pub fn with_max_text_bytes(mut self, max_text_bytes: usize) -> Self {
        self.max_text_bytes = max_text_bytes;
        self
    }

    pub fn with_command(mut self, command: TextCommandDef) -> Self {
        self.commands.push(command);
        self
    }

    pub fn validate(&self) -> LibraryResult<()> {
        if self.capacity == 0 {
            return Err(LibraryError::InvalidDocument(format!(
                "text channel {} capacity must be at least 1",
                self.id
            )));
        }
        if self.max_text_bytes == 0 {
            return Err(LibraryError::InvalidDocument(format!(
                "text channel {} max_text_bytes must be at least 1",
                self.id
            )));
        }

        let mut command_ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for command in &self.commands {
            if !command_ids.insert(command.id.clone()) {
                return Err(LibraryError::InvalidDocument(format!(
                    "text channel {} declares command {} more than once",
                    self.id, command.id
                )));
            }
            if command.event.as_str().is_empty() {
                return Err(LibraryError::InvalidTextCommand {
                    command: command.id.clone(),
                    reason: "command event is empty",
                });
            }
            if command.names.is_empty() {
                return Err(LibraryError::InvalidTextCommand {
                    command: command.id.clone(),
                    reason: "command has no names",
                });
            }
            for name in &command.names {
                if name.chars().any(char::is_whitespace) {
                    return Err(LibraryError::InvalidTextCommand {
                        command: command.id.clone(),
                        reason: "command names may not contain whitespace",
                    });
                }
                let normalized = normalize_command_name(name);
                if normalized.is_empty() {
                    return Err(LibraryError::InvalidTextCommand {
                        command: command.id.clone(),
                        reason: "command name is empty",
                    });
                }
                if !names.insert(normalized) {
                    return Err(LibraryError::DuplicateTextCommand {
                        channel: self.id.clone(),
                        command: name.clone(),
                    });
                }
            }
        }
        Ok(())
    }
}

fn normalize_command_name(name: &str) -> String {
    let name = name.trim();
    name.strip_prefix('/').unwrap_or(name).to_ascii_lowercase()
}

/// Resolved, immutable channel definition returned by a registry handle.
#[derive(Clone, Debug)]
pub struct LoadedTextChannel {
    pub id: LibraryId,
    pub config: ResolvedConfig,
    pub definition: Arc<TextChannelDef>,
    pub requirements: BTreeSet<Capability>,
    command_index: BTreeMap<String, Arc<TextCommandDef>>,
}

impl LoadedTextChannel {
    pub(crate) fn from_parts(
        id: LibraryId,
        config: ResolvedConfig,
        definition: Arc<TextChannelDef>,
        requirements: BTreeSet<Capability>,
    ) -> LibraryResult<Self> {
        definition.validate()?;
        let mut command_index = BTreeMap::new();
        for command in &definition.commands {
            let command = Arc::new(command.clone());
            for name in &command.names {
                command_index.insert(normalize_command_name(name), command.clone());
            }
        }
        Ok(Self {
            id,
            config,
            definition,
            requirements,
            command_index,
        })
    }

    pub fn instantiate(self) -> LibraryResult<TextRuntime> {
        TextRuntime::new(Arc::new(self))
    }

    pub fn instantiate_shared(self: Arc<Self>) -> LibraryResult<TextRuntime> {
        TextRuntime::new(self)
    }

    pub fn command(&self, name: &str) -> Option<&Arc<TextCommandDef>> {
        self.command_index.get(&normalize_command_name(name))
    }

    pub fn commands(&self) -> impl Iterator<Item = &TextCommandDef> {
        self.definition.commands.iter()
    }
}

/// Stable identity of a committed message within one channel instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TextMessageId(pub u64);

/// One committed text record. Formatting is intentionally plain text; a styled
/// text document belongs to a presentation adapter, not to message delivery.
#[derive(Clone, Debug, PartialEq)]
pub struct TextMessage {
    pub id: TextMessageId,
    pub channel: LibraryId,
    pub sender: LibraryId,
    pub tick: Tick,
    pub body: String,
    pub tags: BTreeSet<LibraryId>,
}

impl TextMessage {
    pub fn has_tag(&self, tag: &LibraryId) -> bool {
        self.tags.contains(tag)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum PendingTextRequest {
    Message {
        sender: LibraryId,
        body: String,
        tags: BTreeSet<LibraryId>,
    },
    Command {
        sender: LibraryId,
        text: String,
        command: Arc<TextCommandDef>,
        args: Vec<String>,
    },
}

/// Per-holder authoritative text state. Definitions stay shared.
pub struct TextRuntime {
    definition: Arc<LoadedTextChannel>,
    next_message_id: u64,
    messages: VecDeque<TextMessage>,
    pending: VecDeque<PendingTextRequest>,
}

impl TextRuntime {
    pub fn new(definition: Arc<LoadedTextChannel>) -> LibraryResult<Self> {
        Ok(Self {
            definition,
            next_message_id: 1,
            messages: VecDeque::new(),
            pending: VecDeque::new(),
        })
    }

    pub fn definition(&self) -> &LoadedTextChannel {
        &self.definition
    }

    pub fn definition_id(&self) -> &LibraryId {
        &self.definition.id
    }

    pub fn config(&self) -> &ResolvedConfig {
        &self.definition.config
    }

    pub fn command(&self, name: &str) -> Option<&Arc<TextCommandDef>> {
        self.definition.command(name)
    }

    pub fn commands(&self) -> impl Iterator<Item = &TextCommandDef> {
        self.definition.commands()
    }

    pub fn capacity(&self) -> usize {
        self.definition.definition.capacity
    }

    pub fn max_text_bytes(&self) -> usize {
        self.definition.definition.max_text_bytes
    }

    /// Retained transcript, oldest first. The returned view is read-only.
    pub fn messages(&self) -> &VecDeque<TextMessage> {
        &self.messages
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Queue one plain message. It is not visible in the transcript until the
    /// next `step` commits it.
    pub fn queue_message(
        &mut self,
        sender: &LibraryId,
        body: &str,
        tags: &[LibraryId],
    ) -> LibraryResult<()> {
        let body = self.validate_text(body)?;
        let tags = tags.iter().cloned().collect();
        self.pending.push_back(PendingTextRequest::Message {
            sender: sender.clone(),
            body,
            tags,
        });
        Ok(())
    }

    /// Queue command text. The first token selects an authored command; one
    /// leading `/` is accepted so chat-style commands and terminal commands use
    /// the same path. Arguments are preserved as whitespace-separated tokens.
    pub fn queue_command(&mut self, sender: &LibraryId, text: &str) -> LibraryResult<()> {
        let text = self.validate_text(text)?;
        let mut parts = text.split_whitespace();
        let head = parts.next().expect("validated text is non-empty");
        let command = self
            .definition
            .command(head)
            .cloned()
            .ok_or_else(|| LibraryError::UnknownTextCommand {
                channel: self.definition.id.clone(),
                command: head.to_owned(),
            })?;
        let args = parts.map(str::to_owned).collect();
        self.pending.push_back(PendingTextRequest::Command {
            sender: sender.clone(),
            text,
            command,
            args,
        });
        Ok(())
    }

    /// Commit queued requests in submission order. Command capability guards
    /// are checked here, immediately before dispatch, not when text was queued.
    pub fn step(&mut self, tick: Tick, capabilities: &BTreeSet<Capability>) -> TextStep {
        let mut result = TextStep {
            tick,
            ..TextStep::default()
        };
        let pending = std::mem::take(&mut self.pending);

        for request in pending {
            match request {
                PendingTextRequest::Message { sender, body, tags } => {
                    let message = self.commit_message(sender, body, tags, tick);
                    result.committed.push(message);
                }
                PendingTextRequest::Command {
                    sender,
                    text,
                    command,
                    args,
                } => {
                    if let Some(capability) = command
                        .requires
                        .iter()
                        .find(|capability| !capabilities.contains(*capability))
                    {
                        result.rejected.push(TextRejection {
                            sender,
                            text,
                            reason: TextRejectionReason::MissingCapability {
                                command: command.id.clone(),
                                capability: capability.clone(),
                            },
                        });
                    } else {
                        result.commands.push(TextCommandDispatch {
                            command: command.id.clone(),
                            event: command.event.clone(),
                            sender,
                            tick,
                            text,
                            args,
                        });
                    }
                }
            }
        }

        result
    }

    fn validate_text(&self, text: &str) -> LibraryResult<String> {
        let text = text.trim();
        if text.is_empty() {
            return Err(LibraryError::EmptyText {
                channel: self.definition.id.clone(),
            });
        }
        if text.len() > self.definition.definition.max_text_bytes {
            return Err(LibraryError::TextTooLong {
                channel: self.definition.id.clone(),
                bytes: text.len(),
                max: self.definition.definition.max_text_bytes,
            });
        }
        Ok(text.to_owned())
    }

    fn commit_message(
        &mut self,
        sender: LibraryId,
        body: String,
        tags: BTreeSet<LibraryId>,
        tick: Tick,
    ) -> TextMessage {
        let message = TextMessage {
            id: TextMessageId(self.next_message_id),
            channel: self.definition.id.clone(),
            sender,
            tick,
            body,
            tags,
        };
        self.next_message_id = self.next_message_id.saturating_add(1);
        self.messages.push_back(message.clone());
        while self.messages.len() > self.definition.definition.capacity {
            self.messages.pop_front();
        }
        message
    }
}

/// One command output emitted by a committed tick. The event is data; the
/// caller decides whether it drives a state machine, effect, or text reply.
#[derive(Clone, Debug, PartialEq)]
pub struct TextCommandDispatch {
    pub command: LibraryId,
    pub event: EventId,
    pub sender: LibraryId,
    pub tick: Tick,
    pub text: String,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextRejectionReason {
    MissingCapability {
        command: LibraryId,
        capability: Capability,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextRejection {
    pub sender: LibraryId,
    pub text: String,
    pub reason: TextRejectionReason,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextStep {
    pub tick: Tick,
    pub committed: Vec<TextMessage>,
    pub commands: Vec<TextCommandDispatch>,
    pub rejected: Vec<TextRejection>,
}

/// Resolve a text channel's config with the same layers and provenance as
/// classes and inventories.
pub(crate) fn resolve_text_config(
    entry_id: &LibraryId,
    entry_defaults: &ConfigMap,
    references: &BTreeMap<ConfigPath, LibraryId>,
    profiles: &[LibraryId],
    handle: &crate::RegistryHandle,
    registry: &crate::FrameworkRegistry,
) -> LibraryResult<ResolvedConfig> {
    let mut layers = vec![ConfigLayer::new(entry_id.clone(), entry_defaults.clone())];
    for (key, target) in references {
        let target_entry = registry.entry(target)?;
        if target_entry.kind == crate::RegistryKind::Config {
            let _ = key;
            layers.push(ConfigLayer::new(
                target.clone(),
                target_entry.config_defaults.clone(),
            ));
        }
    }
    layers.extend(handle.layers().iter().cloned());
    for profile in profiles {
        let profile_entry = registry.entry(profile)?;
        if profile_entry.kind != crate::RegistryKind::Config {
            return Err(LibraryError::WrongKind {
                id: profile.clone(),
                expected: crate::RegistryKind::Config.as_str(),
                found: profile_entry.kind.as_str(),
            });
        }
        layers.push(ConfigLayer::new(
            profile.clone(),
            profile_entry.config_defaults.clone(),
        ));
    }
    layers.push(ConfigLayer::new(
        LibraryId::new(crate::CONFIG_INSTANCE_OVERRIDES),
        handle.overrides().clone(),
    ));
    Ok(ResolvedConfig::resolve(&layers))
}
