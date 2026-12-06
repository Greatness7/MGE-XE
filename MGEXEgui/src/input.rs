use std::array;
use std::borrow::Cow;

use mge_config::{INPUT_COUNT, MacroKind, TRIGGER_COUNT};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeyPress {
    pub code: u8,
    pub down: bool,
}

#[derive(Clone, Debug)]
pub struct Macro {
    pub kind: MacroKind,
    pub console: Vec<KeyPress>,
    pub description: String,
    pub keys: [bool; INPUT_COUNT],
    pub timer_id: u8,
    pub function: u8,
}

impl Default for Macro {
    fn default() -> Self {
        Self {
            kind: MacroKind::Unused,
            console: Vec::new(),
            description: String::new(),
            keys: [false; INPUT_COUNT],
            timer_id: 0,
            function: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Trigger {
    pub interval_ms: u32,
    pub active: bool,
    pub keys: [bool; INPUT_COUNT],
}

impl Default for Trigger {
    fn default() -> Self {
        Self {
            interval_ms: 0,
            active: false,
            keys: [false; INPUT_COUNT],
        }
    }
}

#[derive(Clone, Debug)]
pub struct InputSettings {
    pub macros: Vec<Macro>,
    pub triggers: [Trigger; TRIGGER_COUNT],
    pub remap: [u8; 256],
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            macros: vec![Macro::default(); INPUT_COUNT],
            triggers: array::from_fn(|_| Trigger::default()),
            remap: [0; 256],
        }
    }
}

impl InputSettings {
    pub fn from_config(config: &mge_config::InputSettings) -> Self {
        let mut result = Self::default();
        for item in &config.macros {
            let index = item.index as usize;
            if index >= INPUT_COUNT {
                continue;
            }
            let mut macro_item = Macro {
                kind: item.kind,
                description: item.description.clone(),
                timer_id: item.timer_id,
                function: item.function,
                ..Macro::default()
            };
            macro_item.console = item
                .key_events
                .iter()
                .filter_map(|event| u8::try_from(event.code).ok().map(|code| KeyPress { code, down: event.down }))
                .collect();
            for key in &item.keys {
                if (*key as usize) < INPUT_COUNT {
                    macro_item.keys[*key as usize] = true;
                }
            }
            result.macros[index] = macro_item;
        }
        for item in &config.triggers {
            let index = item.index as usize;
            if index >= TRIGGER_COUNT {
                continue;
            }
            let mut trigger = Trigger {
                interval_ms: item.interval_ms,
                active: item.active,
                ..Trigger::default()
            };
            for key in &item.keys {
                if (*key as usize) < INPUT_COUNT {
                    trigger.keys[*key as usize] = true;
                }
            }
            result.triggers[index] = trigger;
        }
        for (source, target) in &config.remap {
            if (*source as usize) < result.remap.len() {
                result.remap[*source as usize] = *target;
            }
        }
        result
    }

    pub fn to_config(&self) -> mge_config::InputSettings {
        let macros = self
            .macros
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kind != MacroKind::Unused)
            .map(|(index, item)| mge_config::MacroSettings {
                index: index as u16,
                kind: item.kind,
                key_events: item
                    .console
                    .iter()
                    .map(|event| mge_config::KeyEvent {
                        code: event.code as u16,
                        down: event.down,
                    })
                    .collect(),
                description: item.description.clone(),
                keys: item
                    .keys
                    .iter()
                    .enumerate()
                    .filter_map(|(key, active)| active.then_some(key as u16))
                    .collect(),
                timer_id: item.timer_id,
                function: item.function,
            })
            .collect();
        let triggers = self
            .triggers
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let keys = item
                    .keys
                    .iter()
                    .enumerate()
                    .filter_map(|(key, active)| active.then_some(key as u16))
                    .collect::<Vec<_>>();
                (!keys.is_empty()).then_some(mge_config::TriggerSettings {
                    index: index as u8,
                    active: item.active,
                    interval_ms: item.interval_ms,
                    keys,
                })
            })
            .collect();
        let remap = self
            .remap
            .iter()
            .enumerate()
            .filter(|(_, target)| **target != 0)
            .map(|(source, target)| (source as u16, *target))
            .collect();
        mge_config::InputSettings { macros, triggers, remap }
    }
}

pub const GRAPHICS_FUNCTIONS: &[(u8, &str)] = &[
    (0, "input.functions.screenshot"),
    (13, "input.functions.toggle_shaders"),
    (14, "input.functions.toggle_fps"),
    (27, "input.functions.toggle_crosshair"),
    (7, "input.functions.toggle_zoom"),
    (10, "input.functions.reset_zoom"),
    (8, "input.functions.increase_zoom"),
    (9, "input.functions.decrease_zoom"),
    (11, "input.functions.toggle_messages"),
    (12, "input.functions.last_message"),
    (21, "input.functions.increase_view"),
    (22, "input.functions.decrease_view"),
    (28, "input.functions.next_music"),
    (29, "input.functions.disable_music"),
    (36, "input.functions.toggle_distant"),
    (37, "input.functions.toggle_shadows"),
    (38, "input.functions.toggle_grass"),
    (39, "input.functions.toggle_blending"),
    (40, "input.functions.toggle_lighting"),
    (5, "input.functions.toggle_transparency_aa"),
    (41, "input.functions.increase_fov"),
    (42, "input.functions.decrease_fov"),
    (30, "input.functions.haggle_plus_1"),
    (43, "input.functions.haggle_plus_10"),
    (31, "input.functions.haggle_plus_100"),
    (44, "input.functions.haggle_plus_1000"),
    (32, "input.functions.haggle_plus_10000"),
    (33, "input.functions.haggle_minus_1"),
    (45, "input.functions.haggle_minus_10"),
    (34, "input.functions.haggle_minus_100"),
    (46, "input.functions.haggle_minus_1000"),
    (35, "input.functions.haggle_minus_10000"),
    (48, "input.functions.camera_forward"),
    (49, "input.functions.camera_back"),
    (50, "input.functions.camera_left"),
    (51, "input.functions.camera_right"),
    (52, "input.functions.camera_down"),
    (53, "input.functions.camera_up"),
];

/// DirectInput scan code to display name, grouped into keyboard rows for
/// readability. Codes 256..265 are mouse inputs.
///
/// This is a name table, not a layout: both keyboard surfaces draw from
/// `MACRO_KEYS` in `ui/input.rs`, which carries the key geometry. `input_label`
/// is the only reader.
pub const KEY_NAMES: &[(usize, &str)] = &[
    (0x01, "Esc"),
    (0x3B, "F1"),
    (0x3C, "F2"),
    (0x3D, "F3"),
    (0x3E, "F4"),
    (0x3F, "F5"),
    (0x40, "F6"),
    (0x41, "F7"),
    (0x42, "F8"),
    (0x43, "F9"),
    (0x44, "F10"),
    (0x57, "F11"),
    (0x58, "F12"),
    (0xB7, "Prt"),
    (0x46, "Scr"),
    (0xC5, "Pause"),
    (0x29, "Grave"),
    (0x02, "1"),
    (0x03, "2"),
    (0x04, "3"),
    (0x05, "4"),
    (0x06, "5"),
    (0x07, "6"),
    (0x08, "7"),
    (0x09, "8"),
    (0x0A, "9"),
    (0x0B, "0"),
    (0x0C, "-"),
    (0x0D, "="),
    (0x0E, "Back"),
    (0xD2, "Ins"),
    (0xC7, "Home"),
    (0xC9, "PgUp"),
    (0x45, "Num"),
    (0xB5, "/"),
    (0x37, "*"),
    (0x4A, "-"),
    (0x0F, "Tab"),
    (0x10, "Q"),
    (0x11, "W"),
    (0x12, "E"),
    (0x13, "R"),
    (0x14, "T"),
    (0x15, "Y"),
    (0x16, "U"),
    (0x17, "I"),
    (0x18, "O"),
    (0x19, "P"),
    (0x1A, "["),
    (0x1B, "]"),
    (0x2B, "\\"),
    (0xD3, "Del"),
    (0xCF, "End"),
    (0xD1, "PgDn"),
    (0x47, "7"),
    (0x48, "8"),
    (0x49, "9"),
    (0x4E, "+"),
    (0x3A, "Caps"),
    (0x1E, "A"),
    (0x1F, "S"),
    (0x20, "D"),
    (0x21, "F"),
    (0x22, "G"),
    (0x23, "H"),
    (0x24, "J"),
    (0x25, "K"),
    (0x26, "L"),
    (0x27, ";"),
    (0x28, "'"),
    (0x1C, "Enter"),
    (0x4B, "4"),
    (0x4C, "5"),
    (0x4D, "6"),
    (0x2A, "L Shift"),
    (0x2C, "Z"),
    (0x2D, "X"),
    (0x2E, "C"),
    (0x2F, "V"),
    (0x30, "B"),
    (0x31, "N"),
    (0x32, "M"),
    (0x33, ","),
    (0x34, "."),
    (0x35, "/"),
    (0x36, "R Shift"),
    (0xC8, "↑"),
    (0x4F, "1"),
    (0x50, "2"),
    (0x51, "3"),
    (0x9C, "Enter"),
    (0x1D, "L Ctrl"),
    (0xDB, "L Win"),
    (0x38, "L Alt"),
    (0x39, "Space"),
    (0xB8, "R Alt"),
    (0xDC, "R Win"),
    (0xDD, "Menu"),
    (0x9D, "R Ctrl"),
    (0xCB, "←"),
    (0xD0, "↓"),
    (0xCD, "→"),
    (0x52, "0"),
    (0x53, "."),
    (256, "Mouse 1"),
    (257, "Mouse 2"),
    (258, "Mouse 3"),
    (259, "Mouse 4"),
    (260, "Mouse 5"),
    (261, "Mouse 6"),
    (262, "Mouse 7"),
    (263, "Mouse 8"),
    (264, "Wheel ↑"),
    (265, "Wheel ↓"),
];

pub fn input_label(code: usize) -> Cow<'static, str> {
    // `the_name_table_covers_every_drawn_key` pins the hex fallback as unreachable for drawn keys,
    // so the borrowed arm is the one that runs and the table's `&'static str` need not be copied.
    KEY_NAMES
        .iter()
        .find(|(key_code, _)| *key_code == code)
        .map_or_else(|| Cow::Owned(format!("0x{code:02X}")), |(_, name)| Cow::Borrowed(*name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_persistable_macro_kind_round_trips_and_unused_is_omitted() {
        let persistable = [
            MacroKind::Console1,
            MacroKind::Console2,
            MacroKind::Hammer1,
            MacroKind::Hammer2,
            MacroKind::Unhammer,
            MacroKind::AlternateHammer1,
            MacroKind::AlternateHammer2,
            MacroKind::AlternateUnhammer,
            MacroKind::Press1,
            MacroKind::Press2,
            MacroKind::Unpress,
            MacroKind::BeginTimer,
            MacroKind::EndTimer,
            MacroKind::Graphics,
        ];
        let config = mge_config::InputSettings {
            macros: persistable
                .into_iter()
                .enumerate()
                .map(|(index, kind)| mge_config::MacroSettings {
                    index: index as u16,
                    kind,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };

        let round_trip = InputSettings::from_config(&config).to_config();
        assert_eq!(round_trip.macros, config.macros);

        let unused = mge_config::InputSettings {
            macros: vec![mge_config::MacroSettings {
                index: 42,
                kind: MacroKind::Unused,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(InputSettings::from_config(&unused).to_config().macros.is_empty());
    }

    #[test]
    fn structured_input_round_trip() {
        let config = mge_config::InputSettings {
            macros: vec![
                mge_config::MacroSettings {
                    index: 65,
                    kind: mge_config::MacroKind::Graphics,
                    function: 39,
                    ..Default::default()
                },
                mge_config::MacroSettings {
                    index: 3,
                    kind: mge_config::MacroKind::Console1,
                    description: "hello".into(),
                    key_events: vec![
                        mge_config::KeyEvent { code: 41, down: true },
                        mge_config::KeyEvent { code: 41, down: false },
                    ],
                    ..Default::default()
                },
            ],
            triggers: vec![mge_config::TriggerSettings {
                index: 0,
                active: true,
                interval_ms: 250,
                keys: vec![30, 256],
            }],
            remap: [(30, 31)].into_iter().collect(),
        };
        let loaded = InputSettings::from_config(&config);
        assert_eq!(loaded.macros[65].function, 39);
        assert_eq!(loaded.macros[3].console.len(), 2);
        assert_eq!(loaded.macros[3].description, "hello");
        assert!(loaded.triggers[0].active);
        assert_eq!(loaded.triggers[0].interval_ms, 250);
        assert_eq!(loaded.remap[30], 31);

        let round_trip = loaded.to_config();
        let mut expected = config;
        expected.macros.sort_by_key(|value| value.index);
        assert_eq!(round_trip, expected);
        assert!(round_trip.render_triggers()[0].starts_with("T0=True,250,"));
    }

    #[test]
    fn press_macro_keys_round_trip_in_order_and_drop_out_of_range_indices() {
        let config = mge_config::InputSettings {
            macros: vec![mge_config::MacroSettings {
                index: 7,
                kind: MacroKind::Press1,
                keys: vec![264, 30, INPUT_COUNT as u16, 0],
                ..Default::default()
            }],
            ..Default::default()
        };

        let loaded = InputSettings::from_config(&config);
        assert!(loaded.macros[7].keys[0]);
        assert!(loaded.macros[7].keys[30]);
        assert!(loaded.macros[7].keys[264]);
        assert_eq!(loaded.macros[7].keys.iter().filter(|active| **active).count(), 3);

        let round_trip = loaded.to_config();
        assert_eq!(round_trip.macros[0].keys, vec![0, 30, 264]);
    }
}
