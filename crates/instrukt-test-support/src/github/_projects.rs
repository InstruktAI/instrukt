//! GitHub projects (v2) over GraphQL: exactly the documents the work
//! record sends.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::_model::{State, actor};
use super::_serve::Reply;
use super::{FakeGitHub, FixtureError, Result};

/// A GitHub project of an owner.
pub(super) struct Project {
    database_id: u64,
    id: String,
    pub(super) owner: String,
    pub(super) number: u64,
    title: String,
    /// Whether the project is public; GitHub creates projects private.
    public: bool,
    /// Whether REST `GET /orgs/{owner}/projectsV2/{number}/fields` advertises
    /// built-in `Updated` (GitHub omits it from REST fields today while still
    /// returning its ID in GraphQL).
    pub(super) rest_updated_field: bool,
    /// Optional project-scoped page-size cap for REST `fields` pagination.
    pub(super) rest_fields_page_size: Option<usize>,
    pub(super) fields: Vec<ProjectField>,
    items: Vec<ProjectItem>,
    views: Vec<Value>,
    workflows: Vec<Value>,
}

impl Project {
    /// A new project as GitHub creates it: private, empty.
    fn new(database_id: u64, owner: String, number: u64, title: String) -> Self {
        Self {
            id: format!("PVT_{database_id}"),
            database_id,
            owner,
            number,
            title,
            public: false,
            rest_updated_field: false,
            rest_fields_page_size: None,
            fields: Vec::new(),
            items: Vec::new(),
            views: Vec::new(),
            workflows: Vec::new(),
        }
    }

    /// The built-in Updated field exists before custom fields are created.
    pub(super) fn updated_field_id(&self) -> u64 {
        self.database_id
    }

    /// The numeric field IDs currently advertised by GitHub's ProjectsV2 REST
    /// fields endpoint (`GET /orgs/{owner}/projectsV2/{number}/fields`).
    pub(super) fn rest_fields(&self) -> Vec<Value> {
        let mut out: Vec<Value> = self
            .fields
            .iter()
            .map(|f| {
                json!({
                    "id": f.database_id,
                    "node_id": f.id,
                    "name": f.name,
                    "data_type": if f.single_select { "single_select" } else { "text" },
                })
            })
            .collect();
        if self.rest_updated_field {
            out.push(json!({
                "id": self.updated_field_id(),
                "name": "Updated",
                "data_type": "updated",
            }));
        }
        out
    }

    pub(super) fn has_rest_field_id(&self, id: u64) -> bool {
        self.fields.iter().any(|f| f.database_id == id)
            || (self.rest_updated_field && self.updated_field_id() == id)
    }

    fn field_details(&self) -> Vec<Value> {
        let mut fields = self
            .fields
            .iter()
            .map(ProjectField::json)
            .collect::<Vec<_>>();
        fields.push(
            json!({"name":"Updated","dataType":"UPDATED","databaseId":self.updated_field_id()}),
        );
        fields
    }

    /// Stores a new view as GitHub numbers it: one past the highest number
    /// the project's views hold. Returns the stored view.
    pub(super) fn add_view(
        &mut self,
        id: u64,
        name: Value,
        layout: Value,
        filter: &str,
        vertical_group_by: Value,
        sort_by: Value,
    ) -> Value {
        let number = self
            .views
            .iter()
            .filter_map(|v| v["number"].as_u64())
            .max()
            .unwrap_or(0)
            + 1;
        let view = json!({"id":id,"node_id":format!("PVTV_{id}"),"number":number,"name":name,"layout":layout,"filter":filter,"vertical_group_by":vertical_group_by,"sort_by":sort_by});
        self.views.push(view.clone());
        view
    }
}

/// A single-select field (other field types are seeded as fields without
/// options and are never served as single-select).
pub(super) struct ProjectField {
    pub(super) database_id: u64,
    pub(super) id: String,
    name: String,
    single_select: bool,
    options: Vec<FieldOption>,
}

struct FieldOption {
    id: String,
    name: String,
    color: String,
    description: String,
}

struct ProjectItem {
    id: String,
    /// The node id of the issue the item shows.
    content: String,
    /// Field id → option id.
    values: BTreeMap<String, String>,
}

impl FieldOption {
    fn json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "color": self.color, "description": self.description})
    }
}

impl ProjectField {
    fn json(&self) -> Value {
        if self.single_select {
            json!({"id": self.id, "databaseId": self.database_id, "name": self.name, "options": self.options.iter().map(FieldOption::json).collect::<Vec<_>>()})
        } else {
            // Not a single-select field: the inline fragment selects nothing.
            json!({})
        }
    }
}

impl FakeGitHub {
    /// The project numbers visible on an account.
    pub fn project_numbers(&self, owner: &str) -> Result<Vec<u64>> {
        Ok(self
            .lock()?
            .projects
            .iter()
            .filter(|project| project.owner == owner)
            .map(|project| project.number)
            .collect())
    }

    /// Sets account project-discovery availability at the API boundary.
    pub fn set_project_discovery_available(&self, available: bool) -> Result<()> {
        self.lock()?.project_discovery_available = available;
        Ok(())
    }

    /// Adds the project `<owner>/<number>`.
    pub fn add_project(&self, owner: &str, number: u64) -> Result<&Self> {
        let mut state = self.lock()?;
        let id = state.next_id();
        state
            .projects
            .push(Project::new(id, owner.to_owned(), number, String::new()));
        Ok(self)
    }

    /// Whether project `<owner>/<number>` is public.
    pub fn project_public(&self, owner: &str, number: u64) -> Result<bool> {
        Ok(self
            .lock()?
            .projects
            .iter()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .public)
    }

    /// Changes project `<owner>/<number>`'s visibility, as a maintainer
    /// does in the project's settings.
    pub fn set_project_public(&self, owner: &str, number: u64, public: bool) -> Result<()> {
        self.lock()?
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .public = public;
        Ok(())
    }

    /// Makes GitHub refuse this viewer's project visibility changes, as an
    /// organization that reserves them for its owners does.
    pub fn set_project_visibility_refused(&self, refused: bool) -> Result<()> {
        self.lock()?.project_visibility_refused = refused;
        Ok(())
    }

    /// Controls whether REST `GET /orgs/{owner}/projectsV2/{number}/fields`
    /// advertises (and `POST .../views` accepts) the built-in `Updated` field.
    pub fn set_project_rest_updated_field(
        &self,
        owner: &str,
        number: u64,
        enabled: bool,
    ) -> Result<()> {
        self.lock()?
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .rest_updated_field = enabled;
        Ok(())
    }

    /// Caps the page size of REST `GET /orgs/{owner}/projectsV2/{number}/fields`
    /// for one project so multi-page `Link` traversal can be tested without
    /// altering the GraphQL field set.
    pub fn set_project_rest_fields_page_size(
        &self,
        owner: &str,
        number: u64,
        per_page: Option<usize>,
    ) -> Result<()> {
        self.lock()?
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .rest_fields_page_size = per_page;
        Ok(())
    }

    /// Adds a field to project `<owner>/<number>`: a single-select field
    /// with `options`, or, with `None`, a field of another type.
    pub fn add_project_field(
        &self,
        owner: &str,
        number: u64,
        name: &str,
        options: Option<&[&str]>,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let field_id = state.next_id();
        let mut made = Vec::new();
        for option in options.unwrap_or_default() {
            made.push(FieldOption {
                id: format!("OPT_{}", state.next_id()),
                name: (*option).to_owned(),
                color: "BLUE".into(),
                description: String::new(),
            });
        }
        let project = state
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?;
        project.fields.push(ProjectField {
            id: format!("PVTF_{field_id}"),
            database_id: field_id,
            name: name.to_owned(),
            single_select: options.is_some(),
            options: made,
        });
        Ok(())
    }

    pub fn remove_project_field(&self, owner: &str, number: u64, name: &str) -> Result<()> {
        let mut state = self.lock()?;
        state
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .fields
            .retain(|f| f.name != name);
        Ok(())
    }
    pub fn clear_project_items(&self, owner: &str, number: u64) -> Result<()> {
        let mut state = self.lock()?;
        state
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .items
            .clear();
        Ok(())
    }
    pub fn seed_project_view(
        &self,
        owner: &str,
        number: u64,
        name: &str,
        layout: &str,
        filter: &str,
        columns: &[&str],
    ) -> Result<()> {
        let mut state = self.lock()?;
        let id = state.next_id();
        let project = state
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?;
        let fields = columns
            .iter()
            .map(|name| {
                Ok(project
                    .fields
                    .iter()
                    .find(|f| f.name == *name)
                    .ok_or(FixtureError::Invalid("missing column field"))?
                    .database_id)
            })
            .collect::<Result<Vec<_>>>()?;
        project.add_view(
            id,
            json!(name),
            json!(layout),
            filter,
            json!(fields),
            json!([]),
        );
        Ok(())
    }
    pub fn edit_project_view(
        &self,
        owner: &str,
        number: u64,
        name: &str,
        patch: &Value,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let view = state
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .views
            .iter_mut()
            .find(|v| v["name"] == name)
            .ok_or(FixtureError::Invalid(
                "edit_project_view: missing or invalid seed",
            ))?;
        for (key, value) in patch.as_object().ok_or(FixtureError::Invalid(
            "edit_project_view: missing or invalid seed",
        ))? {
            view[key] = value.clone();
        }
        Ok(())
    }
    pub fn remove_project_view(&self, owner: &str, number: u64, name: &str) -> Result<()> {
        self.lock()?
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .views
            .retain(|v| v["name"] != name);
        Ok(())
    }
    pub fn project_views(&self, owner: &str, number: u64) -> Result<Vec<Value>> {
        Ok(self
            .lock()?
            .projects
            .iter()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .views
            .clone())
    }
    pub fn project_field_details(&self, owner: &str, number: u64) -> Result<Vec<Value>> {
        Ok(self
            .lock()?
            .projects
            .iter()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .field_details())
    }
    pub fn drift_project_options(
        &self,
        owner: &str,
        number: u64,
        name: &str,
        extra: &str,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let extra_id = format!("OPT_{}", state.next_id());
        let field = state
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .fields
            .iter_mut()
            .find(|f| f.name == name)
            .ok_or(FixtureError::Invalid(
                "drift_project_options: missing or invalid seed",
            ))?;
        for option in &mut field.options {
            option.color = "BLUE".into();
            option.description = "drifted".into();
        }
        field.options.push(FieldOption {
            id: extra_id,
            name: extra.into(),
            color: "BLUE".into(),
            description: String::new(),
        });
        Ok(())
    }
    pub fn seed_project_workflow(&self, owner: &str, number: u64, workflow: Value) -> Result<()> {
        self.lock()?
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .workflows
            .push(workflow);
        Ok(())
    }
    pub fn project_workflows(&self, owner: &str, number: u64) -> Result<Vec<Value>> {
        Ok(self
            .lock()?
            .projects
            .iter()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?
            .workflows
            .clone())
    }
    /// A project's fields, each with its option names, in order.
    pub fn project_fields(&self, owner: &str, number: u64) -> Result<Vec<(String, Vec<String>)>> {
        let state = self.lock()?;
        let project = state
            .projects
            .iter()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?;
        Ok(project
            .fields
            .iter()
            .map(|f| {
                (
                    f.name.clone(),
                    f.options.iter().map(|o| o.name.clone()).collect(),
                )
            })
            .collect())
    }

    /// Moves the card of issue node `content` to `option` of `field`, as a
    /// person dragging it on the board does.
    pub fn move_card(
        &self,
        owner: &str,
        number: u64,
        content: &str,
        field: &str,
        option: &str,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let project = state
            .projects
            .iter_mut()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?;
        let field = project
            .fields
            .iter()
            .find(|f| f.name == field)
            .ok_or(FixtureError::Invalid("move_card: missing or invalid seed"))?;
        let option = field
            .options
            .iter()
            .find(|o| o.name == option)
            .ok_or(FixtureError::Invalid("move_card: missing or invalid seed"))?;
        let (field, option) = (field.id.clone(), option.id.clone());
        let item = project
            .items
            .iter_mut()
            .find(|i| i.content == content)
            .ok_or(FixtureError::Invalid("move_card: missing or invalid seed"))?;
        item.values.insert(field, option);
        Ok(())
    }

    /// A project's items: the issue node id each shows, and each set field
    /// as (field name, option name).
    pub fn project_items(&self, owner: &str, number: u64) -> Result<Vec<super::ProjectCard>> {
        let state = self.lock()?;
        let project = state
            .projects
            .iter()
            .find(|p| p.owner == owner && p.number == number)
            .ok_or(FixtureError::Invalid("missing project"))?;
        Ok(project
            .items
            .iter()
            .map(|item| {
                let values = item
                    .values
                    .iter()
                    .filter_map(|(field, option)| {
                        let field = project.fields.iter().find(|f| &f.id == field)?;
                        let option = field.options.iter().find(|o| &o.id == option)?;
                        Some((field.name.clone(), option.name.clone()))
                    })
                    .collect();
                (item.content.clone(), values)
            })
            .collect())
    }
}

fn graphql_error(message: &str) -> Reply {
    Reply::ok(json!({"data": null, "errors": [{"message": message}]}))
}

fn field_payload(field: &ProjectField) -> Value {
    field.json()
}

/// The value `query` gives `field` in the `input` object of its
/// `mutation(input:{...})` call, as GitHub reads it: a `$variable` resolved
/// from `vars`, or a literal. `None` when that input does not set the field.
fn input_field(query: &str, mutation: &str, field: &str, vars: &Value) -> Option<Value> {
    let call = &query[query.find(&format!("{mutation}("))?..];
    let input = &call[call.find('{')? + 1..];
    let input = &input[..input.find('}')?];
    input.split(',').find_map(|entry| {
        let (name, value) = entry.split_once(':')?;
        if name.trim() != field {
            return None;
        }
        let value = value.trim();
        match value.strip_prefix('$') {
            Some(variable) => Some(vars[variable].clone()),
            None => serde_json::from_str(value).ok(),
        }
    })
}

/// Serves the GraphQL documents the work record sends; any other document
/// is an error.
pub(super) fn graphql(state: &mut State, input: &Value) -> Result<Reply> {
    let query = input["query"].as_str().unwrap_or_default();
    let vars = &input["variables"];
    if query.contains("viewer { id login databaseId }") {
        let bot = actor(&state.login);
        return Ok(Reply::ok(
            json!({"data":{"viewer":{"id":bot["node_id"],"databaseId":bot["id"],"login":bot["login"]}}}),
        ));
    }
    if query.contains("projectsV2(first:") {
        if !state.project_discovery_available {
            return Ok(graphql_error("project discovery is unavailable"));
        }
        let owner = vars["owner"]
            .as_str()
            .ok_or(FixtureError::Invalid("missing project owner"))?;
        let nodes = state
            .projects
            .iter()
            .filter(|p| p.owner == owner)
            .map(|p| json!({"id":p.id,"number":p.number,"title":p.title}))
            .collect::<Vec<_>>();
        return Ok(Reply::ok(
            json!({"data":{"repositoryOwner":{"id":format!("OWNER_{owner}"),"projectsV2":{"nodes":nodes,"pageInfo":{"hasNextPage":false}}}}}),
        ));
    }
    if query.contains("createProjectV2(input:") {
        let has_repo_access = state
            .active_token
            .as_deref()
            .and_then(|t| state.tokens.get(t))
            .is_none_or(|(_, _, has_repo)| *has_repo);
        if query.contains("repositoryId") && !has_repo_access {
            return Ok(graphql_error("Resource not accessible by integration"));
        }
        let owner = vars["owner"]
            .as_str()
            .ok_or(FixtureError::Invalid("missing owner ID"))?
            .trim_start_matches("OWNER_")
            .to_owned();
        let number = state
            .projects
            .iter()
            .filter(|p| p.owner == owner)
            .map(|p| p.number)
            .max()
            .unwrap_or(0)
            + 1;
        let id = state.next_id();
        state.projects.push(Project::new(
            id,
            owner,
            number,
            vars["title"]
                .as_str()
                .ok_or(FixtureError::Invalid("missing project title"))?
                .into(),
        ));
        return Ok(Reply::ok(
            json!({"data":{"createProjectV2":{"projectV2":{"id":format!("PVT_{id}"),"number":number}}}}),
        ));
    }
    if query.contains("updateProjectV2(input:") {
        let public = input_field(query, "updateProjectV2", "public", vars);
        if public.is_some() && state.project_visibility_refused {
            // What GitHub was observed to answer an App the organization's
            // visibility policy does not admit.
            return Ok(Reply::ok(
                json!({"data": {"updateProjectV2": null}, "errors": [{
                    "type": "FORBIDDEN",
                    "path": ["updateProjectV2"],
                    "message": "Viewer not authorized to change project visibility",
                }]}),
            ));
        }
        let Some(project) = state
            .projects
            .iter_mut()
            .find(|p| vars["project"] == p.id.as_str())
        else {
            return Ok(graphql_error("no such project"));
        };
        if let Some(public) = public.as_ref().and_then(Value::as_bool) {
            project.public = public;
        }
        return Ok(Reply::ok(
            json!({"data": {"updateProjectV2": {"projectV2": {"id": project.id}}}}),
        ));
    }
    if query.contains("views(first:") {
        let project = state
            .projects
            .iter()
            .find(|p| {
                Some(p.owner.as_str()) == vars["owner"].as_str()
                    && Some(p.number) == vars["number"].as_u64()
            })
            .ok_or(FixtureError::Invalid("missing project for views"))?;
        let offset = vars["after"]
            .as_str()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let nodes = project.views.iter().skip(offset).take(100).map(|view| {
            let columns = view["vertical_group_by"].as_array().ok_or(FixtureError::Invalid("missing view columns"))?;
            let fields = columns.iter()
                .filter_map(|id| project.fields.iter().find(|field| Some(field.database_id) == id.as_u64()))
                .map(|field| json!({"id":field.id})).collect::<Vec<_>>();
            let layout = match view["layout"].as_str().ok_or(FixtureError::Invalid("missing view layout"))? {
                "board" => "BOARD_LAYOUT",
                "table" => "TABLE_LAYOUT",
                _ => "ROADMAP_LAYOUT",
            };
            Ok(json!({
                "id":view["node_id"], "name":view["name"], "number":view["number"],
                "filter":view["filter"], "layout":layout, "verticalGroupByFields":{"nodes":fields}
            }))
        }).collect::<Result<Vec<_>>>()?;
        let more = offset + 100 < project.views.len();
        return Ok(Reply::ok(
            json!({"data":{"repositoryOwner":{"projectV2":{"id":project.id,"views":{"nodes":nodes,"pageInfo":{"hasNextPage":more,"endCursor":(offset+100).to_string()}}}}}}),
        ));
    }
    if query.contains("updateProjectV2View(") {
        let Some(view) = state
            .projects
            .iter_mut()
            .flat_map(|p| &mut p.views)
            .find(|v| v["node_id"] == vars["view"])
        else {
            return Ok(graphql_error("no such view"));
        };
        if let Some(layout) = vars.get("layout") {
            view["layout"] = if layout == "BOARD_LAYOUT" {
                "board"
            } else {
                "table"
            }
            .into();
        }
        if let Some(filter) = vars.get("filter") {
            view["filter"] = filter.clone();
        }
        return Ok(Reply::ok(
            json!({"data":{"updateProjectV2View":{"projectV2View":{"id":view["node_id"]}}}}),
        ));
    }
    if query.contains("deleteProjectV2View(") {
        for project in &mut state.projects {
            project.views.retain(|v| v["node_id"] != vars["view"]);
        }
        return Ok(Reply::ok(
            json!({"data":{"deleteProjectV2View":{"projectV2View":{"id":vars["view"]}}}}),
        ));
    }
    if query.contains("deleteProjectV2Workflow(") {
        for project in &mut state.projects {
            project.workflows.retain(|v| v["id"] != vars["workflow"]);
        }
        return Ok(Reply::ok(
            json!({"data":{"deleteProjectV2Workflow":{"deletedWorkflowId":vars["workflow"]}}}),
        ));
    }
    if query.contains("repositoryOwner") {
        let owner = vars["owner"].as_str().unwrap_or_default();
        let number = vars["number"].as_u64().unwrap_or_default();
        let project = state
            .projects
            .iter()
            .find(|p| p.owner == owner && p.number == number)
            .map(|p| json!({"id": p.id, "fields": {"nodes": p.field_details()}}));
        return Ok(Reply::ok(
            json!({"data": {"repositoryOwner": {"projectV2": project}}}),
        ));
    }
    if query.contains("createProjectV2Field") {
        let field_id = state.next_id();
        let mut options = Vec::new();
        for option in vars["options"].as_array().cloned().unwrap_or_default() {
            options.push(FieldOption {
                id: format!("OPT_{}", state.next_id()),
                name: option["name"].as_str().unwrap_or_default().to_owned(),
                color: option["color"].as_str().unwrap_or("GRAY").to_owned(),
                description: option["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            });
        }
        let Some(project) = state
            .projects
            .iter_mut()
            .find(|p| vars["project"] == p.id.as_str())
        else {
            return Ok(graphql_error("no such project"));
        };
        project.fields.push(ProjectField {
            id: format!("PVTF_{field_id}"),
            database_id: field_id,
            name: vars["name"].as_str().unwrap_or_default().to_owned(),
            single_select: true,
            options,
        });
        let payload = project.fields.last().map(field_payload).unwrap_or_default();
        return Ok(Reply::ok(
            json!({"data": {"createProjectV2Field": {"projectV2Field": payload}}}),
        ));
    }
    if query.contains("updateProjectV2Field(") {
        let inputs = vars["options"].as_array().cloned().unwrap_or_default();
        let mut fresh = Vec::new();
        for _ in &inputs {
            fresh.push(format!("OPT_{}", state.next_id()));
        }
        let field = state
            .projects
            .iter_mut()
            .flat_map(|p| p.fields.iter_mut())
            .find(|f| vars["field"] == f.id.as_str());
        let Some(field) = field else {
            return Ok(graphql_error("no such field"));
        };
        // GitHub replaces the option set; an option sent with its id keeps
        // it.
        field.options = inputs
            .iter()
            .zip(fresh)
            .map(|(option, fresh)| FieldOption {
                id: option["id"].as_str().map_or(fresh, str::to_owned),
                name: option["name"].as_str().unwrap_or_default().to_owned(),
                color: option["color"].as_str().unwrap_or("GRAY").to_owned(),
                description: option["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            })
            .collect();
        let payload = field_payload(field);
        return Ok(Reply::ok(
            json!({"data": {"updateProjectV2Field": {"projectV2Field": payload}}}),
        ));
    }
    if query.contains("addProjectV2ItemById") {
        let item_id = format!("PVTI_{}", state.next_id());
        let content = vars["content"].as_str().unwrap_or_default().to_owned();
        let Some(project) = state
            .projects
            .iter_mut()
            .find(|p| vars["project"] == p.id.as_str())
        else {
            return Ok(graphql_error("no such project"));
        };
        let id = match project.items.iter().find(|i| i.content == content) {
            Some(existing) => existing.id.clone(),
            None => {
                project.items.push(ProjectItem {
                    id: item_id.clone(),
                    content,
                    values: BTreeMap::new(),
                });
                item_id
            }
        };
        return Ok(Reply::ok(
            json!({"data": {"addProjectV2ItemById": {"item": {"id": id}}}}),
        ));
    }
    if query.contains("clearProjectV2ItemFieldValue(") {
        let Some(item) = state
            .projects
            .iter_mut()
            .find(|p| Some(p.id.as_str()) == vars["project"].as_str())
            .and_then(|p| {
                p.items
                    .iter_mut()
                    .find(|i| Some(i.id.as_str()) == vars["item"].as_str())
            })
        else {
            return Ok(graphql_error("no such item"));
        };
        item.values.remove(
            vars["field"]
                .as_str()
                .ok_or(FixtureError::Invalid("missing item field"))?,
        );
        return Ok(Reply::ok(
            json!({"data":{"clearProjectV2ItemFieldValue":{"projectV2Item":{"id":item.id}}}}),
        ));
    }
    if query.contains("updateProjectV2ItemFieldValue") {
        let Some(project) = state
            .projects
            .iter_mut()
            .find(|p| vars["project"] == p.id.as_str())
        else {
            return Ok(graphql_error("no such project"));
        };
        let Some(item) = project
            .items
            .iter_mut()
            .find(|i| vars["item"] == i.id.as_str())
        else {
            return Ok(graphql_error("no such item"));
        };
        item.values.insert(
            vars["field"].as_str().unwrap_or_default().to_owned(),
            vars["option"].as_str().unwrap_or_default().to_owned(),
        );
        let id = item.id.clone();
        return Ok(Reply::ok(
            json!({"data": {"updateProjectV2ItemFieldValue": {"projectV2Item": {"id": id}}}}),
        ));
    }
    if query.contains("userContentEdits") {
        return Ok(user_content_edits_graphql(state, vars));
    }
    if query.contains("... on PullRequestReview") && query.contains("updatedAt") {
        return Ok(pr_reviews_updated_at_graphql(state, vars));
    }
    Ok(graphql_error(
        "the fake GitHub does not serve this document",
    ))
}

fn pr_reviews_updated_at_graphql(state: &State, vars: &Value) -> Reply {
    let ids = vars["ids"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut nodes = Vec::with_capacity(ids.len());
    for id_val in ids {
        let Some(node_id) = id_val.as_str() else {
            nodes.push(Value::Null);
            continue;
        };
        let mut resolved = Value::Null;
        if let Some(id) = node_id
            .strip_prefix("PRR_")
            .and_then(|s| s.parse::<u64>().ok())
        {
            for repo in state.repos.values() {
                if let Some(review) = repo.issues.values().find_map(|issue| {
                    issue
                        .pull
                        .as_ref()?
                        .reviews
                        .iter()
                        .find(|r| r["id"].as_u64() == Some(id))
                }) {
                    let updated_at = repo
                        .review_updated_at
                        .get(&id)
                        .map(String::as_str)
                        .or_else(|| review["submitted_at"].as_str())
                        .unwrap_or_default();
                    resolved = json!({
                        "id": node_id,
                        "updatedAt": updated_at,
                    });
                    break;
                }
            }
        }
        nodes.push(resolved);
    }
    Reply::ok(json!({"data": {"nodes": nodes}}))
}

fn user_content_edits_graphql(state: &State, vars: &Value) -> Reply {
    let Some(node_id) = vars["id"].as_str() else {
        return Reply::ok(json!({"data": {"node": Value::Null}}));
    };
    let mut found: Option<(String, Vec<Option<String>>, usize)> = None;
    for repo in state.repos.values() {
        let page_size = repo.comment_edits_page_size.unwrap_or(100).max(1);
        let edits = repo.comment_edits.get(node_id).cloned().unwrap_or_default();
        if let Some(id) = node_id
            .strip_prefix("IC_")
            .and_then(|s| s.parse::<u64>().ok())
            && let Some(comment) = repo.comments.get(&id)
        {
            found = Some((comment.login.clone(), edits, page_size));
            break;
        }
        if let Some(id) = node_id
            .strip_prefix("PRRC_")
            .and_then(|s| s.parse::<u64>().ok())
            && let Some(comment) = repo.pull_comments.get(&id)
        {
            found = Some((comment.login.clone(), edits, page_size));
            break;
        }
        if let Some(id) = node_id
            .strip_prefix("PRR_")
            .and_then(|s| s.parse::<u64>().ok())
            && let Some(review) = repo.issues.values().find_map(|issue| {
                issue
                    .pull
                    .as_ref()?
                    .reviews
                    .iter()
                    .find(|r| r["id"].as_u64() == Some(id))
            })
            && let Some(login) = review["user"]["login"].as_str()
        {
            found = Some((login.to_owned(), edits, page_size));
            break;
        }
    }
    let Some((author_login, edits, page_size)) = found else {
        return Reply::ok(json!({"data": {"node": Value::Null}}));
    };
    let gql_actor = |login: &str| {
        let lower = login.to_ascii_lowercase();
        let has_bot_suffix = lower.ends_with("[bot]");
        let is_bot = state
            .accounts
            .get(login)
            .is_some_and(|k| k.eq_ignore_ascii_case("Bot"))
            || has_bot_suffix;
        // Real GitHub GraphQL returns `Bot` actor logins without the `[bot]` suffix.
        let gql_login = if is_bot && has_bot_suffix {
            &login[..login.len() - "[bot]".len()]
        } else {
            login
        };
        json!({
            "__typename": if is_bot { "Bot" } else { "User" },
            "login": gql_login,
        })
    };
    let offset = vars["cursor"]
        .as_str()
        .and_then(|c| c.parse::<usize>().ok())
        .unwrap_or(0);
    let slice: Vec<&Option<String>> = edits.iter().skip(offset).take(page_size).collect();
    let next_offset = offset + slice.len();
    let has_next = next_offset < edits.len();
    let end_cursor = if slice.is_empty() {
        Value::Null
    } else {
        Value::String(next_offset.to_string())
    };
    let nodes: Vec<Value> = slice
        .into_iter()
        .map(|editor| match editor {
            Some(login) => json!({"editor": gql_actor(login)}),
            None => json!({"editor": Value::Null}),
        })
        .collect();
    Reply::ok(json!({
        "data": {
            "node": {
                "author": gql_actor(&author_login),
                "userContentEdits": {
                    "pageInfo": {
                        "hasNextPage": has_next,
                        "endCursor": end_cursor,
                    },
                    "nodes": nodes,
                }
            }
        }
    }))
}
