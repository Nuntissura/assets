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
                walk(&f.children, ids)?;
            }
            Ok(())
        }
        walk(&self.fields, &mut BTreeSet::new())
    }
}
