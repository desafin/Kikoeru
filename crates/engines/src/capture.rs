//! What the live capture engines share: their settings, and the list of
//! devices they offer. PipeWire on Linux and WASAPI on Windows are both
//! reached as the `system` engine, so they take the same settings.

use std::collections::BTreeMap;

use kikoeru_core::audio::{AudioChoice, AudioKind};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Params {
    /// What to listen to.
    #[serde(default)]
    pub capture: Capture,
    /// The engine's name for the device: a PipeWire node name or serial, a
    /// WASAPI endpoint id. Unset or empty: the system default device,
    /// whichever that is when capture starts.
    target: Option<String>,
}

impl Params {
    pub fn target(&self) -> Option<&str> {
        self.target.as_deref().filter(|target| !target.is_empty())
    }
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Capture {
    /// What an output device is playing.
    #[default]
    Output,
    /// A microphone or other input device.
    Input,
}

/// The audio devices of the system, as (the engine's name for the device,
/// name for people).
#[derive(Default)]
pub(crate) struct Devices {
    pub outputs: Vec<(String, String)>,
    pub inputs: Vec<(String, String)>,
    /// The engine's names for the system defaults.
    pub default_output: Option<String>,
    pub default_input: Option<String>,
}

impl Devices {
    /// What there is to listen to: each output device (for what it is
    /// playing) and each input device, with the settings that select it.
    pub fn choices(mut self) -> Vec<AudioChoice> {
        let mut choices = Vec::new();
        for (kind, capture, devices, default) in [
            (
                AudioKind::Output,
                "output",
                &mut self.outputs,
                &self.default_output,
            ),
            (
                AudioKind::Input,
                "input",
                &mut self.inputs,
                &self.default_input,
            ),
        ] {
            if devices.is_empty() {
                continue;
            }
            devices.sort_by(|a, b| a.1.cmp(&b.1));
            let choice = |system_default, name: &str, target: &str| AudioChoice {
                kind,
                system_default,
                name: name.to_string(),
                settings: BTreeMap::from([
                    ("capture".to_string(), capture.to_string()),
                    ("target".to_string(), target.to_string()),
                ]),
            };
            let current = devices
                .iter()
                .find(|(id, _)| Some(id) == default.as_ref())
                .map_or("", |(_, name)| name.as_str());
            choices.push(choice(true, current, ""));
            choices.extend(devices.iter().map(|(id, name)| choice(false, name, id)));
        }
        choices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(capture: &str, target: &str) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("capture".to_string(), capture.to_string()),
            ("target".to_string(), target.to_string()),
        ])
    }

    #[test]
    fn default_device_comes_first_and_names_what_it_stands_for() {
        let devices = Devices {
            outputs: vec![
                ("hdmi".into(), "Monitor speakers".into()),
                ("analog".into(), "Headphones".into()),
            ],
            inputs: vec![("mic".into(), "USB microphone".into())],
            default_output: Some("hdmi".into()),
            default_input: None,
        };
        let choices = devices.choices();
        let summary: Vec<_> = choices
            .iter()
            .map(|c| (c.kind, c.system_default, c.name.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (AudioKind::Output, true, "Monitor speakers"),
                (AudioKind::Output, false, "Headphones"),
                (AudioKind::Output, false, "Monitor speakers"),
                (AudioKind::Input, true, ""),
                (AudioKind::Input, false, "USB microphone"),
            ]
        );
        assert_eq!(choices[0].settings, settings("output", ""));
        assert_eq!(choices[1].settings, settings("output", "analog"));
        assert_eq!(choices[4].settings, settings("input", "mic"));
    }

    #[test]
    fn a_kind_without_devices_offers_nothing() {
        let devices = Devices {
            outputs: vec![("analog".into(), "Headphones".into())],
            ..Devices::default()
        };
        assert!(
            devices
                .choices()
                .iter()
                .all(|c| c.kind == AudioKind::Output)
        );
    }

    #[test]
    fn empty_target_means_the_system_default() {
        let params: Params = toml::from_str("capture = \"input\"\ntarget = \"\"").unwrap();
        assert_eq!(params.target(), None);
        let params: Params = toml::from_str("target = \"analog\"").unwrap();
        assert_eq!(params.target(), Some("analog"));
    }
}
