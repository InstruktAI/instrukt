//! Customer channels through the real command, against a stand-in for Slack.
use crate::common::{self, TestEnv};
use crate::fixtures::conversing::{COMPANY, Company, patch_company};
use crate::fixtures::slack::{BOT_USER, Person};

const CUSTOMER: &str = "erpnext:CUST-0001";

/// A company that turned customer channels on for `invited`.
fn company(invited: &str) -> Company {
    Company::without_nats(
        TestEnv::new(),
        "",
        "",
        &format!(", customer_channels: {invited}"),
    )
}

/// `instrukt company customer-channel <args>`, as its operator runs it.
fn customer_channel(c: &Company, args: &[&str]) -> assert_cmd::assert::Assert {
    c.env
        .instrukt(&c.env.path(""))
        .args(["company", "customer-channel"])
        .args(args)
        .args(["--company", COMPANY, "--connector", "slack"])
        .assert()
}

/// The people in the channel `id`, without the agent's own account.
fn people_in(c: &Company, id: &str) -> Vec<String> {
    let mut readers = c.slack.channels()[id].readers.clone();
    readers.remove(BOT_USER);
    readers.into_iter().collect()
}

// spec: project/instrukt/spec/feature/company/customer-channels UC-CC1
#[test]
fn a_new_customer_channel_holds_every_full_member_and_names_who_is_missing() {
    let c = company("[members]");
    let mut app = Person::member("UAPP", "Calendar", "Calendar", "calendar@example.com");
    app.bot = true;
    c.slack.add_person(app);
    let mut former = Person::member("UFORMER", "Former", "Former", "former@example.com");
    former.deleted = true;
    c.slack.add_person(former);
    c.slack.refuse_invitation("UBRAM", Some("cant_invite"));

    let created = customer_channel(
        &c,
        &["ensure", "--customer", CUSTOMER, "--name", "zon-bakery"],
    )
    .success();
    insta::assert_snapshot!(common::stdout(&created), @r#"
    erpnext:CUST-0001: #zon-bakery (created, conversation CNEW1)
    Invited: Anna <anna@example.com>, Steven <steven@example.com>
    Already in it: 0
    Not in it:
      UBRAM <bram@example.com>: cant_invite
    Bring them in with `instrukt company customer-channel invite --customer 'erpnext:CUST-0001'`, when they should be in it.
    "#);
    let channel = c.slack.channels()["CNEW1"].clone();
    assert_eq!(channel.name, "zon-bakery");
    assert!(!channel.is_private);
    assert!(channel.is_member);
    assert_eq!(people_in(&c, "CNEW1"), ["UANNA", "USTEVEN"]);
    let asked: Vec<String> = c.slack.invitations().into_iter().map(|(_, u)| u).collect();
    assert_eq!(asked, ["UANNA", "UBRAM", "USTEVEN"]);

    c.slack.refuse_invitation("UBRAM", None);
    let completed = customer_channel(&c, &["invite", "--customer", CUSTOMER]).success();
    insta::assert_snapshot!(common::stdout(&completed), @r#"
    erpnext:CUST-0001: #zon-bakery (recorded, conversation CNEW1)
    Invited: UBRAM <bram@example.com>
    Already in it: 2
    "#);
    assert_eq!(people_in(&c, "CNEW1"), ["UANNA", "UBRAM", "USTEVEN"]);
}

// spec: project/instrukt/spec/feature/company/customer-channels UC-CC2
#[test]
fn a_repeated_request_keeps_the_customers_own_channel_whatever_it_is_called() {
    let c = company("[members]");
    let ensure = ["ensure", "--customer", CUSTOMER, "--name", "zon-bakery"];
    customer_channel(&c, &ensure).success();
    c.slack.change_channel("CNEW1", |ch| {
        ch.name = "bakery-zon".into();
        ch.readers.remove("UANNA");
    });
    c.slack
        .add_channel("COTHER", "zon-bakery", false, false, false);
    let invited = c.slack.invitations();

    let again = customer_channel(&c, &ensure).success();
    insta::assert_snapshot!(common::stdout(&again), @r#"
    erpnext:CUST-0001: #bakery-zon (recorded, conversation CNEW1)
    Already in it: 2
    Not in it:
      Anna <anna@example.com>
    Bring them in with `instrukt company customer-channel invite --customer 'erpnext:CUST-0001'`, when they should be in it.
    "#);
    assert_eq!(c.slack.invitations(), invited);
    assert_eq!(c.slack.channels().len(), 2);
    assert!(!c.slack.channels()["COTHER"].is_member);

    c.slack.change_channel("CNEW1", |ch| ch.is_archived = true);
    let archived = customer_channel(&c, &ensure).failure();
    insta::assert_snapshot!(common::stdout(&archived), @r#"
    erpnext:CUST-0001: #bakery-zon (recorded, conversation CNEW1)
    Cannot be used: it is archived; a person has to restore it
    Already in it: 2
    Not in it:
      Anna <anna@example.com>
    "#);
    assert_eq!(c.slack.channels().len(), 2);
}

// spec: project/instrukt/spec/feature/company/customer-channels UC-CC3
#[test]
fn an_existing_channel_is_adopted_only_once_a_person_confirmed_it() {
    let c = company("[members]");
    c.slack
        .add_channel("CZON", "zon-bakery", false, false, false);
    c.slack.change_channel("CZON", |ch| {
        ch.readers.insert("USTEVEN".into());
    });

    let taken = customer_channel(
        &c,
        &["ensure", "--customer", CUSTOMER, "--name", "zon-bakery"],
    )
    .failure();
    insta::assert_snapshot!(common::stderr(&taken), @r#"instrukt: conversation: nothing was created for `erpnext:CUST-0001`: the name `#zon-bakery` is taken by the channel CZON. The name alone does not show whose it is. Once a person confirms that it is this customer's, adopt it with `--channel CZON`; otherwise choose another name"#);
    assert_eq!(c.slack.invitations(), []);
    assert!(!c.slack.channels()["CZON"].is_member);
    let recorded = customer_channel(&c, &["show"]).success();
    insta::assert_snapshot!(common::stdout(&recorded), @r#"(none)"#);

    let adopted =
        customer_channel(&c, &["ensure", "--customer", CUSTOMER, "--channel", "CZON"]).success();
    insta::assert_snapshot!(common::stdout(&adopted), @r#"
    erpnext:CUST-0001: #zon-bakery (adopted, conversation CZON)
    Invited: Anna <anna@example.com>, UBRAM <bram@example.com>
    Already in it: 1
    "#);
    assert!(c.slack.channels()["CZON"].is_member);
    assert_eq!(people_in(&c, "CZON"), ["UANNA", "UBRAM", "USTEVEN"]);

    let another = customer_channel(
        &c,
        &[
            "ensure",
            "--customer",
            "erpnext:CUST-0002",
            "--channel",
            "#zon-bakery",
        ],
    )
    .failure();
    insta::assert_snapshot!(common::stderr(&another), @r#"instrukt: conversation: #zon-bakery is already the channel of `erpnext:CUST-0001`"#);
}

// spec: project/instrukt/spec/feature/company/customer-channels UC-CC4
#[test]
fn nobody_is_invited_to_a_channel_about_to_be_shared_outside() {
    let c = company("[members]");
    c.slack.refuse_invitation("UBRAM", Some("cant_invite"));
    customer_channel(
        &c,
        &["ensure", "--customer", CUSTOMER, "--name", "zon-bakery"],
    )
    .success();
    c.slack.refuse_invitation("UBRAM", None);
    c.slack
        .change_channel("CNEW1", |ch| ch.pending_ext_shared = true);
    let invited = c.slack.invitations();

    let refused = customer_channel(&c, &["invite", "--customer", CUSTOMER]).failure();
    insta::assert_snapshot!(common::stdout(&refused), @r#"
    erpnext:CUST-0001: #zon-bakery (recorded, conversation CNEW1)
    Cannot be used: sharing it with another organization is pending
    Already in it: 2
    Not in it:
      UBRAM <bram@example.com>
    "#);
    assert_eq!(c.slack.invitations(), invited);
}

// spec: project/instrukt/spec/feature/company/customer-channels UC-CC5
#[test]
fn a_new_colleague_reaches_every_customer_channel_that_can_be_used() {
    let c = company("[members]");
    for (customer, name) in [("1", "zon-bakery"), ("2", "de-molen"), ("3", "oud-werk")] {
        let customer = format!("erpnext:CUST-000{customer}");
        customer_channel(&c, &["ensure", "--customer", &customer, "--name", name]).success();
    }
    c.slack.change_channel("CNEW3", |ch| ch.is_archived = true);
    c.slack
        .add_person(Person::member("UKIM", "Kim", "Kim", "kim@example.com"));

    let brought = customer_channel(&c, &["invite", "--member", "Kim@Example.com"]).failure();
    insta::assert_snapshot!(common::stdout(&brought), @r#"
    erpnext:CUST-0001: #zon-bakery (recorded, conversation CNEW1)
    Invited: Kim <kim@example.com>
    Already in it: 3

    erpnext:CUST-0002: #de-molen (recorded, conversation CNEW2)
    Invited: Kim <kim@example.com>
    Already in it: 3

    erpnext:CUST-0003: #oud-werk (recorded, conversation CNEW3)
    Cannot be used: it is archived; a person has to restore it
    Already in it: 3
    Not in it:
      Kim <kim@example.com>
    "#);
    let holds_kim = |id: &str| people_in(&c, id).contains(&"UKIM".to_owned());
    assert!(holds_kim("CNEW1") && holds_kim("CNEW2") && !holds_kim("CNEW3"));

    let invited = c.slack.invitations();
    let guest = customer_channel(&c, &["invite", "--member", "guest@other.example"]).failure();
    insta::assert_snapshot!(common::stderr(&guest), @r#"instrukt: conversation: nobody was invited: `guest@other.example` is not a full member of this workspace whom the company invites to customer channels"#);
    assert_eq!(c.slack.invitations(), invited);
}

// spec: project/instrukt/spec/feature/company/customer-channels UC-CC6
#[test]
fn denied_access_changes_nothing_and_says_what_stands_in_the_way() {
    let c = company("[members]");
    let ensure = |customer: &str, named: [&str; 2]| {
        customer_channel(&c, &["ensure", "--customer", customer, named[0], named[1]])
    };
    ensure(CUSTOMER, ["--name", "zon-bakery"]).success();
    c.slack.change_channel("CNEW1", |ch| {
        ch.readers.remove("UANNA");
    });
    let invited = c.slack.invitations();
    c.slack.add_channel("CPRIVATE", "molen", true, false, false);
    let as_before = |c: &Company| {
        assert_eq!(c.slack.invitations(), invited);
        assert_eq!(people_in(c, "CNEW1"), ["UBRAM", "USTEVEN"]);
        assert_eq!(c.slack.channels().len(), 2);
        let recorded = common::stdout(&customer_channel(c, &["show"]).success());
        assert_eq!(recorded.lines().count(), 1, "{recorded}");
    };
    const ANOTHER: &str = "erpnext:CUST-0002";

    c.slack.deny("conversations.invite", Some("missing_scope"));
    c.slack.deny("conversations.create", Some("missing_scope"));
    let uninvited = customer_channel(&c, &["invite", "--customer", CUSTOMER]).failure();
    insta::assert_snapshot!(common::stdout(&uninvited), @r#"
    erpnext:CUST-0001: #zon-bakery (recorded, conversation CNEW1)
    Inviting failed: Slack conversations.invite: missing_scope (the Slack app lacks `channels:manage`; a person who may manage the workspace's Slack apps reinstalls the app with the scopes `instrukt config schema --company <name> connectors.slack` shows)
    Already in it: 2
    Not in it:
      Anna <anna@example.com>
    "#);
    let unmade = ensure(ANOTHER, ["--name", "de-molen"]).failure();
    insta::assert_snapshot!(common::stderr(&unmade), @r#"instrukt: Slack conversations.create: missing_scope (the Slack app lacks `channels:manage`; a person who may manage the workspace's Slack apps reinstalls the app with the scopes `instrukt config schema --company <name> connectors.slack` shows)"#);
    as_before(&c);

    c.slack.deny("conversations.invite", None);
    c.slack
        .deny("conversations.create", Some("restricted_action"));
    let restricted = ensure(ANOTHER, ["--name", "de-molen"]).failure();
    insta::assert_snapshot!(common::stderr(&restricted), @r#"instrukt: Slack conversations.create: restricted_action (this workspace does not let the app do that; a person who may can do it in Slack)"#);
    c.slack.deny("conversations.create", None);
    let private = ensure(ANOTHER, ["--channel", "CPRIVATE"]).failure();
    insta::assert_snapshot!(common::stderr(&private), @r#"instrukt: conversation: #molen cannot be a customer's channel: it is private"#);
    as_before(&c);

    patch_company(
        &c.env,
        COMPANY,
        "{connectors: {slack: {customer_channels: null}}}",
    );
    let off = ensure(ANOTHER, ["--name", "de-molen"]).failure();
    insta::assert_snapshot!(common::stderr(&off), @r#"instrukt: conversation: customer channels are off for company `acme`; they are turned on with `connectors.slack.customer_channels` in the company's settings"#);
    as_before(&c);
}
