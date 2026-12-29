use super::*;

#[test]
fn a_bound_id_names_its_order_client_id_until_it_is_forgotten() {
    let mut t = OrderClientIdLookup::default();
    t.bind(&"416262101".into(), &"fxt2fx0801".into());
    assert_eq!(t.order_client_id_of(&"416262101".into()), Some("fxt2fx0801".into()));
    t.forget(&"416262101".into());
    assert_eq!(t.order_client_id_of(&"416262101".into()), None);
    assert!(t.order_client_id.as_map().is_empty(), "the table forgets it");
}

#[test]
fn an_unbound_or_empty_id_names_nothing() {
    let mut t = OrderClientIdLookup::default();
    t.bind(&"".into(), &"c1".into());
    assert_eq!(t.order_client_id_of(&"".into()), None);
    assert_eq!(t.order_client_id_of(&"999".into()), None);
}

#[test]
fn past_the_bound_the_oldest_binding_goes() {
    let mut t = OrderClientIdLookup::default();
    for i in 0..=MAX_BINDINGS {
        t.bind(&i.to_string().into(), &"c".into());
    }
    assert_eq!(t.order_client_id_of(&"0".into()), None, "the oldest went");
    assert_eq!(t.order_client_id_of(&MAX_BINDINGS.to_string().into()), Some("c".into()));
    assert_eq!(t.order_client_id.as_map().len(), MAX_BINDINGS);
}
