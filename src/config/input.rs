//! Input devices: the keyboard (`[keyboard]`, its keymap checked with xkbcommon) and pointers (`[input]`).

use serde::Deserialize;
use smithay::input::keyboard::xkb;

use super::{need, or_example};

/// `[keyboard]`: passed to xkbcommon, plus key repeat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardConfig {
    /// Empty when unset (the layout, variant and model depend on the
    /// machine): xkbcommon's defaults (and `XKB_DEFAULT_*`).
    pub layout: String,
    pub variant: String,
    pub model: String,
    pub options: Option<String>,
    /// Milliseconds before a held key repeats.
    pub repeat_delay: i32,
    /// Repeats per second.
    pub repeat_rate: i32,
    /// Num Lock on at startup, and with each new keymap (a reload that
    /// changes `[keyboard]`): xkb starts every keymap with it off.
    pub numlock: bool,
}

/// `[keyboard]` as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(super) struct KeyboardFile {
    pub(super) layout: Option<String>,
    pub(super) variant: Option<String>,
    pub(super) model: Option<String>,
    pub(super) options: Option<String>,
    pub(super) repeat_delay: Option<i32>,
    pub(super) repeat_rate: Option<i32>,
    pub(super) numlock: Option<bool>,
}

impl KeyboardFile {
    pub(super) fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            KeyboardFile {
                layout,
                variant,
                model,
                options,
                repeat_delay,
                repeat_rate,
                numlock
            }
        )
    }

    pub(super) fn validate(self) -> Result<KeyboardConfig, String> {
        // xkbcommon panics on a name with a NUL in it ("\u0000").
        for (key, value) in [
            ("layout", &self.layout),
            ("variant", &self.variant),
            ("model", &self.model),
            ("options", &self.options),
        ] {
            if value.as_deref().is_some_and(|v| v.contains('\0')) {
                return Err(format!("keyboard.{key} has a NUL character in it"));
            }
        }
        Ok(KeyboardConfig {
            layout: self.layout.unwrap_or_default(),
            variant: self.variant.unwrap_or_default(),
            model: self.model.unwrap_or_default(),
            options: self.options,
            repeat_delay: need(self.repeat_delay, "keyboard.repeat-delay")?,
            repeat_rate: need(self.repeat_rate, "keyboard.repeat-rate")?,
            numlock: need(self.numlock, "keyboard.numlock")?,
        })
    }
}

/// The keymap `[keyboard]` asks for, for messages: `layout "en"`, with the
/// variant, model and options when set.
pub fn keymap_description(kb: &KeyboardConfig) -> String {
    let mut parts = vec![format!("layout \"{}\"", kb.layout)];
    if !kb.variant.is_empty() {
        parts.push(format!("variant \"{}\"", kb.variant));
    }
    if !kb.model.is_empty() {
        parts.push(format!("model \"{}\"", kb.model));
    }
    if let Some(options) = kb.options.as_ref().filter(|o| !o.is_empty()) {
        parts.push(format!("options \"{options}\""));
    }
    parts.join(", ")
}

/// Whether xkbcommon can build the keymap `[keyboard]` asks for (empty
/// fields fall back to its defaults and `XKB_DEFAULT_*`, as when pila
/// starts). The file can't tell a misspelt layout; this can.
pub fn check_keymap(kb: &KeyboardConfig) -> Result<(), String> {
    let mut context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    // The message below says what's wrong; xkbcommon's own lines (include
    // paths searched, ...) only when asked for (XKB_LOG_LEVEL).
    if std::env::var_os("XKB_LOG_LEVEL").is_none() {
        context.set_log_level(xkb::LogLevel::Critical);
    }
    xkb::Keymap::new_from_names(
        &context,
        "",
        &kb.model,
        &kb.layout,
        &kb.variant,
        kb.options.clone(),
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )
    .map(|_| ())
    .ok_or_else(|| {
        format!(
            "[keyboard]: {}: xkbcommon can't build that keymap",
            keymap_description(kb)
        )
    })
}

/// Pointer acceleration (`accel-profile`): libinput's adaptive curve, or a
/// constant factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccelProfile {
    Adaptive,
    Flat,
}

/// How a clickpad decides which button a click is (`click-method`): by
/// where it's pressed, or by how many fingers are down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClickMethod {
    ButtonAreas,
    Clickfinger,
}

/// `[input.touchpad]` / `[input.mouse]`: libinput settings for one kind of
/// device, on a TTY (nested, the host handles input). `None` leaves
/// libinput's default; options a device doesn't support are skipped.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct PointerConfig {
    /// Tap to click (touchpads; on in `EXAMPLE`).
    pub tap: Option<bool>,
    pub natural_scroll: Option<bool>,
    /// -1 (slowest) to 1 (fastest).
    pub accel_speed: Option<f64>,
    pub accel_profile: Option<AccelProfile>,
    /// Ignore the touchpad briefly while typing.
    pub disable_while_typing: Option<bool>,
    pub click_method: Option<ClickMethod>,
    /// Pressing left and right together is a middle click.
    pub middle_emulation: Option<bool>,
}

impl PointerConfig {
    pub(super) fn or_example(self, example: Self) -> Self {
        or_example!(
            self,
            example,
            PointerConfig {
                tap,
                natural_scroll,
                accel_speed,
                accel_profile,
                disable_while_typing,
                click_method,
                middle_emulation
            }
        )
    }

    pub(super) fn validate(self, section: &str) -> Result<Self, String> {
        if let Some(speed) = self.accel_speed {
            if !(-1.0..=1.0).contains(&speed) {
                return Err(format!(
                    "[input.{section}] accel-speed {speed} is outside -1..1"
                ));
            }
        }
        Ok(self)
    }
}

/// `[input]`.
#[derive(Debug, Clone, PartialEq)]
pub struct InputConfig {
    pub touchpad: PointerConfig,
    pub mouse: PointerConfig,
    /// The least time between two runs of a mouse wheel binding, in
    /// milliseconds: the notches of a quick turn inside it are dropped
    /// (`input.rs::wheel_bindings`). 0 runs one a notch.
    pub wheel_binding_cooldown: u32,
}

/// The longest `wheel-binding-cooldown`, in milliseconds.
pub(super) const MAX_WHEEL_BINDING_COOLDOWN: u32 = 1000;

/// `[input]` as written: unset ones are `EXAMPLE`'s.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct InputFile {
    pub(super) touchpad: Option<PointerConfig>,
    pub(super) mouse: Option<PointerConfig>,
    #[serde(rename = "wheel-binding-cooldown")]
    pub(super) wheel_binding_cooldown: Option<u32>,
}
