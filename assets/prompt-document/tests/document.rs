use prompt_document::{compile, Document, Template};
use serde_json::{json, Value};

fn template() -> Template {
    serde_json::from_value(json!({"id":"scene","revision":"1","fields":[
        {"id":"location","label":"Location","kind":"text","channel":"positive"},
        {"id":"person","label":"Person","kind":"group","repeatable":true,"children":[
            {"id":"trigger","label":"Identity token","kind":"trigger","channel":"positive"},
            {"id":"details","label":"Details","kind":"group","children":[
                {"id":"face","label":"Face","kind":"text","channel":"positive","hint":"not in either channel"}
            ]},
            {"id":"avoid","label":"Avoid","kind":"text","channel":"negative"},
            {"id":"reason","label":"Reason","kind":"note"}
        ]},
        {"id":"old","label":"Retired","kind":"text","channel":"negative","retired":true}
    ]})).unwrap()
}

fn person(id: &str, face: &str) -> Value {
    json!({"field_id":"person","instance_id":id,"children":[
        {"field_id":"reason","text":"metadata only"},
        {"field_id":"avoid","text":"haze"},
        {"field_id":"details","children":[{"field_id":"face","text":face}]}
    ]})
}
fn document(values: Value) -> Document {
    serde_json::from_value(json!({"template_id":"scene","template_revision":"1","values":values,"raw_negative":"\nnoise  "})).unwrap()
}

#[test]
fn compiles_in_template_and_instance_order_and_keeps_metadata_out_of_channels() {
    let t = template();
    let mut first = person("june", "freckles");
    first["identity"] = json!({"id":"project/june","revision":"r3","trigger":"juneToken"});
    let d = document(json!([first,{"field_id":"old","text":"historical"},
        {"field_id":"location","text":"studio"},person("may","red hair")]));
    let c = compile(&t, &d).unwrap();
    assert_eq!(c.positive, "studio, juneToken, freckles, red hair");
    assert_eq!(c.negative, "haze, haze, \nnoise  ");
    assert_eq!(
        c.tags,
        ["avoid", "details", "face", "location", "person", "trigger"]
    );
    let faces: Vec<_> = c.fields.iter().filter(|f| f.field_id == "face").collect();
    assert_eq!(faces[0].instance_path, ["june"]);
    assert_eq!(faces[1].instance_path, ["may"]);
    let mut changed = d.clone();
    changed.values[0].children[0].text = Some("different reason".into());
    assert_eq!(compile(&t, &changed).unwrap(), c);
}

#[test]
fn pins_schema_and_identity_and_keeps_raw_verbatim() {
    let t = template();
    let mut d = document(json!([]));
    d.raw_positive = " ((preserve))\r\n".into();
    assert_eq!(compile(&t, &d).unwrap().positive, d.raw_positive);
    assert_eq!(compile(&t, &d).unwrap().negative, d.raw_negative);
    d.template_revision = "2".into();
    assert!(compile(&t, &d).is_err());
    let mut bound = person("b", "hat");
    bound["identity"] =
        json!({"id":"eval/lora","mode":"selected_eval_lora","revision":"v3","trigger":"token"});
    assert!(compile(&t, &document(json!([bound]))).is_err());
    bound["identity"]["artifact_sha256"] = json!("de".repeat(32));
    assert!(compile(&t, &document(json!([bound])))
        .unwrap()
        .positive
        .starts_with("token, "));
    bound["identity"]["artifact_sha256"] = json!("changed");
    assert!(compile(&t, &document(json!([bound]))).is_err());
}

#[test]
fn rejects_duplicate_or_wrongly_scoped_data_and_schema() {
    let t = template();
    let p = person("p", "face");
    for values in [
        json!([p, p]),
        json!([{"field_id":"face","text":"orphan"}]),
        json!([{"field_id":"person"}]),
        json!([{"field_id":"location","text":"x","children":[{"field_id":"face"}]}]),
    ] {
        assert!(compile(&t, &document(values)).is_err());
    }
    let mut invalid = t.clone();
    invalid.fields[0].id = "face".into();
    assert!(invalid.validate().is_err());
    invalid = t.clone();
    invalid.fields[0].repeatable = true;
    assert!(invalid.validate().is_err());
}

#[test]
fn renamed_fields_and_additions_keep_values_and_recorded_revisions() {
    let t = template();
    let d = document(json!([person("p", "eyes")]));
    let original = compile(&t, &d).unwrap();
    let mut next = t.clone();
    next.revision = "2".into();
    next.fields[0].label = "Setting".into();
    let mut added = next.fields[0].clone();
    added.id = "weather".into();
    next.fields.push(added);
    let mut projected = d.clone();
    projected.template_revision = "2".into();
    assert_eq!(compile(&next, &projected).unwrap(), original);
    assert_eq!(compile(&t, &d).unwrap(), original);
}
#[test]
fn project_packet_ids_and_channel_named_fields_have_distinct_scopes() {
    let t: Template = serde_json::from_value(json!({"id":"master","revision":"1","fields":[
        {"id":"person","kind":"group","label":"Person","repeatable":true,"children":[
            {"id":"positive","kind":"text","label":"Positive note","channel":"negative"},
            {"id":"negative","kind":"text","label":"Negative space","channel":"positive"},
            {"id":"trigger","kind":"trigger","label":"Token","channel":"positive"}
        ]}
    ]}))
    .unwrap();
    let d: Document = serde_json::from_value(json!({"template_id":"master","template_revision":"1",
        "raw_positive":"raw plus","raw_negative":"raw minus","values":[{"field_id":"person","instance_id":"p",
            "identity":{"id":"leeseo/WP-010","revision":"v4","mode":"selected_eval_lora","trigger":"character","artifact_sha256":"ab".repeat(32)},
            "children":[{"field_id":"positive","text":"structured minus"},{"field_id":"negative","text":"structured plus"}]}]})).unwrap();
    let c = compile(&t, &d).unwrap();
    assert_eq!(c.positive, "structured plus, character, raw plus");
    assert_eq!(c.negative, "structured minus, raw minus");
    assert_eq!(c.fields[0].field_id, "positive");
    assert_eq!(c.fields[0].channel, prompt_document::Channel::Negative);
}
