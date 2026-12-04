use crate::schema::{
    valid_key, Channel, Document, Field, FieldKind, FieldValue, Identity, Template, NOT_VISIBLE,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedField {
    pub field_id: String,
    pub instance_path: Vec<String>,
    pub channel: Channel,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compiled {
    pub positive: String,
    pub negative: String,
    pub tags: Vec<String>,
    pub fields: Vec<RenderedField>,
}

#[derive(Default)]
struct Render {
    fields: Vec<RenderedField>,
    tags: BTreeSet<String>,
}

impl Render {
    fn push(&mut self, field: &Field, path: &[String], text: &str, enabled: bool) {
        if enabled && !text.trim().is_empty() {
            if let Some(channel) = field.channel {
                self.tags.insert(field.id.clone());
                self.fields.push(RenderedField {
                    field_id: field.id.clone(),
                    instance_path: path.to_vec(),
                    channel,
                    text: text.into(),
                });
            }
        }
    }

    fn group(
        &mut self,
        fields: &[Field],
        values: &[FieldValue],
        path: &mut Vec<String>,
        identity: Option<&Identity>,
        enabled: bool,
    ) -> Result<(), String> {
        let mut by_id: BTreeMap<&str, Vec<&FieldValue>> = BTreeMap::new();
        for value in values {
            by_id.entry(&value.field_id).or_default().push(value);
        }
        for field in fields {
            let values = by_id.remove(field.id.as_str()).unwrap_or_default();
            let visible = enabled && !field.retired;
            if !field.repeatable && values.len() > 1 {
                return Err(format!("Field {} occurs twice in one instance.", field.id));
            }
            let mut instances = BTreeSet::new();
            for value in values {
                if field.kind == FieldKind::Group {
                    if value.text.is_some() {
                        return Err(format!("Group {} cannot store literal text.", field.id));
                    }
                    match (&value.instance_id, field.repeatable) {
                        (Some(id), true) if valid_key(id) && instances.insert(id) => {
                            path.push(id.clone())
                        }
                        (None, false) => {}
                        _ => {
                            return Err(format!(
                                "Invalid, missing or repeated instance ID for {}.",
                                field.id
                            ))
                        }
                    }
                    if value.option.is_some() {
                        return Err(format!("Group {} cannot choose an option.", field.id));
                    }
                    if let Some(binding) = &value.identity {
                        binding.validate()?;
                    }
                    // A new repeated subject starts without a binding unless explicitly supplied.
                    let inherited = if field.repeatable { None } else { identity };
                    let start = self.fields.len();
                    self.group(
                        &field.children,
                        &value.children,
                        path,
                        value.identity.as_ref().or(inherited),
                        visible,
                    )?;
                    if self.fields.len() > start {
                        self.tags.insert(field.id.clone());
                    }
                    if field.repeatable {
                        path.pop();
                    }
                } else {
                    if value.instance_id.is_some()
                        || value.identity.is_some()
                        || !value.children.is_empty()
                    {
                        return Err(format!(
                            "Literal {} cannot own instances, children or an identity.",
                            field.id
                        ));
                    }
                    let detail = value.text.as_deref().unwrap_or("");
                    let chosen = match value.option.as_deref() {
                        None => None,
                        Some(_) if field.options.is_empty() => {
                            return Err(format!("Field {} has no options to choose from.", field.id))
                        }
                        Some(NOT_VISIBLE) => Some(None),
                        Some(id) => Some(Some(
                            field.options.iter().find(|o| o.id == id).ok_or_else(|| {
                                format!("Field {} has no option {id}.", field.id)
                            })?,
                        )),
                    };
                    match field.kind {
                        FieldKind::Text => match chosen {
                            // Not visible: the feature is not described at all, detail included.
                            Some(None) => {}
                            Some(Some(option)) => {
                                let text = if detail.trim().is_empty() {
                                    option.phrase.clone()
                                } else {
                                    format!("{}, {}", option.phrase, detail.trim())
                                };
                                self.push(field, path, &text, visible)
                            }
                            None => self.push(field, path, detail, visible),
                        },
                        FieldKind::Trigger if value.option.is_some() => {
                            return Err(format!("Trigger {} cannot choose an option.", field.id))
                        }
                        FieldKind::Trigger if value.text.is_some() => {
                            return Err(format!(
                                "Trigger {} takes its text from its identity binding.",
                                field.id
                            ))
                        }
                        _ => {}
                    }
                }
            }
            if field.kind == FieldKind::Trigger {
                if let Some(token) = identity.and_then(|binding| binding.trigger.as_deref()) {
                    self.push(field, path, token, visible);
                }
            }
        }
        if let Some(unknown) = by_id.keys().next() {
            return Err(format!(
                "Field {unknown} is absent or belongs under another parent."
            ));
        }
        Ok(())
    }
}

pub fn compile(template: &Template, document: &Document) -> Result<Compiled, String> {
    template.validate()?;
    if template.id != document.template_id || template.revision != document.template_revision {
        return Err("The document and template revisions do not match.".into());
    }
    let mut render = Render::default();
    render.group(
        &template.fields,
        &document.values,
        &mut Vec::new(),
        None,
        true,
    )?;
    let channel = |side, raw: &str| {
        let mut parts: Vec<_> = render
            .fields
            .iter()
            .filter(|field| field.channel == side)
            .map(|field| field.text.as_str())
            .collect();
        if parts.is_empty() {
            return raw.to_owned();
        }
        if !raw.is_empty() {
            parts.push(raw);
        }
        parts.join(", ")
    };
    Ok(Compiled {
        positive: channel(Channel::Positive, &document.raw_positive),
        negative: channel(Channel::Negative, &document.raw_negative),
        tags: render.tags.into_iter().collect(),
        fields: render.fields,
    })
}
