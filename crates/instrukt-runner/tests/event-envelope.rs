use instrukt_core::event_type::DeliveryKind;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::events::{
    EventCatalog, EventDeclaration, EventEnvelope, EventHome, EventHomeOwner,
};

// spec: project/instrukt/spec/feature/runner/event-envelope UC-EE4
#[test]
fn recipient_distinguishes_declared_owner_ownerless_and_unresolved_projects()
-> Result<(), Box<dyn std::error::Error>> {
    let declared = EventEnvelope::decode(
        r#"{
            "id": "occurrence-1", "type": "workflow.finalized", "source": "computer-one",
            "subject": "todo:ready", "time": "2026-11-05T12:00:00Z",
            "data": {}, "home": "project:demo", "home_owner": "company:acme"
        }"#,
    )?;
    let ownerless = EventEnvelope::decode(
        r#"{
            "id": "occurrence-2", "type": "workflow.finalized", "source": "computer-one",
            "subject": "todo:ready", "time": "2026-11-05T12:00:00Z",
            "data": {}, "home": "project:independent", "home_owner": "ownerless"
        }"#,
    )?;
    let unresolved = EventEnvelope::decode(
        r#"{
            "id": "occurrence-3", "type": "workflow.finalized", "source": "computer-two",
            "subject": "todo:ready", "time": "2026-11-05T12:00:00Z",
            "data": {}, "home": "project:remote", "home_owner": "unresolved"
        }"#,
    )?;

    assert_eq!(
        declared.home,
        EventHome::Project(ProjectSlug::parse("demo")?)
    );
    assert_eq!(
        declared.home_owner,
        EventHomeOwner::Company(ProjectSlug::parse("acme")?)
    );
    assert_eq!(
        ownerless.home,
        EventHome::Project(ProjectSlug::parse("independent")?)
    );
    assert_eq!(ownerless.home_owner, EventHomeOwner::Ownerless);
    assert_eq!(
        unresolved.home,
        EventHome::Project(ProjectSlug::parse("remote")?)
    );
    assert_eq!(unresolved.home_owner, EventHomeOwner::Unresolved);
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/event-envelope UC-EE16
#[test]
fn catalog_declarations_require_recognized_delivery_semantics()
-> Result<(), Box<dyn std::error::Error>> {
    let catalog = EventCatalog::builtin()?;
    let declaration = catalog
        .get("instrukt.system.event.dead_lettered")
        .ok_or("missing dead-letter declaration")?;
    let mut wire = serde_json::to_value(declaration)?;
    insta::assert_snapshot!(wire["delivery_kind"].as_str().ok_or("missing delivery kind")?, @"occurrence");
    let decoded: EventDeclaration = serde_json::from_value(wire.clone())?;
    assert_eq!(decoded.delivery_kind, DeliveryKind::Occurrence);
    assert!(decoded.state.is_none());

    wire.as_object_mut()
        .ok_or("expected an event declaration object")?
        .remove("delivery_kind");
    assert!(serde_json::from_value::<EventDeclaration>(wire.clone()).is_err());
    wire["delivery_kind"] = serde_json::json!("unrecognized");
    assert!(serde_json::from_value::<EventDeclaration>(wire).is_err());
    Ok(())
}
