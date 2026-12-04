use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    pub id: String,
    pub revision: String,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    pub label: String,
    pub kind: FieldKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<Channel>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    #[serde(default)]
    pub repeatable: bool,
    #[serde(default)]
    pub retired: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Field>,
    /// A fixed list of values for a `text` or `note` field. A value then names one option
    /// (`FieldValue::option`); its `phrase` is what a `text` field renders. Empty: free text only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<FieldOption>,
    /// Host metadata: the value describes the subject itself (bone structure, mark positions)
    /// rather than one picture (make-up, expression). Never changes compilation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stable: bool,
}

/// The option every field with options also accepts: the feature cannot be seen, so the field
/// renders nothing. Not listed in `options`; an option may not reuse this ID.
pub const NOT_VISIBLE: &str = "not-visible";

/// One fixed value of a field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldOption {
    /// Immutable, unique within its field. Documents store it.
    pub id: String,
    /// What a person reads when choosing, e.g. "Almond".
    pub label: String,
    /// What a `text` field puts into its channel, e.g. "almond-shaped eyes". Required for `text`
    /// fields; `note` fields never render.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phrase: String,
    /// No longer offered; documents that chose it still compile.
    #[serde(default)]
    pub retired: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Group,
    Text,
    Trigger,
    Note,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Positive,
    Negative,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub template_id: String,
    pub template_revision: String,
    #[serde(default)]
    pub raw_positive: String,
    #[serde(default)]
    pub raw_negative: String,
    #[serde(default)]
    pub values: Vec<FieldValue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldValue {
    pub field_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The chosen option of a field with options (an option ID or `NOT_VISIBLE`). With an option,
    /// `text` is free detail rendered after the option's phrase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<FieldValue>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: String,
    pub revision: String,
    #[serde(default)]
    pub mode: IdentityMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_sha256: Option<String>,
}

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityMode {
    #[default]
    ProjectIdentity,
    SelectedEvalLora,
}

impl Identity {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.revision.trim().is_empty() {
            return Err("An identity must name its ID and pinned revision.".into());
        }
        if let Some(digest) = &self.artifact_sha256 {
            if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(format!(
                    "Invalid artifact SHA-256 for identity {}.",
                    self.id
                ));
            }
        } else if self.mode == IdentityMode::SelectedEvalLora {
            return Err("The selected evaluation LoRA needs its verified artifact SHA-256.".into());
        }
        Ok(())
    }
}

pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|n| n.is_ascii_alphanumeric() || matches!(n, b'.' | b'_' | b'-'))
}

impl Template {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.revision.trim().is_empty() {
            return Err("A template needs its ID and pinned revision.".into());
        }
        fn walk<'a>(fields: &'a [Field], ids: &mut BTreeSet<&'a str>) -> Result<(), String> {
            for f in fields {
                if !valid_key(&f.id) || !ids.insert(&f.id) || f.label.trim().is_empty() {
                    return Err(format!(
                        "Invalid or duplicate field ID, or empty label: {}.",
                        f.id
                    ));
                }
                let renderable = matches!(f.kind, FieldKind::Text | FieldKind::Trigger);
                if renderable != f.channel.is_some() {
                    return Err(format!("Only renderable fields need a channel: {}.", f.id));
                }
                if f.kind != FieldKind::Group && (f.repeatable || !f.children.is_empty()) {
                    return Err(format!(
                        "Only a group can repeat or contain fields: {}.",
                        f.id
                    ));
                }
                if !f.options.is_empty() && !matches!(f.kind, FieldKind::Text | FieldKind::Note) {
                    return Err(format!("Only a text or note field can have options: {}.", f.id));
                }
                let mut option_ids = BTreeSet::new();
                for option in &f.options {
                    if !valid_key(&option.id) || option.id == NOT_VISIBLE || !option_ids.insert(option.id.as_str()) || option.label.trim().is_empty() {
                        return Err(format!("Invalid or duplicate option ID, or empty label: {} in {}.", option.id, f.id));
                    }
                    if f.kind == FieldKind::Text && option.phrase.trim().is_empty() {
                        return Err(format!("Option {} of text field {} needs a phrase to render.", option.id, f.id));
                    }
                }
                walk(&f.children, ids)?;
            }
            Ok(())
        }
        walk(&self.fields, &mut BTreeSet::new())
    }
}
