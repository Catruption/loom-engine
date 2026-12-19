//! Local text consumer for the opt-in library runtime.
//!
//! This is a view and an input adapter. It never owns message semantics: it
//! queues a line through `LibraryRuntime`, and the library commits it on a
//! simulation tick. No channel, command, or message ID is hardcoded here.

use crate::library_runtime::{LibraryRuntime, LibraryTrace};
use macroquad::prelude::{
    draw_rectangle, draw_text, get_char_pressed, is_key_pressed, measure_text, screen_height,
    screen_width, Color, KeyCode,
};
use prim_core::Entity;
use prim_library::LibraryId;

const SENDER: &str = "principal/local";
const MAX_TRANSCRIPT_LINES: usize = 8;
const FONT_SIZE: u16 = 16;
const LINE_HEIGHT: f32 = 18.0;

pub struct TextConsole {
    active: bool,
    buffer: String,
    error: Option<String>,
    sender: LibraryId,
}

impl TextConsole {
    pub fn new() -> Self {
        Self {
            active: false,
            buffer: String::new(),
            error: None,
            sender: LibraryId::new(SENDER),
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    /// Handle one frame of text input. `open_message` and `open_command` are
    /// one-frame presses from the physical bindings; the console itself only
    /// decides what the entered line means.
    pub fn update(
        &mut self,
        open_message: bool,
        open_command: bool,
        runtime: &mut LibraryRuntime,
        owner: Entity,
    ) {
        if !self.active {
            if !runtime.has_text_channel(owner) {
                return;
            }
            if open_message {
                self.open(false);
            } else if open_command {
                self.open(true);
            } else {
                return;
            }
            // The same physical press that opened the console may have queued a
            // character. Do not insert it into the empty buffer.
            while get_char_pressed().is_some() {}
            return;
        }

        if is_key_pressed(KeyCode::Escape) {
            self.close();
            return;
        }
        if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
            self.submit(runtime, owner);
            return;
        }
        if is_key_pressed(KeyCode::Backspace) {
            self.buffer.pop();
            self.error = None;
        }
        while let Some(character) = get_char_pressed() {
            if !character.is_control() {
                self.buffer.push(character);
                self.error = None;
            }
        }
    }

    fn open(&mut self, command: bool) {
        self.active = true;
        self.error = None;
        self.buffer.clear();
        if command {
            self.buffer.push('/');
        }
    }

    fn close(&mut self) {
        self.active = false;
        self.buffer.clear();
        self.error = None;
    }

    fn submit(&mut self, runtime: &mut LibraryRuntime, owner: Entity) {
        let text = self.buffer.trim().to_owned();
        if text.is_empty() {
            self.close();
            return;
        }
        if !runtime.has_text_channel(owner) {
            self.error = Some("no text channel configured".to_owned());
            return;
        }
        match runtime.queue_text(owner, &self.sender, &text) {
            Ok(_) => self.close(),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    /// Draw the local view. A fresh channel with no records and no active input
    /// draws nothing, so the harness stays quiet until the user opens it.
    pub fn draw(&self, trace: Option<&LibraryTrace>) {
        let text = trace.and_then(|trace| trace.text.as_ref());
        let has_runtime_text = text
            .map(|text| {
                !text.transcript.is_empty() || !text.commands.is_empty() || !text.rejected.is_empty()
            })
            .unwrap_or(false);
        if !self.active && !has_runtime_text {
            return;
        }

        let mut lines: Vec<(String, Color)> = Vec::new();
        let channel = text
            .map(|text| text.channel.as_str().to_owned())
            .unwrap_or_else(|| "text".to_owned());
        lines.push((
            format!("text {channel}  T chat  / command  Enter send  Esc cancel"),
            Color::new(0.82, 0.86, 0.92, 1.0),
        ));

        if let Some(text) = text {
            let start = text.transcript.len().saturating_sub(MAX_TRANSCRIPT_LINES);
            if start > 0 {
                lines.push((
                    format!("  ... {start} older"),
                    Color::new(0.55, 0.58, 0.62, 1.0),
                ));
            }
            for message in &text.transcript[start..] {
                lines.push((
                    format!(
                        "{} {}: {}",
                        if message.changed { "*" } else { " " },
                        message.sender.as_str(),
                        message.body
                    ),
                    if message.changed {
                        Color::new(0.95, 0.86, 0.55, 1.0)
                    } else {
                        Color::new(0.86, 0.88, 0.90, 1.0)
                    },
                ));
            }
            for command in &text.commands {
                lines.push((
                    format!("  {} -> {}", command.text, command.event.as_str()),
                    Color::new(0.58, 0.90, 0.66, 1.0),
                ));
            }
            for rejection in &text.rejected {
                lines.push((
                    format!(
                        "  {} denied: {} requires {}",
                        rejection.text,
                        rejection.command.as_str(),
                        rejection.capability.as_str()
                    ),
                    Color::new(0.95, 0.52, 0.48, 1.0),
                ));
            }
        }
        if self.active {
            lines.push((
                format!("> {}_", self.buffer),
                Color::new(0.98, 0.90, 0.55, 1.0),
            ));
        }
        if let Some(error) = &self.error {
            lines.push((
                format!("  {error}"),
                Color::new(0.95, 0.52, 0.48, 1.0),
            ));
        }

        let max_width = (screen_width() - 28.0).min(900.0);
        let panel_height = lines.len() as f32 * LINE_HEIGHT + 10.0;
        let top = (screen_height() - 40.0 - panel_height).max(8.0);
        draw_rectangle(
            8.0,
            top,
            max_width + 12.0,
            panel_height,
            Color::new(0.0, 0.0, 0.0, 0.74),
        );
        for (index, (line, color)) in lines.iter().enumerate() {
            let line = fit_text(line, max_width, FONT_SIZE);
            draw_text(
                &line,
                14.0,
                top + 20.0 + index as f32 * LINE_HEIGHT,
                FONT_SIZE as f32,
                *color,
            );
        }
    }
}

fn fit_text(text: &str, max_width: f32, font_size: u16) -> String {
    if measure_text(text, None, font_size, 1.0).width <= max_width {
        return text.to_owned();
    }
    let mut fitted = String::new();
    for character in text.chars() {
        let mut candidate = fitted.clone();
        candidate.push(character);
        if measure_text(&candidate, None, font_size, 1.0).width > max_width {
            break;
        }
        fitted.push(character);
    }
    fitted.push_str("...");
    fitted
}
