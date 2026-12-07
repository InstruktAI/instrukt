use instrukt_core::event_type::DeliveryKind;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::events::{
    EmissionContext, EventCatalog, EventDeclaration, EventEnvelope, EventHome, EventHomeOwner,
    EventRef, HomeKind, LifecycleState, ProducerEvent, ReferenceKind, StateDeclaration,
    StateStanding,
};

// spec: project/instrukt/spec/feature/runner/event-envelope UC-EE15
#[test]
fn failure_and_recovery_for_one_thing_keep_the_subject_and_origin()
-> Result<(), Box<dyn std::error::Error>> {
    let declaration = |state: LifecycleState| EventDeclaration {
        name: format!("instrukt.example.work.{}", state.as_str()),
        delivery_kind: DeliveryKind::State,
        version: 1,
        description: "The project's work changed state.".into(),
        subject_kind: Some(ReferenceKind::Todo),
        home_kinds: vec![HomeKind::Project],
        data_fields: vec![],
        related_kinds: vec![],
        state: Some(StateDeclaration::new("instrukt.example.work", state)),
    };
    let catalog = EventCatalog::new(vec![
        declaration(LifecycleState::Failed),
        declaration(LifecycleState::Recovered),
    ])?;
    let failed = catalog
        .get("instrukt.example.work.failed")
        .ok_or("missing failed state")?;
    let recovered = catalog
        .get("instrukt.example.work.recovered")
        .ok_or("missing recovered state")?;
    assert_eq!(failed.subject_kind, Some(ReferenceKind::Todo));
    assert_eq!(recovered.subject_kind, failed.subject_kind);
    assert_eq!(
        recovered
            .state
            .as_ref()
            .ok_or("missing lifecycle")?
            .standing,
        StateStanding::Ok
    );

    let subject = EventRef::new(ReferenceKind::Todo, "ready")?;
    let home = EventHome::Project(ProjectSlug::parse("demo")?);
    let context = EmissionContext {
        source: "computer-one".into(),
        time: "2026-11-05T12:00:00Z".parse()?,
        project_owner: EventHomeOwner::Unresolved,
        caller_session: None,
    };
    let emit = |state: &EventDeclaration, id: &str| {
        ProducerEvent::new(
            state.clone(),
            subject.clone(),
            home.clone(),
            Default::default(),
        )
        .emit(&context, || id.to_owned())
    };
    let failure = emit(failed, "failure")?;
    let recovery = emit(recovered, "recovery")?;
    assert_eq!(failure.subject, subject);
    assert_eq!(failure.home, home);
    assert_eq!(recovery.subject, subject);
    assert_eq!(recovery.home, home);
    Ok(())
}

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
