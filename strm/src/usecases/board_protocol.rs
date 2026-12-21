use std::{collections::BTreeMap, io};

use crate::{
    core::yaml::{self, Value},
    ports::GitHub,
};

const TEAM_PATH: &str = ".strm/team.yml";
const TEAM_MAX: u64 = 8192;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Context {
    pub repo: String,
    pub project: String,
    pub login: String,
    pub members: Vec<String>,
    pub project_id: String,
    pub status_field: String,
    pub status_options: BTreeMap<String, String>,
}

pub(crate) fn require_private(gh: &dyn GitHub, repo: &str) -> io::Result<()> {
    let (owner, name) = split_repo(repo)?;
    let response = gh.rest("GET", &format!("repos/{owner}/{name}"), None, false)?;
    if required_string(&response, "full_name")?.eq_ignore_ascii_case(repo)
        && get(&response, "private").and_then(boolean) == Some(true)
    {
        Ok(())
    } else {
        Err(invalid(
            "board repository must match the configured private GitHub repository",
        ))
    }
}
pub(crate) fn require_team_file(gh: &dyn GitHub, repo: &str, project: &str) -> io::Result<Value> {
    let (owner, name) = split_repo(repo)?;
    let repository = gh.rest("GET", &format!("repos/{owner}/{name}"), None, false)?;
    let full_name = required_string(&repository, "full_name")?;
    if !full_name.eq_ignore_ascii_case(repo)
        || get(&repository, "private").and_then(boolean) != Some(true)
    {
        return Err(invalid(
            "board repository must match the configured private GitHub repository; GitHub was not changed",
        ));
    }
    let (login, members) = audited_team(gh, full_name, project)?;
    if !members
        .iter()
        .any(|member| member.eq_ignore_ascii_case(&login))
    {
        return Err(invalid(
            "The signed-in account is not listed in .strm/team.yml; GitHub was not changed",
        ));
    }
    let account =
        get(&repository, "owner").ok_or_else(|| invalid("GitHub omitted the repository owner"))?;
    if !required_string(account, "login")?.eq_ignore_ascii_case(owner) {
        return Err(invalid(
            "GitHub repository owner did not match the setup target",
        ));
    }
    Ok(object([
        (
            "repo_id",
            Value::String(required_string(&repository, "node_id")?.into()),
        ),
        (
            "owner_id",
            Value::String(required_string(account, "node_id")?.into()),
        ),
    ]))
}

fn audited_team(gh: &dyn GitHub, repo: &str, project: &str) -> io::Result<(String, Vec<String>)> {
    let login = required_string(&gh.rest("GET", "user", None, false)?, "login")?.to_owned();
    let file = gh
        .rest(
            "GET",
            &format!("repos/{repo}/contents/{TEAM_PATH}"),
            None,
            false,
        )
        .map_err(|_| invalid(".strm/team.yml is missing or unreadable on the default branch"))?;
    let size = get(&file, "size")
        .and_then(unsigned)
        .filter(|size| (1..=TEAM_MAX).contains(size));
    if get(&file, "type").and_then(string) != Some("file")
        || get(&file, "encoding").and_then(string) != Some("base64")
        || size.is_none()
    {
        return Err(invalid(
            ".strm/team.yml must be a small regular YAML file on the default branch",
        ));
    }
    let encoded = required_string(&file, "content")?;
    if encoded.len() as u64 > TEAM_MAX * 2 {
        return Err(invalid(".strm/team.yml exceeds the size limit"));
    }
    let decoded = decode_base64(encoded.trim())?;
    if Some(decoded.len() as u64) != size {
        return Err(invalid(
            ".strm/team.yml size did not match the GitHub response",
        ));
    }
    let team = yaml::parse_bytes(&decoded)
        .map_err(|_| invalid(".strm/team.yml must be valid UTF-8 YAML"))?;
    let members = team_members(&team)?;
    if get(&team, "project").and_then(string) != Some(project) {
        return Err(invalid(
            ".strm/team.yml names a different project; rejoin it in strm setup",
        ));
    }
    Ok((login, members))
}

pub(crate) fn context(gh: &dyn GitHub, repo: &str, project: &str) -> io::Result<Context> {
    let (owner, name) = split_repo(repo)?;
    if project.trim().is_empty() || project.len() > 80 || project.chars().any(char::is_control) {
        return Err(invalid("invalid board project title"));
    }
    let repository = gh.rest("GET", &format!("repos/{owner}/{name}"), None, false)?;
    let full_name = required_string(&repository, "full_name")?.to_owned();
    if !full_name.eq_ignore_ascii_case(repo)
        || get(&repository, "private").and_then(boolean) != Some(true)
    {
        return Err(invalid(
            "board repository must match the configured private GitHub repository",
        ));
    }
    let (login, members) = audited_team(gh, &full_name, project)?;
    let (owner, name) = split_repo(&full_name)?;
    let variables = vars([
        ("owner", Value::String(owner.into())),
        ("name", Value::String(name.into())),
    ]);
    let query = "query($owner:String!,$name:String!,$cursor:String){repository(owner:$owner,name:$name){projectsV2(first:50,after:$cursor){nodes{id title public closed viewerCanUpdate field(name:\"Status\"){... on ProjectV2SingleSelectField{id options{id name}}} owner{... on User{login} ... on Organization{login}}} pageInfo{hasNextPage endCursor}}}}";
    let projects = graphql_pages(gh, query, variables, &["repository", "projectsV2"])?;
    let matches: Vec<&Value> = projects
        .iter()
        .filter(|item| {
            get(item, "title").and_then(string) == Some(project)
                && get(item, "closed").and_then(boolean) == Some(false)
                && get(item, "owner")
                    .and_then(|v| get(v, "login"))
                    .and_then(string)
                    .is_some_and(|v| v.eq_ignore_ascii_case(owner))
        })
        .collect();
    if matches.len() != 1 {
        return Err(invalid(if matches.is_empty() {
            "no matching private GitHub Project is linked to the board repository"
        } else {
            "more than one open GitHub Project matches the board title"
        }));
    }
    let item = matches[0];
    if get(item, "public").and_then(boolean) != Some(false) {
        return Err(invalid(
            "the matching GitHub Project is public; use a private project instead",
        ));
    }
    if get(item, "viewerCanUpdate").and_then(boolean) != Some(true) {
        return Err(invalid(
            "the GitHub Project must be editable by the signed-in user",
        ));
    }
    let field = get(item, "field").ok_or_else(|| invalid("GitHub Project has no Status field"))?;
    let status_field = required_string(field, "id")?.to_owned();
    let mut status_options = BTreeMap::new();
    for option in get(field, "options")
        .and_then(sequence)
        .ok_or_else(|| invalid("GitHub Project has invalid Status options"))?
    {
        let title = required_string(option, "name")?;
        let id = required_string(option, "id")?;
        if status_options
            .insert(title.to_owned(), id.to_owned())
            .is_some()
        {
            return Err(invalid("GitHub Project has duplicate Status options"));
        }
    }
    Ok(Context {
        repo: full_name,
        project: project.into(),
        login,
        members,
        project_id: required_string(item, "id")?.to_owned(),
        status_field,
        status_options,
    })
}
pub(crate) fn create_private_project(
    gh: &dyn GitHub,
    repo: &str,
    project: &str,
    identity: &Value,
) -> io::Result<String> {
    let (owner, _) = split_repo(repo)?;
    let repository_id = required_string(identity, "repo_id")?;
    let owner_id = required_string(identity, "owner_id")?;
    let unknown = || {
        io::Error::other(format!(
            "Creation of Project {project} for {repo} was not confirmed. Inspect GitHub before retrying; join the Project if it exists."
        ))
    };
    let created = gh.graphql(
        "mutation($owner:ID!,$repository:ID!,$title:String!){createProjectV2(input:{ownerId:$owner,repositoryId:$repository,title:$title}){projectV2{id title public owner{... on User{login} ... on Organization{login}}}}}",
        vars([
            ("owner", Value::String(owner_id.into())),
            ("repository", Value::String(repository_id.into())),
            ("title", Value::String(project.into())),
        ]),
    ).map_err(|_| unknown())?;
    let created = at(&created, &["createProjectV2", "projectV2"]).ok_or_else(unknown)?;
    let actual_owner = get(created, "owner")
        .and_then(|owner| get(owner, "login"))
        .and_then(string);
    if get(created, "title").and_then(string) != Some(project)
        || get(created, "public").and_then(boolean) != Some(false)
        || !actual_owner.is_some_and(|login| login.eq_ignore_ascii_case(owner))
    {
        return Err(io::Error::other(format!(
            "GitHub returned a Project that did not match the private owner/title target for {repo}. Inspect Project {project} before retrying; no lanes were changed."
        )));
    }
    Ok(required_string(created, "id")
        .map_err(|_| unknown())?
        .to_owned())
}

pub(crate) fn add_missing_status_options(
    gh: &dyn GitHub,
    context: &Context,
    expected_project_id: &str,
    required: &[String],
) -> io::Result<Vec<String>> {
    if context.project_id != expected_project_id {
        return Err(invalid(
            "Refusing to edit Status options on a Project other than the newly created target",
        ));
    }
    let missing = required
        .iter()
        .filter(|status| !context.status_options.contains_key(*status))
        .cloned()
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(missing);
    }
    let details = gh.graphql(
        "query($id:ID!){node(id:$id){... on ProjectV2{id field(name:\"Status\"){... on ProjectV2SingleSelectField{id options{id name description color}}}}}}",
        vars([("id", Value::String(expected_project_id.into()))]),
    )?;
    if at(&details, &["node", "id"]).and_then(string) != Some(expected_project_id) {
        return Err(invalid(
            "GitHub returned a different Project before lane provisioning",
        ));
    }
    let status_field = at(&details, &["node", "field"])
        .ok_or_else(|| invalid("GitHub omitted the new Project Status field"))?;
    if required_string(status_field, "id")? != context.status_field {
        return Err(invalid(
            "The new Project Status field changed before lane provisioning",
        ));
    }
    let old_options = get(status_field, "options")
        .and_then(sequence)
        .ok_or_else(|| invalid("GitHub returned invalid Project Status options"))?;
    let mut option_inputs = Vec::with_capacity(old_options.len() + missing.len());
    for option in old_options {
        let name = required_string(option, "name")?;
        let id = required_string(option, "id")?;
        if context.status_options.get(name).map(String::as_str) != Some(id) {
            return Err(invalid(
                "The new Project Status options changed before lane provisioning",
            ));
        }
        let description = match get(option, "description") {
            Some(Value::String(description)) => description.clone(),
            _ => return Err(invalid("GitHub omitted a Status option description")),
        };
        let color = required_string(option, "color")?;
        option_inputs.push(object([
            ("id", Value::String(id.into())),
            ("name", Value::String(name.into())),
            ("description", Value::String(description)),
            ("color", Value::String(color.into())),
        ]));
    }
    let existing_names = context.status_options.keys().cloned().collect::<Vec<_>>();
    if old_options.len() != existing_names.len() {
        return Err(invalid(
            "The new Project Status options changed before lane provisioning",
        ));
    }
    for status in &missing {
        option_inputs.push(object([
            ("name", Value::String(status.clone())),
            ("description", Value::String(String::new())),
            ("color", Value::String("GRAY".into())),
        ]));
    }
    let updated = gh.graphql(
        "mutation($field:ID!,$options:[ProjectV2SingleSelectFieldOptionInput!]!){updateProjectV2Field(input:{fieldId:$field,singleSelectOptions:$options}){projectV2Field{... on ProjectV2SingleSelectField{id options{id name description color}}}}}",
        vars([
            ("field", Value::String(context.status_field.clone())),
            ("options", Value::Sequence(option_inputs.clone())),
        ]),
    )?;
    let field = at(&updated, &["updateProjectV2Field", "projectV2Field"])
        .ok_or_else(|| invalid("GitHub did not confirm adding the Project Status lanes"))?;
    if required_string(field, "id")? != context.status_field {
        return Err(invalid("GitHub updated a different Project Status field"));
    }
    let options = get(field, "options")
        .and_then(sequence)
        .ok_or_else(|| invalid("GitHub returned invalid Project Status options"))?;
    if options.len() != existing_names.len() + missing.len() {
        return Err(invalid("GitHub returned an unexpected Status option set"));
    }
    for existing in option_inputs.iter().take(existing_names.len()) {
        let name = required_string(existing, "name")?;
        let actual = options
            .iter()
            .find(|option| get(option, "name").and_then(string) == Some(name))
            .ok_or_else(|| invalid("GitHub did not preserve an existing Status option"))?;
        for key in ["id", "description", "color"] {
            if get(actual, key) != get(existing, key) {
                return Err(invalid(
                    "GitHub changed existing Status option identity or appearance",
                ));
            }
        }
    }
    for status in &missing {
        let option = options
            .iter()
            .find(|option| get(option, "name").and_then(string) == Some(status))
            .ok_or_else(|| invalid("GitHub did not add an approved Status option"))?;
        if required_string(option, "id").is_err()
            || get(option, "description").and_then(string) != Some("")
            || get(option, "color").and_then(string) != Some("GRAY")
        {
            return Err(invalid("GitHub did not confirm a new Status option"));
        }
    }
    Ok(missing)
}

pub(crate) fn issues(gh: &dyn GitHub, ctx: &Context) -> io::Result<Vec<Value>> {
    rows(gh.rest(
        "GET",
        &format!("repos/{}/issues?state=all&per_page=100", ctx.repo),
        None,
        true,
    )?)
}
pub(crate) fn issue(gh: &dyn GitHub, ctx: &Context, n: u32) -> io::Result<Value> {
    gh.rest(
        "GET",
        &format!("repos/{}/issues/{n}", ctx.repo),
        None,
        false,
    )
}

pub(crate) fn sub_issues(
    gh: &dyn GitHub,
    ctx: &Context,
    parent: u32,
) -> io::Result<BTreeMap<u32, String>> {
    let rows = rows(gh.rest(
        "GET",
        &format!("repos/{}/issues/{parent}/sub_issues?per_page=100", ctx.repo),
        None,
        true,
    )?)?;
    let mut nodes = std::collections::BTreeSet::new();
    let mut local = BTreeMap::new();
    for row in &rows {
        let number = get(row, "number")
            .and_then(unsigned)
            .and_then(|number| u32::try_from(number).ok())
            .filter(|number| *number > 0)
            .ok_or_else(|| invalid("GitHub returned an invalid sub-issue number"))?;
        let node = required_string(row, "node_id")?;
        let repository = required_string(row, "repository_url")?;
        let Some(repository) = repository.strip_prefix("https://api.github.com/repos/") else {
            return Err(invalid("GitHub returned an invalid sub-issue repository"));
        };
        split_repo(repository)?;
        if !repository.eq_ignore_ascii_case(&ctx.repo) {
            continue;
        }
        if node.is_empty()
            || node.len() > 255
            || !nodes.insert(node)
            || local.insert(number, node.to_owned()).is_some()
        {
            return Err(invalid("GitHub returned an invalid sub-issue identity"));
        }
    }
    Ok(local)
}

pub(super) fn update_body(
    gh: &dyn GitHub,
    ctx: &Context,
    card: &crate::core::board::Card,
    body: &str,
) -> io::Result<()> {
    let response = gh.rest(
        "PATCH",
        &format!("repos/{}/issues/{}", ctx.repo, card.number),
        Some(&object([("body", Value::String(body.into()))])),
        false,
    )?;
    if get(&response, "node_id").and_then(string) != Some(&card.node)
        || get(&response, "body").and_then(string) != Some(body)
    {
        return Err(invalid(
            "GitHub did not confirm the milestone checkbox update",
        ));
    }
    Ok(())
}
pub(crate) fn events(gh: &dyn GitHub, ctx: &Context, n: u32) -> io::Result<Vec<Value>> {
    rows(gh.rest(
        "GET",
        &format!("repos/{}/issues/{n}/events?per_page=100", ctx.repo),
        None,
        true,
    )?)
}

pub(crate) fn comments(gh: &dyn GitHub, ctx: &Context, n: u32) -> io::Result<Vec<Value>> {
    rows(gh.rest(
        "GET",
        &format!("repos/{}/issues/{n}/comments?per_page=100", ctx.repo),
        None,
        true,
    )?)
}

pub(crate) fn followup(
    gh: &dyn GitHub,
    ctx: &Context,
    parent: u32,
    finding: &str,
) -> io::Result<u32> {
    let mut title: String = finding
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(90)
        .collect();
    title.insert_str(0, "Fix: ");
    let result = gh.rest(
        "POST",
        &format!("repos/{}/issues", ctx.repo),
        Some(&object([
            ("title", Value::String(title)),
            (
                "body",
                Value::String(format!("Found while reviewing #{parent}.\n\n{finding}")),
            ),
        ])),
        false,
    )?;
    match get(&result, "number") {
        Some(Value::Integer(number)) => number.parse::<u32>().ok().filter(|n| *n > 0),
        _ => None,
    }
    .ok_or_else(|| invalid("GitHub did not confirm the follow-up issue"))
}

pub(crate) fn items(gh: &dyn GitHub, ctx: &Context) -> io::Result<Vec<Value>> {
    let query = "query($id:ID!,$cursor:String){node(id:$id){... on ProjectV2{items(first:50,after:$cursor){nodes{id isArchived status:fieldValueByName(name:\"Status\"){... on ProjectV2ItemFieldSingleSelectValue{name}} content{__typename ... on Issue{id number repository{nameWithOwner}}}} pageInfo{hasNextPage endCursor}}}}}";
    let rows = graphql_pages(
        gh,
        query,
        vars([("id", Value::String(ctx.project_id.clone()))]),
        &["node", "items"],
    )?;
    Ok(rows
        .into_iter()
        .filter(|row| get(row, "isArchived").and_then(boolean) != Some(true))
        .collect())
}

pub(crate) fn add_item(gh: &dyn GitHub, ctx: &Context, node: &str) -> io::Result<String> {
    let query = "mutation($project:ID!,$content:ID!){addProjectV2ItemById(input:{projectId:$project,contentId:$content}){item{id}}}";
    let data = gh.graphql(
        query,
        vars([
            ("project", Value::String(ctx.project_id.clone())),
            ("content", Value::String(node.into())),
        ]),
    )?;
    let item = get(&data, "addProjectV2ItemById")
        .and_then(|v| get(v, "item"))
        .ok_or_else(|| invalid("GitHub did not confirm adding the project item"))?;
    Ok(required_string(item, "id")?.to_owned())
}

pub(crate) fn status(gh: &dyn GitHub, ctx: &Context, item: &str, status: &str) -> io::Result<()> {
    let option = ctx
        .status_options
        .get(status)
        .ok_or_else(|| invalid("unknown board status"))?;
    let query = "mutation($project:ID!,$item:ID!,$field:ID!,$option:String!){updateProjectV2ItemFieldValue(input:{projectId:$project,itemId:$item,fieldId:$field,value:{singleSelectOptionId:$option}}){projectV2Item{id}}}";
    let data = gh.graphql(
        query,
        vars([
            ("project", Value::String(ctx.project_id.clone())),
            ("item", Value::String(item.into())),
            ("field", Value::String(ctx.status_field.clone())),
            ("option", Value::String(option.clone())),
        ]),
    )?;
    if at(
        &data,
        &["updateProjectV2ItemFieldValue", "projectV2Item", "id"],
    )
    .and_then(string)
        != Some(item)
    {
        return Err(invalid(
            "GitHub did not confirm the requested project item update",
        ));
    }
    Ok(())
}

pub(crate) fn add_label(gh: &dyn GitHub, ctx: &Context, n: u32, label: &str) -> io::Result<()> {
    let result = gh.rest(
        "POST",
        &format!("repos/{}/issues/{n}/labels", ctx.repo),
        Some(&object([(
            "labels",
            Value::Sequence(vec![Value::String(label.into())]),
        )])),
        false,
    )?;
    if !sequence(&result).is_some_and(|labels| {
        labels
            .iter()
            .any(|row| get(row, "name").and_then(string) == Some(label))
    }) {
        return Err(invalid("GitHub did not confirm adding the issue label"));
    }
    Ok(())
}
pub(crate) fn remove_label(gh: &dyn GitHub, ctx: &Context, n: u32, label: &str) -> io::Result<()> {
    gh.rest(
        "DELETE",
        &format!(
            "repos/{}/issues/{n}/labels/{}",
            ctx.repo,
            encode_segment(label)
        ),
        None,
        false,
    )
    .map(|_| ())
}
pub(crate) fn comment(gh: &dyn GitHub, ctx: &Context, n: u32, body: &str) -> io::Result<()> {
    let response = gh.rest(
        "POST",
        &format!("repos/{}/issues/{n}/comments", ctx.repo),
        Some(&object([("body", Value::String(body.into()))])),
        false,
    )?;
    require_id(&response, "id")
}
pub(crate) fn ensure_label(gh: &dyn GitHub, ctx: &Context, label: &str) -> io::Result<()> {
    let labels = rows(gh.rest(
        "GET",
        &format!("repos/{}/labels?per_page=100", ctx.repo),
        None,
        true,
    )?)?;
    if labels.iter().any(|row| {
        get(row, "name")
            .and_then(string)
            .is_some_and(|name| name.eq_ignore_ascii_case(label))
    }) {
        return Ok(());
    }
    let response = gh.rest(
        "POST",
        &format!("repos/{}/labels", ctx.repo),
        Some(&object([
            ("name", Value::String(label.into())),
            ("color", Value::String("ededed".into())),
        ])),
        false,
    )?;
    required_string(&response, "name")?;
    Ok(())
}

fn graphql_pages(
    gh: &dyn GitHub,
    query: &str,
    mut variables: Value,
    path: &[&str],
) -> io::Result<Vec<Value>> {
    let mut rows = Vec::new();
    loop {
        let data = gh.graphql(query, variables.clone())?;
        let page = at(&data, path).ok_or_else(|| invalid("GitHub omitted pagination data"))?;
        rows.extend(
            sequence(
                get(page, "nodes")
                    .ok_or_else(|| invalid("GitHub returned invalid pagination data"))?,
            )
            .ok_or_else(|| invalid("GitHub returned invalid pagination data"))?
            .iter()
            .filter(|v| !matches!(v, Value::Null))
            .cloned(),
        );
        let info =
            get(page, "pageInfo").ok_or_else(|| invalid("GitHub omitted pagination data"))?;
        match get(info, "hasNextPage").and_then(boolean) {
            Some(false) => return Ok(rows),
            Some(true) => (),
            None => return Err(invalid("GitHub returned invalid pagination data")),
        }
        let cursor = required_string(info, "endCursor")?;
        if get(&variables, "cursor").and_then(string) == Some(cursor) {
            return Err(invalid("GitHub repeated the pagination cursor"));
        }
        if let Value::Mapping(map) = &mut variables {
            map.insert("cursor".into(), Value::String(cursor.into()));
        }
    }
}
fn team_members(value: &Value) -> io::Result<Vec<String>> {
    let map = match value {
        Value::Mapping(map) => map,
        _ => {
            return Err(invalid(
                ".strm/team.yml must name one project and distinct GitHub members",
            ))
        }
    };
    let mut keys: Vec<&str> = map.keys().collect();
    keys.sort_unstable();
    if keys != ["members", "project"] {
        return Err(invalid(
            ".strm/team.yml must name one project and distinct GitHub members",
        ));
    }
    let values = get(value, "members").and_then(sequence).ok_or_else(|| {
        invalid(".strm/team.yml must name one project and distinct GitHub members")
    })?;
    if values.is_empty() {
        return Err(invalid(
            ".strm/team.yml must name one project and distinct GitHub members",
        ));
    }
    let mut members = Vec::new();
    for value in values {
        let login = string(value)
            .filter(|v| valid_login(v))
            .ok_or_else(|| invalid(".strm/team.yml contains an invalid GitHub member"))?;
        if members
            .iter()
            .any(|member: &String| member.eq_ignore_ascii_case(login))
        {
            return Err(invalid(".strm/team.yml members must be unique"));
        }
        members.push(login.into());
    }
    Ok(members)
}
fn valid_login(value: &str) -> bool {
    let b = value.as_bytes();
    !b.is_empty()
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
}
fn split_repo(repo: &str) -> io::Result<(&str, &str)> {
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| invalid("board repository must be a GitHub owner/repo, not a URL"))?;
    let valid_name = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    if !valid_login(owner) || !valid_name || matches!(name, "." | "..") {
        return Err(invalid(
            "board repository must be a GitHub owner/repo, not a URL",
        ));
    }
    Ok((owner, name))
}
fn decode_base64(text: &str) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut quartet = [0u8; 4];
    let mut count = 0;
    for byte in text.bytes().filter(|b| !b.is_ascii_whitespace()) {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => 64,
            _ => return Err(invalid(".strm/team.yml must be valid base64")),
        };
        quartet[count] = value;
        count += 1;
        if count == 4 {
            if quartet[0] == 64 || quartet[1] == 64 || (quartet[2] == 64 && quartet[3] != 64) {
                return Err(invalid(".strm/team.yml must be valid base64"));
            }
            out.push((quartet[0] << 2) | (quartet[1] >> 4));
            if quartet[2] != 64 {
                out.push((quartet[1] << 4) | (quartet[2] >> 2));
            }
            if quartet[3] != 64 {
                out.push((quartet[2] << 6) | quartet[3]);
            }
            count = 0;
        }
    }
    if count != 0 {
        return Err(invalid(".strm/team.yml must be valid base64"));
    }
    Ok(out)
}
fn encode_segment(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
fn rows(value: Value) -> io::Result<Vec<Value>> {
    match value {
        Value::Sequence(rows) => Ok(rows),
        _ => Err(invalid("GitHub returned invalid list data")),
    }
}
fn vars<const N: usize>(entries: [(&str, Value); N]) -> Value {
    object(entries)
}
fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Mapping(
        entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Mapping(map) => map.get(key),
        _ => None,
    }
}
fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter()
        .try_fold(value, |current, key| get(current, key))
}
fn sequence(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Sequence(rows) => Some(rows),
        _ => None,
    }
}
fn string(value: &Value) -> Option<&str> {
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}
fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        _ => None,
    }
}
fn unsigned(value: &Value) -> Option<u64> {
    match value {
        Value::Integer(value) => value.parse().ok(),
        _ => None,
    }
}
fn required_string<'a>(value: &'a Value, key: &str) -> io::Result<&'a str> {
    get(value, key)
        .and_then(string)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("GitHub returned an incomplete board response"))
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn require_id(value: &Value, key: &str) -> io::Result<()> {
    match get(value, key) {
        Some(Value::String(id)) if !id.is_empty() => Ok(()),
        Some(Value::Integer(id)) if id.parse::<u64>().is_ok_and(|number| number > 0) => Ok(()),
        _ => Err(invalid("GitHub did not confirm the requested update")),
    }
}
