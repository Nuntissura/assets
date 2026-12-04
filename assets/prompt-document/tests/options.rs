use prompt_document::{compile, Document, Template, NOT_VISIBLE};
use serde_json::{json, Value};

fn template() -> Template {
    serde_json::from_value(json!({"id":"morph","revision":"1","fields":[
        {"id":"person","label":"Person","kind":"group","repeatable":true,"children":[
            {"id":"fm-eye-shape","label":"Eye shape","kind":"text","channel":"positive","stable":true,"options":[
                {"id":"almond","label":"Almond","phrase":"almond-shaped eyes"},
                {"id":"round","label":"Round","phrase":"round eyes"},
                {"id":"old-wide","label":"Wide (old)","phrase":"wide eyes","retired":true}
            ]},
            {"id":"fm-lids","label":"Upper lid","kind":"note","options":[
                {"id":"monolid","label":"Monolid"},
                {"id":"parallel","label":"Parallel crease"}
            ]},
            {"id":"free","label":"Free","kind":"text","channel":"positive"}
        ]}
    ]})).unwrap()
}

fn document(children: Value) -> Document {
    serde_json::from_value(json!({"template_id":"morph","template_revision":"1",
        "values":[{"field_id":"person","instance_id":"her","children":children}]})).unwrap()
}

#[test]
fn an_option_renders_its_phrase_and_text_is_free_detail_after_it() {
    let t = template();
    t.validate().unwrap();
    let c = compile(&t, &document(json!([{"field_id":"fm-eye-shape","option":"almond"}]))).unwrap();
    assert_eq!(c.positive, "almond-shaped eyes");
    let c = compile(&t, &document(json!([{"field_id":"fm-eye-shape","option":"almond","text":" slight upturn at the outer corners "}]))).unwrap();
    assert_eq!(c.positive, "almond-shaped eyes, slight upturn at the outer corners");
    // Without an option the text is used as before ("other").
    let c = compile(&t, &document(json!([{"field_id":"fm-eye-shape","text":"hooded almond"}]))).unwrap();
    assert_eq!(c.positive, "hooded almond");
}

#[test]
fn not_visible_renders_nothing_and_notes_with_options_never_render() {
    let t = template();
    let c = compile(&t, &document(json!([
        {"field_id":"fm-eye-shape","option":NOT_VISIBLE,"text":"sunglasses"},
        {"field_id":"fm-lids","option":"monolid","text":"analysis only"},
        {"field_id":"free","text":"freckles"}
    ]))).unwrap();
    assert_eq!(c.positive, "freckles");
    assert!(!c.tags.contains(&"fm-eye-shape".to_string()));
}

#[test]
fn a_retired_option_still_compiles_for_documents_that_chose_it() {
    let c = compile(&template(), &document(json!([{"field_id":"fm-eye-shape","option":"old-wide"}]))).unwrap();
    assert_eq!(c.positive, "wide eyes");
}

#[test]
fn unknown_or_misplaced_options_are_refused() {
    let t = template();
    for children in [
        json!([{"field_id":"fm-eye-shape","option":"square"}]),
        json!([{"field_id":"free","option":"almond"}]),
    ] {
        assert!(compile(&t, &document(children)).is_err());
    }
    let group_option: Document = serde_json::from_value(json!({"template_id":"morph","template_revision":"1",
        "values":[{"field_id":"person","instance_id":"her","option":"almond"}]})).unwrap();
    assert!(compile(&t, &group_option).is_err());
}

#[test]
fn option_lists_are_checked_when_the_template_is_validated() {
    let bad = |field: Value| serde_json::from_value::<Template>(json!({"id":"t","revision":"1","fields":[field]})).unwrap().validate();
    assert!(bad(json!({"id":"g","label":"G","kind":"group","options":[{"id":"a","label":"A"}]})).unwrap_err().contains("Only a text or note"));
    assert!(bad(json!({"id":"f","label":"F","kind":"text","channel":"positive","options":[{"id":"a","label":"A"}]})).unwrap_err().contains("needs a phrase"));
    assert!(bad(json!({"id":"f","label":"F","kind":"text","channel":"positive","options":[{"id":"a","label":"A","phrase":"a"},{"id":"a","label":"B","phrase":"b"}]})).is_err());
    assert!(bad(json!({"id":"f","label":"F","kind":"note","options":[{"id":NOT_VISIBLE,"label":"No"}]})).is_err());
    assert!(bad(json!({"id":"f","label":"F","kind":"note","options":[{"id":"a","label":"A"}],"stable":true})).is_ok());
}

#[test]
fn templates_and_documents_without_options_serialise_as_before() {
    let plain: Template = serde_json::from_value(json!({"id":"t","revision":"1","fields":[{"id":"f","label":"F","kind":"text","channel":"positive"}]})).unwrap();
    assert_eq!(serde_json::to_value(&plain).unwrap(), json!({"id":"t","revision":"1","fields":[{"id":"f","label":"F","kind":"text","channel":"positive","repeatable":false,"retired":false}]}));
    let d: Document = serde_json::from_value(json!({"template_id":"t","template_revision":"1","values":[{"field_id":"f","text":"x"}]})).unwrap();
    assert_eq!(serde_json::to_value(&d.values[0]).unwrap(), json!({"field_id":"f","text":"x"}));
}
