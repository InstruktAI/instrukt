//! The automatically reconciled project board (`github-record`, "Issues and visible
//! work"): each reflected todo's issue is an item of the GitHub project
//! `board` names, with a single-select field `Record status` that instrukt
//! owns set to the record's status. The field is created when absent and
//! missing status options are added. The owned Needs you field and cockpit
//! views are reconciled; user fields, views and built-in workflows are preserved.
//!
//! Visibility is requested only once, right after instrukt creates the board:
//! for a repository GitHub reports as public, setup asks GitHub to make the new
//! board public; every other new board keeps GitHub's private default, and a
//! found or named board's visibility is never read or changed. When GitHub
//! refuses that request for this viewer, the board stays private and the
//! operator is told where it can be changed. Any other failure of the request
//! fails setup and leaves the board as GitHub left it, which instrukt does not
//! know; a later setup finds the board and never asks again (`github-record`,
//! Known caveats).

use std::collections::BTreeSet;

use instrukt_core::config::BoardRef;
use serde_json::{Value, json};

use super::_github::{GitHub, GitHubError};

/// The field instrukt owns on the board (never the built-in `Status`).
pub(crate) const FIELD: &str = "Record status";

/// Its options: the record's statuses.
pub(crate) const OPTIONS: [&str; 5] = ["active", "iceboxed", "held", "delivered", "withdrawn"];

const RESOLVE: &str = "query($owner: String!, $number: Int!) {
  repositoryOwner(login: $owner) {
    ... on ProjectV2Owner {
      projectV2(number: $number) {
        id
        fields(first: 100) {
          nodes {
            ... on ProjectV2Field { databaseId dataType }
            ... on ProjectV2SingleSelectField { id databaseId name options { id name color description } }
          }
        }
      }
    }
  }
}";

const CREATE_FIELD: &str = "mutation($project: ID!, $name: String!, $options: [ProjectV2SingleSelectFieldOptionInput!]!) {
  createProjectV2Field(input: {projectId: $project, dataType: SINGLE_SELECT, name: $name, singleSelectOptions: $options}) {
    projectV2Field { ... on ProjectV2SingleSelectField { id databaseId name options { id name color description } } }
  }
}";

const UPDATE_OPTIONS: &str = "mutation($field: ID!, $options: [ProjectV2SingleSelectFieldOptionInput!]!) {
  updateProjectV2Field(input: {fieldId: $field, singleSelectOptions: $options}) {
    projectV2Field { ... on ProjectV2SingleSelectField { id databaseId name options { id name color description } } }
  }
}";

const ADD_ITEM: &str = "mutation($project: ID!, $content: ID!) {
  addProjectV2ItemById(input: {projectId: $project, contentId: $content}) { item { id } }
}";

const SET_VALUE: &str = "mutation($project: ID!, $item: ID!, $field: ID!, $option: String!) {
  updateProjectV2ItemFieldValue(input: {projectId: $project, itemId: $item, fieldId: $field, value: {singleSelectOptionId: $option}}) {
    projectV2Item { id }
  }
}";

/// The statuses `existing` option names lack, in [`OPTIONS`] order.
pub(crate) fn missing_options(existing: &[&str]) -> Vec<&'static str> {
    OPTIONS
        .iter()
        .copied()
        .filter(|wanted| !existing.contains(wanted))
        .collect()
}

/// The option set an update sends: every existing option as it is (id,
/// name, color, description), then the missing statuses appended.
pub(crate) fn options_with(existing: &[Value], missing: &[&str]) -> Vec<Value> {
    existing
        .iter()
        .map(|o| {
            json!({
                "id": o["id"],
                "name": o["name"],
                "color": o["color"].as_str().unwrap_or("GRAY"),
                "description": o["description"].as_str().unwrap_or(""),
            })
        })
        .chain(missing.iter().map(|name| new_option(name)))
        .collect()
}

fn new_option(name: &str) -> Value {
    json!({"name": name, "color": "GRAY", "description": "instrukt work record status"})
}

const NEEDS_FIELD: &str = "Needs you";
const NEEDS_DESCRIPTION: &str = "Waiting on a person; instrukt will not move it.";
const VIEWS: &str = "query($owner:String!,$number:Int!,$after:String) {
  repositoryOwner(login:$owner) { ... on ProjectV2Owner { projectV2(number:$number) {
    views(first:100,after:$after) { nodes { id name layout filter
      verticalGroupByFields(first:10) { nodes { ... on ProjectV2SingleSelectField { id } } }
    } pageInfo { hasNextPage endCursor } }
  } } }
}";
const UPDATE_VIEW: &str = "mutation($view:ID!,$layout:ProjectV2ViewLayout!,$filter:String!) {
  updateProjectV2View(input:{viewId:$view,layout:$layout,filter:$filter}) {projectV2View{id}}
}";
const DELETE_VIEW: &str = "mutation($view:ID!) {
  deleteProjectV2View(input:{viewId:$view}) {projectV2View{id}}
}";
const CLEAR_VALUE: &str = "mutation($project:ID!,$item:ID!,$field:ID!) {
  clearProjectV2ItemFieldValue(input:{projectId:$project,itemId:$item,fieldId:$field}) {projectV2Item{id}}
}";

fn unreadable(message: impl Into<String>) -> GitHubError {
    GitHubError::Decode {
        path: "project cockpit".into(),
        message: message.into(),
    }
}
struct Targets {
    project: String,
    status: Value,
    needs: Value,
    updated_id: Option<u64>,
    /// Whether resolving the fields created one or changed its options: the
    /// values cards held for them may be gone.
    repaired: bool,
}

fn field(
    gh: &GitHub,
    project: &str,
    fields: &[Value],
    kind: OwnedField,
) -> Result<(Value, bool), GitHubError> {
    let name = kind.name();
    let existing = fields.iter().find(|f| f["name"] == name);
    let options = existing
        .and_then(|f| f["options"].as_array())
        .cloned()
        .unwrap_or_default();
    let target = match kind {
        OwnedField::NeedsYou => {
            let mut option = json!({"name":"Yes","color":"RED","description":NEEDS_DESCRIPTION});
            if let Some(id) = options
                .iter()
                .find(|o| o["name"] == "Yes")
                .and_then(|o| o["id"].as_str())
            {
                option["id"] = id.into();
            }
            vec![option]
        }
        OwnedField::RecordStatus => {
            let names = options
                .iter()
                .filter_map(|o| o["name"].as_str())
                .collect::<Vec<_>>();
            options_with(&options, &missing_options(&names))
        }
    };
    match existing {
        None => Ok((
            gh.graphql(
                CREATE_FIELD,
                &json!({"project":project,"name":name,"options":target}),
            )?["createProjectV2Field"]["projectV2Field"]
                .clone(),
            true,
        )),
        Some(existing) if options == target => Ok((existing.clone(), false)),
        Some(existing) => Ok((
            gh.graphql(
                UPDATE_OPTIONS,
                &json!({"field":existing["id"],"options":target}),
            )?["updateProjectV2Field"]["projectV2Field"]
                .clone(),
            true,
        )),
    }
}
fn targets(gh: &GitHub, board: &BoardRef) -> Result<Targets, GitHubError> {
    let resolved = gh.graphql(RESOLVE, &json!({"owner":board.owner,"number":board.number}))?;
    let project = &resolved["repositoryOwner"]["projectV2"];
    let id = project["id"]
        .as_str()
        .ok_or_else(|| GitHubError::NotFound {
            path: format!("project {}/{}", board.owner, board.number),
        })?;
    let fields = project["fields"]["nodes"]
        .as_array()
        .ok_or_else(|| unreadable("missing project fields"))?;
    let (status, status_repaired) = field(gh, id, fields, OwnedField::RecordStatus)?;
    let (needs, needs_repaired) = field(gh, id, fields, OwnedField::NeedsYou)?;
    let updated_id = fields
        .iter()
        .find(|field| field["dataType"] == "UPDATED")
        .and_then(|field| field["databaseId"].as_u64());
    Ok(Targets {
        project: id.into(),
        status,
        needs,
        updated_id,
        repaired: status_repaired || needs_repaired,
    })
}
fn option_id<'a>(field: &'a Value, name: &str) -> Result<&'a str, GitHubError> {
    field["options"]
        .as_array()
        .and_then(|options| options.iter().find(|o| o["name"] == name))
        .and_then(|o| o["id"].as_str())
        .ok_or_else(|| {
            unreadable(format!(
                "field {} has no {name} option",
                field["name"].as_str().unwrap_or("unknown")
            ))
        })
}
fn field_id(field: &Value) -> Result<&str, GitHubError> {
    field["id"]
        .as_str()
        .ok_or_else(|| unreadable("field has no node id"))
}

/// Reads the numeric field IDs currently advertised by GitHub's ProjectsV2 REST
/// fields endpoint.
///
/// GitHub's `POST /orgs/{owner}/projectsV2/{number}/views` rejects any
/// `sort_by` field ID not advertised by this REST endpoint with HTTP 400
/// `unsupported_ids` — failing the entire view creation — even when GraphQL
/// exposes a `databaseId` for that field (such as built-in `Updated`).
fn supported_rest_field_ids(gh: &GitHub, board: &BoardRef) -> Result<BTreeSet<u64>, GitHubError> {
    let fields = gh.list_api(&format!(
        "/orgs/{}/projectsV2/{}/fields",
        board.owner, board.number
    ))?;
    fields
        .iter()
        .map(|field| {
            field["id"]
                .as_u64()
                .ok_or_else(|| unreadable("project REST field has no numeric id"))
        })
        .collect()
}

#[derive(Clone, Copy)]
enum OwnedView {
    Board,
    NeedsYou,
}
impl OwnedView {
    fn name(self) -> &'static str {
        match self {
            Self::Board => "Board",
            Self::NeedsYou => NEEDS_FIELD,
        }
    }
    fn layout(self) -> &'static str {
        match self {
            Self::Board => "BOARD_LAYOUT",
            Self::NeedsYou => "TABLE_LAYOUT",
        }
    }
    fn filter(self) -> &'static str {
        match self {
            Self::Board => "",
            Self::NeedsYou => "needs-you:Yes",
        }
    }
    fn matches(self, view: &Value, targets: &Targets) -> bool {
        match self {
            Self::NeedsYou => true,
            Self::Board => view["verticalGroupByFields"]["nodes"]
                .as_array()
                .is_some_and(|fields| fields.len() == 1 && fields[0]["id"] == targets.status["id"]),
        }
    }
    /// Default `sort_by` pairs for a newly created view, filtered to the
    /// numeric IDs advertised by the project's REST fields endpoint.
    ///
    /// A GraphQL-only field ID (such as built-in `Updated` while absent from
    /// REST fields) causes GitHub to reject the whole view creation with HTTP
    /// 400 `unsupported_ids`, so unsupported keys are left out while supported
    /// keys remain in order. `Needs you` uses `"asc"` because GitHub's
    /// single-select ascending sort orders marked (`Yes`) cards ahead of
    /// unmarked cards.
    fn default_sort_by(self, targets: &Targets, rest_field_ids: &BTreeSet<u64>) -> Vec<Value> {
        let needs_id = targets.needs["databaseId"]
            .as_u64()
            .filter(|id| rest_field_ids.contains(id));
        let updated_id = targets.updated_id.filter(|id| rest_field_ids.contains(id));
        let mut sort_by = Vec::new();
        if let Self::Board = self
            && let Some(id) = needs_id
        {
            sort_by.push(json!([id, "asc"]));
        }
        if let Some(id) = updated_id {
            sort_by.push(json!([id, "desc"]));
        }
        sort_by
    }
    fn create(
        self,
        gh: &GitHub,
        board: &BoardRef,
        targets: &Targets,
        rest_field_ids: &BTreeSet<u64>,
    ) -> Result<String, GitHubError> {
        let layout = match self {
            Self::Board => "board",
            Self::NeedsYou => "table",
        };
        let mut input = json!({"name":self.name(),"layout":layout,"filter":self.filter()});
        if let Self::Board = self {
            let database_id = targets.status["databaseId"].as_u64().ok_or_else(|| {
                unreadable(
                    "Record status has no REST field id; update GitHub's Projects API capability",
                )
            })?;
            input["vertical_group_by"] = json!([database_id]);
        }
        let sort_by = self.default_sort_by(targets, rest_field_ids);
        if !sort_by.is_empty() {
            input["sort_by"] = Value::Array(sort_by);
        }
        let created = gh.post_api(
            &format!("/orgs/{}/projectsV2/{}/views", board.owner, board.number),
            &input,
        )?;
        created["node_id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| unreadable("created view has no node id"))
    }
}
#[derive(Clone, Copy)]
enum OwnedField {
    RecordStatus,
    NeedsYou,
}
impl OwnedField {
    fn name(self) -> &'static str {
        match self {
            Self::RecordStatus => FIELD,
            Self::NeedsYou => NEEDS_FIELD,
        }
    }
}

/// Resolve the owned fields, creating a missing one and adding missing
/// options. Answers whether it did, which owes every card its values again.
pub(crate) fn repair_fields(gh: &GitHub, board: &BoardRef) -> Result<bool, GitHubError> {
    Ok(targets(gh, board)?.repaired)
}

/// Reconcile the owned fields and views, including on a board with no items.
pub(crate) fn configure(gh: &GitHub, board: &BoardRef) -> Result<(), GitHubError> {
    let targets = targets(gh, board)?;
    let mut views = Vec::new();
    let mut after = Value::Null;
    loop {
        let data = gh.graphql(
            VIEWS,
            &json!({"owner":board.owner,"number":board.number,"after":after}),
        )?;
        let connection = &data["repositoryOwner"]["projectV2"]["views"];
        views.extend(
            connection["nodes"]
                .as_array()
                .ok_or_else(|| unreadable("missing project views"))?
                .iter()
                .cloned(),
        );
        if connection["pageInfo"]["hasNextPage"] != true {
            break;
        }
        let cursor = connection["pageInfo"]["endCursor"].clone();
        if cursor.is_null() || cursor == after {
            return Err(unreadable("view listing has no advancing cursor"));
        }
        after = cursor;
    }
    let mut rest_field_ids: Option<BTreeSet<u64>> = None;
    for kind in [OwnedView::Board, OwnedView::NeedsYou] {
        let owned = views
            .iter()
            .filter(|v| v["name"] == kind.name())
            .collect::<Vec<_>>();
        let matching = owned
            .iter()
            .copied()
            .find(|view| kind.matches(view, &targets));
        let id = match matching {
            Some(view) => view["id"]
                .as_str()
                .ok_or_else(|| unreadable("view has no node id"))?
                .to_owned(),
            None => {
                // Discover REST-supported field IDs lazily on the first actual
                // create in this pass and reuse that set for the second view.
                let supported = match &rest_field_ids {
                    Some(ids) => ids,
                    None => rest_field_ids.insert(supported_rest_field_ids(gh, board)?),
                };
                kind.create(gh, board, &targets, supported)?
            }
        };
        let layout = kind.layout();
        let filter = kind.filter();
        if matching.is_some_and(|view| {
            view["layout"] != layout || view["filter"].as_str().unwrap_or("") != filter
        }) {
            gh.graphql(
                UPDATE_VIEW,
                &json!({"view":id,"layout":layout,"filter":filter}),
            )?;
        }
        // Column selection is available on REST creation. Keep a correct
        // replacement before removing an owned view with the wrong columns;
        // discovery on retry reconciles a lost creation acknowledgement.
        for duplicate in owned.into_iter().filter(|v| v["id"] != id) {
            let duplicate_id = duplicate["id"]
                .as_str()
                .ok_or_else(|| unreadable("owned view has no node id"))?;
            gh.graphql(DELETE_VIEW, &json!({"view":duplicate_id}))?;
        }
    }
    Ok(())
}

/// Reflect record status and the derived person-wait marker on one issue.
pub(crate) fn reflect(
    gh: &GitHub,
    board: &BoardRef,
    content: &str,
    status: &str,
    needs_you: bool,
) -> Result<String, GitHubError> {
    let targets = targets(gh, board)?;
    let item = gh.graphql(
        ADD_ITEM,
        &json!({"project":targets.project,"content":content}),
    )?["addProjectV2ItemById"]["item"]["id"]
        .as_str()
        .ok_or_else(|| unreadable("added board item has no id"))?
        .to_owned();
    gh.graphql(SET_VALUE,&json!({"project":targets.project,"item":item,"field":field_id(&targets.status)?,"option":option_id(&targets.status,status)?}))?;
    if needs_you {
        gh.graphql(SET_VALUE,&json!({"project":targets.project,"item":item,"field":field_id(&targets.needs)?,"option":option_id(&targets.needs,"Yes")?}))?;
    } else {
        gh.graphql(
            CLEAR_VALUE,
            &json!({"project":targets.project,"item":item,"field":field_id(&targets.needs)?}),
        )?;
    }
    Ok(item)
}

/// Read the configured cockpit or the account's discovery surface without setup.
pub(crate) fn inspect(gh: &GitHub, configured: Option<&BoardRef>) -> Result<(), GitHubError> {
    if let Some(board) = configured {
        let data = gh.graphql(RESOLVE, &json!({"owner":board.owner,"number":board.number}))?;
        let project = &data["repositoryOwner"]["projectV2"];
        if project["id"].as_str().is_none() || !project["fields"]["nodes"].is_array() {
            return Err(unreadable("configured board or its fields are unavailable"));
        }
    } else {
        let owner = gh.repository().split('/').next().unwrap_or_default();
        let data = gh.graphql(
            "query($owner:String!){ repositoryOwner(login:$owner){ id ... on ProjectV2Owner { projectsV2(first:1){nodes{id number title}}}}}",
            &json!({"owner":owner}),
        )?;
        let owner = &data["repositoryOwner"];
        if owner["id"].as_str().is_none() || !owner["projectsV2"]["nodes"].is_array() {
            return Err(unreadable("account project discovery is unavailable"));
        }
    }
    Ok(())
}

/// Whether GitHub's repository answer (`GET /repos/{owner}/{repo}`) says the
/// repository is public. An answer that does not say is an error, never "not
/// public".
fn is_public(repository: &Value) -> Result<bool, GitHubError> {
    if repository["private"] == true {
        return Ok(false);
    }
    match repository["visibility"].as_str() {
        Some(visibility) => Ok(visibility == "public"),
        None => Err(GitHubError::Decode {
            path: "repository".into(),
            message: "missing repository visibility".into(),
        }),
    }
}

/// Whether a failed visibility request is GitHub declining it for this
/// viewer, which setup absorbs; every other failure propagates.
fn declined(error: &GitHubError) -> bool {
    matches!(error, GitHubError::Refused { .. })
}

/// Discover the repository's cockpit before creating one. Its stable title
/// allows a retry after a lost acknowledgement to find the same resource.
/// `repository` reads the repository itself, to decide a new board's
/// visibility.
pub(crate) fn setup(
    gh: &GitHub,
    repository: &GitHub,
    configured: Option<&BoardRef>,
) -> Result<BoardRef, GitHubError> {
    if let Some(board) = configured {
        let data = gh.graphql(RESOLVE, &json!({"owner":board.owner,"number":board.number}))?;
        if data["repositoryOwner"]["projectV2"]["id"]
            .as_str()
            .is_some()
        {
            return Ok(board.clone());
        }
    }
    let owner = gh.repository().split('/').next().unwrap_or_default();
    let title = format!("instrukt: {}", gh.repository());
    let mut after = Value::Null;
    let owner_id = loop {
        let data=gh.graphql("query($owner:String!,$after:String){ repositoryOwner(login:$owner){ id ... on ProjectV2Owner { projectsV2(first:100,after:$after){nodes{id number title} pageInfo{hasNextPage endCursor}}}}}",&json!({"owner":owner,"after":after}))?;
        let node = &data["repositoryOwner"];
        if let Some(number) = node["projectsV2"]["nodes"]
            .as_array()
            .and_then(|nodes| nodes.iter().find(|n| n["title"].as_str() == Some(&title)))
            .and_then(|n| n["number"].as_u64())
        {
            return Ok(BoardRef {
                owner: owner.into(),
                number,
            });
        }
        if node["projectsV2"]["pageInfo"]["hasNextPage"] == true {
            let cursor = node["projectsV2"]["pageInfo"]["endCursor"].clone();
            if cursor.is_null() || cursor == after {
                return Err(GitHubError::Decode {
                    path: "/graphql".into(),
                    message: "project listing has no advancing cursor".into(),
                });
            }
            after = cursor;
        } else {
            break node["id"]
                .as_str()
                .ok_or_else(|| GitHubError::NotFound {
                    path: format!("project owner {owner}"),
                })?
                .to_owned();
        }
    };
    // Decided before creation, so a failed read leaves nothing behind.
    let public = is_public(&repository.read("")?)?;
    let created = gh.graphql(
        "mutation($owner:ID!,$title:String!){ createProjectV2(input:{ownerId:$owner,title:$title}){projectV2{id number}}}",
        &json!({"owner":owner_id,"title":title}),
    )?;
    let project = &created["createProjectV2"]["projectV2"];
    let created_field = |name: &str| GitHubError::Decode {
        path: "/graphql".into(),
        message: format!("created project has no {name}"),
    };
    let number = project["number"]
        .as_u64()
        .ok_or_else(|| created_field("number"))?;
    let board = BoardRef {
        owner: owner.into(),
        number,
    };
    if public {
        let id = project["id"]
            .as_str()
            .ok_or_else(|| created_field("node id"))?;
        match gh.graphql(
            "mutation($project:ID!,$public:Boolean!){ updateProjectV2(input:{projectId:$project,public:$public}){projectV2{id}}}",
            &json!({"project": id, "public": true}),
        ) {
            Ok(_) => {}
            Err(error) if declined(&error) => tracing::warn!(
                event = "work_board_left_private",
                board = %board,
                reason = %error,
                "GitHub refused to make the new board public; a project admin or organization \
                 owner can make it public in the project's settings (an organization may \
                 reserve this for its owners)"
            ),
            Err(error) => return Err(error),
        }
    }
    Ok(board)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_github_marks_private_is_not_public_whatever_its_visibility_says() {
        assert_eq!(
            is_public(&json!({"private": true, "visibility": "public"})),
            Ok(false)
        );
    }

    #[test]
    fn a_repository_whose_visibility_is_public_is_public() {
        assert_eq!(
            is_public(&json!({"private": false, "visibility": "public"})),
            Ok(true)
        );
    }

    #[test]
    fn a_repository_with_another_visibility_is_not_public() {
        assert_eq!(
            is_public(&json!({"private": false, "visibility": "internal"})),
            Ok(false)
        );
    }

    #[test]
    fn a_repository_answer_without_its_visibility_is_unreadable() {
        assert!(matches!(
            is_public(&json!({"private": false})),
            Err(GitHubError::Decode { .. })
        ));
    }

    #[test]
    fn githubs_refusal_of_the_visibility_change_is_absorbed() {
        assert!(declined(&GitHubError::Refused {
            status: 200,
            message: String::new(),
        }));
    }

    #[test]
    fn a_rate_limited_visibility_change_propagates() {
        assert!(!declined(&GitHubError::RateLimited { until: None }));
    }

    #[test]
    fn an_ordinary_graphql_failure_of_the_visibility_change_propagates() {
        assert!(!declined(&GitHubError::Status {
            method: "POST",
            path: "/graphql".into(),
            status: 200,
            message: String::new(),
        }));
    }

    #[test]
    fn a_forbidden_status_without_rate_limit_headers_propagates() {
        assert!(!declined(&GitHubError::Status {
            method: "POST",
            path: "/graphql".into(),
            status: 403,
            message: String::new(),
        }));
    }

    #[test]
    fn only_the_statuses_the_field_lacks_are_added() {
        assert_eq!(
            missing_options(&[OPTIONS[0], "custom", OPTIONS[3]]),
            vec![OPTIONS[1], OPTIONS[2], OPTIONS[4]]
        );
        assert!(missing_options(&OPTIONS).is_empty());
    }

    #[test]
    fn an_option_update_keeps_every_existing_option_first_and_unchanged() {
        let existing =
            vec![json!({"id": "o1", "name": "custom", "color": "RED", "description": "theirs"})];
        let sent = options_with(&existing, &["active"]);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["id"], existing[0]["id"]);
        assert_eq!(sent[0]["name"], existing[0]["name"]);
        assert_eq!(sent[0]["color"], existing[0]["color"]);
        assert_eq!(sent[1]["name"], OPTIONS[0]);
    }

    #[test]
    fn default_sort_by_applies_only_rest_supported_fields_in_order() {
        let targets = Targets {
            project: "PVT_1".into(),
            status: json!({"id": "PVTF_10", "databaseId": 10, "name": FIELD}),
            needs: json!({"id": "PVTF_20", "databaseId": 20, "name": NEEDS_FIELD}),
            updated_id: Some(30),
            repaired: false,
        };
        let both = BTreeSet::from([10, 20, 30]);
        assert_eq!(
            OwnedView::Board.default_sort_by(&targets, &both),
            vec![json!([20, "asc"]), json!([30, "desc"])]
        );
        assert_eq!(
            OwnedView::NeedsYou.default_sort_by(&targets, &both),
            vec![json!([30, "desc"])]
        );

        let needs_only = BTreeSet::from([10, 20]);
        assert_eq!(
            OwnedView::Board.default_sort_by(&targets, &needs_only),
            vec![json!([20, "asc"])]
        );
        assert!(
            OwnedView::NeedsYou
                .default_sort_by(&targets, &needs_only)
                .is_empty()
        );

        let updated_only = BTreeSet::from([10, 30]);
        assert_eq!(
            OwnedView::Board.default_sort_by(&targets, &updated_only),
            vec![json!([30, "desc"])]
        );
        assert_eq!(
            OwnedView::NeedsYou.default_sort_by(&targets, &updated_only),
            vec![json!([30, "desc"])]
        );

        let neither = BTreeSet::from([10]);
        assert!(
            OwnedView::Board
                .default_sort_by(&targets, &neither)
                .is_empty()
        );
        assert!(
            OwnedView::NeedsYou
                .default_sort_by(&targets, &neither)
                .is_empty()
        );

        // Missing optional GraphQL IDs omit only that sort even if REST has IDs.
        let missing_graphql_ids = Targets {
            project: "PVT_1".into(),
            status: json!({"id": "PVTF_10", "databaseId": 10, "name": FIELD}),
            needs: json!({"id": "PVTF_20", "name": NEEDS_FIELD}),
            updated_id: None,
            repaired: false,
        };
        assert!(
            OwnedView::Board
                .default_sort_by(&missing_graphql_ids, &both)
                .is_empty()
        );
        assert!(
            OwnedView::NeedsYou
                .default_sort_by(&missing_graphql_ids, &both)
                .is_empty()
        );
    }
}
