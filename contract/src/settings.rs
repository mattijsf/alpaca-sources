// SPDX-License-Identifier: GPL-3.0-or-later

//! A source's settings: what the listener can set of it from the player ([`Setting`]).
//!
//! What there is to set is the source's to say: the quality it plays in, whether it
//! lists this or that. The player shows each setting with the source and tells the source
//! the value the listener picked; the source keeps it. A setting is a switch, one of a
//! list of options, or text that is only read.
//!
//! As lines, the parts with tabs between; after a choice's value come its options, each
//! `value=name`:
//!
//! ```text
//! setting<TAB>id<TAB>label<TAB>toggle<TAB>1 or 0
//! setting<TAB>id<TAB>label<TAB>choice<TAB>value<TAB>value=name<TAB>value=name…
//! setting<TAB>id<TAB>label<TAB>text<TAB>what it says
//! ```
//!
//! ```
//! use alpaca_sources::{Setting, Value};
//!
//! let said = "setting\tquality\tQuality\tchoice\thigh\tlow=Low\thigh=High\n";
//! let settings = Setting::read(said);
//! assert_eq!(settings[0].label, "Quality");
//! assert_eq!(settings[0].value.spelled(), "high");
//! let Value::Choice { options, .. } = &settings[0].value else { panic!() };
//! assert_eq!(options[1], ("high".to_string(), "High".to_string()));
//! ```

/// Something of a source the listener can set, or read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    /// What the source knows it by.
    pub id: String,
    /// What it is called, for the listener.
    pub label: String,
    /// Its kind, with the value it has.
    pub value: Value,
}

/// A setting's kind and value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A switch, on or off.
    Toggle(bool),
    /// One of a list of options.
    Choice {
        /// The value of the option picked.
        value: String,
        /// The options: each the value it stands for and the name to show.
        options: Vec<(String, String)>,
    },
    /// Text that is only read.
    Text(String),
}

impl Value {
    /// The value as a source is told it: `1` or `0` for a switch, an option's value for
    /// a choice, the text of a text.
    pub fn spelled(&self) -> String {
        match self {
            Value::Toggle(on) => u8::from(*on).to_string(),
            Value::Choice { value, .. } | Value::Text(value) => value.clone(),
        }
    }

    /// The same kind with the value `spelled` says. A choice takes only one of its
    /// options, and a text nothing: `None` for those, and for a switch neither `1` nor `0`.
    #[must_use]
    pub fn set(&self, spelled: &str) -> Option<Value> {
        match self {
            Value::Toggle(_) => match spelled {
                "1" => Some(Value::Toggle(true)),
                "0" => Some(Value::Toggle(false)),
                _ => None,
            },
            Value::Choice { options, .. } => {
                let known = options.iter().any(|(value, _)| value == spelled);
                known.then(|| Value::Choice {
                    value: spelled.to_string(),
                    options: options.clone(),
                })
            }
            Value::Text(_) => None,
        }
    }
}

impl Setting {
    /// The setting as a `setting` line, as [`Setting::read`] reads it back.
    pub fn line(&self) -> String {
        let (kind, value) = match &self.value {
            Value::Toggle(on) => ("toggle", u8::from(*on).to_string()),
            Value::Choice { value, .. } => ("choice", value.clone()),
            Value::Text(text) => ("text", text.clone()),
        };
        let mut parts = vec![
            "setting".to_string(),
            self.id.clone(),
            self.label.clone(),
            kind.to_string(),
            value,
        ];
        if let Value::Choice { options, .. } = &self.value {
            parts.extend(
                options
                    .iter()
                    .map(|(value, name)| format!("{value}={name}")),
            );
        }
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        crate::line(&parts)
    }

    /// The settings a source's lines say, in their order. A line that is no `setting`
    /// line is passed over, and so is one with no id, of a kind not known, or a choice
    /// with no options. An id said twice counts the first time.
    pub fn read(text: &str) -> Vec<Setting> {
        let mut settings: Vec<Setting> = Vec::new();
        for line in text.lines() {
            let mut parts = line.trim_end_matches('\r').split('\t');
            if parts.next() != Some("setting") {
                continue;
            }
            let mut part = || parts.next().unwrap_or("").to_string();
            let (id, label, kind, value) = (part(), part(), part(), part());
            let value = match kind.as_str() {
                "toggle" => Value::Toggle(value == "1"),
                "text" => Value::Text(value),
                "choice" => {
                    let options = parts.filter_map(|option| option.split_once('='));
                    let options: Vec<(String, String)> = options
                        .map(|(value, name)| (value.to_string(), name.to_string()))
                        .collect();
                    if options.is_empty() {
                        continue;
                    }
                    Value::Choice { value, options }
                }
                _ => continue,
            };
            if id.is_empty() || settings.iter().any(|known| known.id == id) {
                continue;
            }
            settings.push(Setting { id, label, value });
        }
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_read_from_their_lines() {
        let said = "track\tt1\tA Song\n\
                    setting\tquality\tQuality\tchoice\thigh\tlow=Low\thigh=High = best\r\n\
                    setting\tquiet\tPlay softly\ttoggle\t1\n\
                    setting\tplan\tPlan\ttext\tFree\n\
                    setting\tquality\tAgain\ttoggle\t0\n\
                    setting\t\tNo id\ttoggle\t1\n\
                    setting\tnew\tOf a kind not known\tslider\t5\n\
                    setting\tnone\tNothing to pick\tchoice\ta\n\
                    setting\tbare\n";
        let settings = Setting::read(said);
        let ids: Vec<&str> = settings.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["quality", "quiet", "plan"]);
        let options = vec![
            ("low".to_string(), "Low".to_string()),
            ("high".to_string(), "High = best".to_string()),
        ];
        let value = "high".to_string();
        assert_eq!(settings[0].value, Value::Choice { value, options });
        assert_eq!(settings[1].value, Value::Toggle(true));
        assert_eq!(settings[2].value, Value::Text("Free".into()));
        assert_eq!(settings[2].label, "Plan");
    }

    #[test]
    fn a_value_is_set_to_what_its_kind_takes() {
        let settings = Setting::read(
            "setting\tq\tQuality\tchoice\tlow\tlow=Low\thigh=High\n\
             setting\ts\tSoft\ttoggle\t0\nsetting\tp\tPlan\ttext\tFree\n",
        );
        let set = |at: usize, to: &str| settings[at].value.set(to).map(|v| v.spelled());
        assert_eq!(set(0, "high").as_deref(), Some("high"));
        assert_eq!(set(0, "loud"), None);
        assert_eq!(set(1, "1").as_deref(), Some("1"));
        assert_eq!(set(1, "yes"), None);
        assert_eq!(set(2, "Paid"), None);
        assert_eq!(settings[1].value.spelled(), "0");
    }
}
