//! What display tools set (wlr-output-management, `Outputs::overrides`),
//! kept for each set of monitors connected: plugged into the dock again, or
//! after a restart, the monitors come back as the user arranged them for
//! that set, and the laptop alone as it was alone. A set nothing was saved
//! for keeps what's set (the config file, and what a tool set meanwhile).
//!
//! In `$XDG_STATE_HOME/pila/outputs.json` (`state_file`), under
//! `monitor-sets`: each set's key (`Pila::monitor_set_key`) and its outputs'
//! settings as `[[output]]` sections would have them (`OutputFile`), read
//! back as the config file's are. Read once, at startup; written on its
//! thread after each change; by the pila that saves sessions alone
//! (`Pila::load_saved_outputs`), so not by a nested one or a second one on
//! a TTY, which keep it in memory. Editing a monitor's `[[output]]` section drops
//! what a tool set for it, saved too (`config_reload.rs`).

use std::collections::HashMap;

use tracing::{info, warn};

use crate::{
    config::{OutputConfig, OutputFile},
    state::Pila,
};

const FILE: &str = "outputs.json";
const KEY: &str = "monitor-sets";

/// Each monitor set's outputs' settings, by output name.
pub type Saved = HashMap<String, HashMap<String, OutputConfig>>;

/// The settings saved, checked as the config file's are: a set with a
/// section that isn't valid is left out. Reads a file: at startup only.
fn read() -> Saved {
    let file: HashMap<String, HashMap<String, OutputFile>> =
        crate::state_file::read_keyed(FILE, KEY, "saved monitor settings");
    file.into_iter()
        .filter_map(|(set, outputs)| {
            let outputs = outputs
                .into_iter()
                .map(|(name, section)| Ok((name, section.validate()?)))
                .collect::<Result<HashMap<_, _>, String>>();
            match outputs {
                Ok(outputs) => Some((set, outputs)),
                Err(err) => {
                    warn!(set, err, "saved monitor settings left out");
                    None
                }
            }
        })
        .collect()
}

impl Pila {
    /// Read what's saved, and save from now on, if this pila keeps the
    /// state directory (`SessionManagement::saves`: not a second pila on a
    /// TTY, nor a nested one, which never calls this). Before the outputs
    /// are set up: at startup only.
    pub fn load_saved_outputs(&mut self) {
        if !self.session_management.saves() {
            return;
        }
        self.outputs.saved = read();
        self.outputs.save_outputs = true;
    }

    /// The monitors connected, enabled or not, as a key: each output's name
    /// and the monitor on it (make, model, serial), in order.
    fn monitor_set_key(&self) -> String {
        let mut monitors: Vec<String> = self
            .output_heads()
            .iter()
            .map(|head| {
                let serial = head.serial.as_deref().unwrap_or("");
                format!("{} {} {} {serial}", head.name, head.make, head.model)
                    .trim_end()
                    .to_string()
            })
            .collect();
        monitors.sort();
        monitors.join("; ")
    }

    /// The monitors connected changed (`refresh_output_heads`): the
    /// settings saved for the new set, if any, replace what tools set.
    /// Whether they did: the outputs are to be set up again.
    pub(crate) fn monitor_set_changed(&mut self) -> bool {
        let key = self.monitor_set_key();
        if self.outputs.monitor_set.as_ref() == Some(&key) {
            return false;
        }
        let Some(saved) = self.outputs.saved.get(&key) else {
            self.outputs.monitor_set = Some(key);
            return false;
        };
        let changed = *saved != self.outputs.overrides;
        if changed {
            info!(monitors = key, "monitor settings saved for these monitors");
            self.outputs.overrides = saved.clone();
        }
        self.outputs.monitor_set = Some(key);
        changed
    }

    /// Keep what tools set for the monitors connected now, after a
    /// configuration was applied.
    pub(crate) fn save_output_overrides(&mut self) {
        let key = self.monitor_set_key();
        let names: Vec<String> = self.output_heads().into_iter().map(|h| h.name).collect();
        let set: HashMap<String, OutputConfig> = self
            .outputs
            .overrides
            .iter()
            .filter(|(name, _)| names.contains(name))
            .map(|(name, config)| (name.clone(), config.clone()))
            .collect();
        self.outputs.monitor_set = Some(key.clone());
        self.outputs.saved.insert(key, set);
        self.write_saved_outputs();
    }

    /// Drop what tools set for the outputs `edited` says, from every set
    /// (their `[[output]]` sections were edited).
    pub(crate) fn forget_saved_outputs(&mut self, edited: impl Fn(&str) -> bool) {
        let mut changed = false;
        for set in self.outputs.saved.values_mut() {
            let before = set.len();
            set.retain(|name, _| !edited(name));
            changed |= set.len() != before;
        }
        self.outputs.saved.retain(|_, set| !set.is_empty());
        if changed {
            self.write_saved_outputs();
        }
    }

    fn write_saved_outputs(&self) {
        if !self.outputs.save_outputs {
            return;
        }
        let file: HashMap<String, HashMap<String, OutputFile>> = self
            .outputs
            .saved
            .iter()
            .map(|(set, outputs)| {
                let outputs = outputs
                    .iter()
                    .map(|(name, config)| (name.clone(), OutputFile::from(config)))
                    .collect();
                (set.clone(), outputs)
            })
            .collect();
        crate::state_file::save_keyed(FILE, KEY, "monitor settings", file);
    }
}
